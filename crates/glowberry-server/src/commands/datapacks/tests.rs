//! `/reload` and `/datapack` against packs written here. The tables they swap
//! belong to the process, so each test that loads any runs in its own.

use crate::world::wait::Wait;
use std::path::Path;

use glowberry_data::{
    ItemId, TagKey, advancements as tree, packets::play::clientbound as id, reload::kept_bytes,
};
use glowberry_nbt::Tag;
use glowberry_protocol::Reader;

use super::super::{
    replay::{Outcome, Replay, plain},
    *,
};
use crate::{
    entity::{Slot, mob::vanilla::sulfur},
    packs::tests::{Server, alone},
};

mod loot;
mod recorded;
mod trades;

const CONFIG: &str = r#"{"level-type": "minecraft:flat", "generate-structures": "false"}"#;

fn recipe(count: i32) -> String {
    format!(
        r##"{{"type": "minecraft:crafting_shapeless", "ingredients": ["#t:fuel"],
            "result": {{"id": "minecraft:diamond", "count": {count}}}}}"##
    )
}

fn advancement(criterion: &str) -> String {
    format!(r#"{{"criteria": {{"{criterion}": {{"trigger": "minecraft:impossible"}}}}}}"#)
}

/// A table that gives one of an item.
fn table(item: &str) -> String {
    format!(r#"{{"pools": [{{"rolls": 1, "entries": [{{"type": "item", "name": "{item}"}}]}}]}}"#)
}

/// A pack in two versions that differ in every kind of file.
fn version(n: i32) -> Vec<(String, String)> {
    let other = if n == 1 { "dirt" } else { "sand" };
    vec![
        (
            "data/t/tags/item/fuel.json".into(),
            format!(r#"{{"values": ["{other}"]}}"#),
        ),
        (
            format!("data/t/tags/item/only_{n}.json"),
            r#"{"values": ["stick"]}"#.into(),
        ),
        ("data/t/recipe/made.json".into(), recipe(n)),
        (format!("data/t/recipe/only_{n}.json"), recipe(n)),
        (
            "data/t/advancement/kept.json".into(),
            advancement(&format!("extra_{n}")),
        ),
        (
            format!("data/t/advancement/only_{n}.json"),
            advancement("one"),
        ),
        ("data/t/loot_table/box.json".into(), table(other)),
        (
            format!("data/t/predicate/only_{n}.json"),
            r#"{"type": "random_chance", "chance": 1}"#.into(),
        ),
        (
            "data/t/item_modifier/more.json".into(),
            format!(r#"{{"type": "set_count", "count": {}}}"#, n + 1),
        ),
        (
            "data/t/function/text.mcfunction".into(),
            format!("tellraw @a \"text {n}\""),
        ),
        (
            "data/t/function/load.mcfunction".into(),
            format!("tellraw @a \"load {n}\""),
        ),
        (
            "data/minecraft/tags/function/load.json".into(),
            r#"{"values": ["t:load"]}"#.into(),
        ),
    ]
}

/// Puts these files, and no others, in the pack `name` of a world.
fn put(world: &Path, name: &str, files: &[(String, String)]) {
    let folder = world.join("datapacks").join(name);
    let _ = std::fs::remove_dir_all(&folder);
    let files: Vec<_> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_str()))
        .collect();
    Server::write(&folder, &files);
}

/// A world with the pack `p` in its first version, and Alice in it.
fn open() -> Replay {
    open_in(Replay::open)
}

fn open_in(open: fn(tempfile::TempDir, &str) -> Replay) -> Replay {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "p", &version(1));
    let mut replay = open(dir, CONFIG);
    replay.seen = Some(Vec::new());
    replay.join("Alice");
    replay.arrive();
    replay.tick();
    replay.chat();
    replay
}

fn world(replay: &Replay) -> std::path::PathBuf {
    replay.dir.path().to_owned()
}

fn lines(tags: &[Tag]) -> Vec<String> {
    tags.iter().map(plain).collect()
}

fn run(replay: &mut Replay, command: &str) -> Vec<String> {
    lines(&replay.run(command))
}

/// The names of the packets Alice has been sent that a reload can touch.
fn sent(replay: &mut Replay) -> Vec<&'static str> {
    replay.receive();
    let packets = std::mem::take(replay.seen.as_mut().unwrap());
    packets
        .iter()
        .filter(|(name, _)| name == "Alice")
        .filter_map(|(_, packet)| {
            let mut reader = Reader::new(packet);
            Some(match reader.varint().unwrap() {
                id::UPDATE_TAGS => "tags",
                id::UPDATE_RECIPES => "recipes",
                id::RECIPE_BOOK_SETTINGS => "settings",
                id::RECIPE_BOOK_ADD => "book",
                id::UPDATE_ADVANCEMENTS if reader.bool().unwrap() => "advancements",
                id::UPDATE_ADVANCEMENTS => "progress",
                id::COMMANDS => "commands",
                id::CONTAINER_SET_CONTENT => "container",
                _ => return None,
            })
        })
        .collect()
}

const RESENT: [&str; 5] = ["tags", "recipes", "settings", "book", "advancements"];

/// What the grid makes of one item.
fn crafts(item: &str) -> (String, i32) {
    let item = ItemStack::new(ItemId::from_name(item).unwrap(), 1, None);
    let grid = [item, ItemStack::EMPTY, ItemStack::EMPTY, ItemStack::EMPTY];
    let result = crate::crafting::evaluate_grid(2, 2, &grid, &Default::default());
    (result.item().name().to_owned(), result.count())
}

fn has(tag: &str, item: &str) -> bool {
    TagKey::lookup("minecraft:item", tag)
        .is_some_and(|tag| tag.contains(ItemId::from_name(item).unwrap().0))
}

/// Everything a reload can change, to see that a failed one changes nothing.
fn state() -> impl PartialEq + std::fmt::Debug {
    (
        glowberry_data::swaps(),
        kept_bytes(),
        has("t:fuel", "dirt"),
        has("t:only_1", "stick"),
        crafts("dirt"),
        tree::find("t:only_1").is_some(),
    )
}

#[test]
fn a_reload_replaces_everything_a_pack_supplies() {
    if !alone() {
        return;
    }
    let mut replay = open();
    let world = world(&replay);
    assert!(has("t:fuel", "dirt") && !has("t:fuel", "sand"));
    assert_eq!(crafts("dirt"), ("minecraft:diamond".into(), 1));
    run(&mut replay, "recipe give @s t:made");
    run(&mut replay, "recipe give @s t:only_1");
    run(&mut replay, "advancement grant @s only t:only_1");
    run(
        &mut replay,
        "advancement grant @s only minecraft:story/root",
    );
    sent(&mut replay);

    put(&world, "p", &version(2));
    assert_eq!(run(&mut replay, "reload")[..1], ["Reloading!"]);
    replay.wait(0.2);
    assert_eq!(sent(&mut replay), RESENT);
    assert!(lines(&replay.chat()).iter().any(|line| line == "load 2"));
    assert!(!has("t:fuel", "dirt") && has("t:fuel", "sand") && has("t:only_2", "stick"));
    assert!(TagKey::lookup("minecraft:item", "t:only_1").is_none());
    assert_eq!(crafts("sand"), ("minecraft:diamond".into(), 2));
    assert_ne!(crafts("dirt").0, "minecraft:diamond");
    assert!(run(&mut replay, "function t:text").contains(&"text 2".to_owned()));

    // What the player had stays theirs under its new number, and what has
    // gone comes back with the pack.
    let index = replay.game.locate(1).unwrap();
    let player = &replay.game.players[index];
    let saved = player.inventory.recipe_book().save().recipes;
    assert!(saved.iter().any(|id| id == "t:made") && saved.iter().any(|id| id == "t:only_1"));
    assert!(
        player
            .progress
            .done(tree::find("minecraft:story/root").unwrap())
    );
    assert!(!player.progress.done(tree::find("t:only_2").unwrap()));
    put(&world, "p", &version(1));
    run(&mut replay, "reload");
    let player = &replay.game.players[index];
    let book = player.inventory.recipe_book();
    assert!(book.knows(glowberry_data::recipe_book::book_recipe("t:only_1").unwrap()));
    assert!(player.progress.done(tree::find("t:only_1").unwrap()));

    // One that changes nothing still sends everything, as vanilla does.
    let swaps = glowberry_data::swaps();
    sent(&mut replay);
    run(&mut replay, "reload");
    replay.wait(0.1);
    assert_eq!(sent(&mut replay), RESENT);
    assert_eq!(glowberry_data::swaps(), swaps);
    replay.game.shutdown();
}

#[test]
fn generation_allows_reordering_membership_tests_but_not_random_choices() {
    use glowberry_data::{BlockId, tags::block};
    if !alone() {
        return;
    }
    let mut replay = open();
    for (key, allowed) in [
        (block::CAMPFIRES, true),
        (block::FEATURES_CANNOT_REPLACE, true),
        (block::WALL_CORALS, false),
    ] {
        let ids = key.ids();
        let reversed: Vec<_> = ids.iter().rev().copied().collect();
        assert_ne!(ids, reversed);
        let names: Vec<_> = reversed.iter().map(|&id| BlockId(id).name()).collect();
        let path = format!(
            "data/minecraft/tags/block/{}.json",
            key.name().strip_prefix("minecraft:").unwrap()
        );
        let body = serde_json::json!({"replace":true,"values":names});
        put(&world(&replay), "p", &[(path.clone(), body.to_string())]);
        let replies = run(&mut replay, "reload");
        if allowed {
            assert_eq!(key.ids(), reversed, "{replies:?}");
        } else {
            assert_eq!(key.ids(), ids);
            assert!(
                replies.iter().any(|line| line.contains(&path)),
                "{replies:?}"
            );
        }
    }
    replay.game.shutdown();
}

#[test]
fn reload_warns_about_bad_dimensions_without_installing_them() {
    if !alone() {
        return;
    }
    let mut replay = open();
    let world = world(&replay);
    for (kind, body) in [
        ("dimension", r#"{"type":"t:missing","generator":{}}"#),
        ("dimension_type", "{}"),
    ] {
        let file = format!("data/t/{kind}/x.json");
        let mut files = version(2);
        files.push((file.clone(), body.into()));
        put(&world, "p", &files);
        let replies = run(&mut replay, "reload");
        assert!(
            replies
                .iter()
                .any(|line| line.contains(&file) && line.contains("Fix before restarting")),
            "{replies:?}"
        );
        assert!(has("t:fuel", "sand"));
        assert!(!world.join("dimensions/t/x").exists());
        assert_eq!(Dimension::registered().len(), 3);
    }
    replay.game.shutdown();
}

#[test]
fn a_broken_pack_changes_nothing_and_says_why() {
    if !alone() {
        return;
    }
    let mut replay = open();
    let world = world(&replay);
    let before = state();
    for (path, body, why) in [
        ("data/t/recipe/made.json", "{", "invalid JSON"),
        (
            "data/t/recipe/made.json",
            r#"{"type": "t:none"}"#,
            "an unknown recipe type",
        ),
        (
            "data/t/recipe/made.json",
            &recipe(1).replace("t:fuel", "t:gone"),
            "t:made",
        ),
        (
            "data/t/recipe/made.json",
            &recipe(1).replace("diamond", "nothing"),
            "t:made",
        ),
        ("data/t/advancement/kept.json", "{}", "no criteria"),
        (
            "data/t/advancement/kept.json",
            r#"{"parent": "t:gone", "criteria": {"a": {"trigger": "minecraft:impossible"}}}"#,
            "t:kept",
        ),
        (
            "data/t/worldgen/biome/alps.json",
            "{}",
            "worldgen/biome/alps.json: temperature",
        ),
        (
            "data/minecraft/tags/block/logs.json",
            r#"{"values": ["stone"]}"#,
            "tags/block",
        ),
    ] {
        let mut files = version(2);
        files.retain(|(name, _)| name != path);
        files.push((path.into(), body.into()));
        put(&world, "p", &files);
        sent(&mut replay);
        let said = run(&mut replay, "reload");
        assert_eq!(said[0], "Reloading!");
        assert_eq!(said[1], "Reload failed; keeping old data");
        assert!(
            said[2].contains(why) && said[2].contains("file/p"),
            "{path}: {said:?}"
        );
        assert_eq!(state(), before, "{path}");
        assert_eq!(sent(&mut replay), [] as [&str; 0], "{path}");
        assert!(run(&mut replay, "function t:text").contains(&"text 1".to_owned()));
    }
    // Nor did any of them use up a tag's index.
    let index = |tag: &str| TagKey::lookup("minecraft:item", tag).unwrap().indices().1;
    let last = index("t:fuel").max(index("t:only_1"));
    // Vanilla puts up with a function or a tag it can't read.
    let mut files = version(2);
    files.push(("data/t/function/bad.mcfunction".into(), "nonsense".into()));
    files.push(("data/t/tags/item/bad.json".into(), "{".into()));
    put(&world, "p", &files);
    assert_eq!(run(&mut replay, "reload")[..1], ["Reloading!"]);
    assert!(has("t:only_2", "stick"));
    assert_eq!([index("t:bad"), index("t:only_2")], [last + 1, last + 2]);
    replay.game.shutdown();
}

#[test]
fn cached_ground_and_tool_rules_follow_the_pack() {
    use glowberry_data::block;
    use glowberry_protocol::packets::block::BlockPos;
    if !alone() {
        return;
    }
    let mut replay = open();
    let terrain = crate::entity::physics::tests::Grid::floor(block::STONE, 79);
    let pick = ItemId::from_name("iron_pickaxe").unwrap().tool().unwrap();
    let check = |replay: &mut Replay, stock: bool| {
        assert_eq!(
            replay
                .game
                .pathfinder
                .firm_footing(&terrain, BlockPos::new(0, 80, 0)),
            stock
        );
        assert_eq!(block::RAIL.allows_spawn_inside(), !stock);
        assert_eq!(block::AIR.allows_spawn_inside(), stock);
        assert!(!block::DETECTOR_RAIL.allows_spawn_inside());
        assert!(
            !block::RAIL
                .with(glowberry_data::property::WATERLOGGED, true)
                .unwrap()
                .allows_spawn_inside()
        );
        assert_eq!(pick.can_harvest(block::STONE.block()), stock);
        assert_eq!(pick.mining_speed(block::DIRT.block()) == 1., stock);
        assert_eq!(
            replay.game.rules.bubble_base(block::STONE),
            if stock { None } else { Some(false) }
        );
    };
    check(&mut replay, true);
    let files = [
        ("pathfinding/damaging", "stone"),
        ("needs_diamond_tool", "stone"),
        ("mineable/pickaxe", "dirt"),
        ("enables_bubble_column_push_up", "stone"),
    ]
    .map(|(name, member)| {
        (
            format!("data/minecraft/tags/block/{name}.json"),
            format!(r#"{{"values":["{member}"]}}"#),
        )
    });
    let mut files = Vec::from(files);
    files.push((
        "data/minecraft/tags/block/prevent_mob_spawning_inside.json".into(),
        r#"{"replace":true,"values":["air"]}"#.into(),
    ));
    put(&world(&replay), "p", &files);
    run(&mut replay, "reload");
    check(&mut replay, false);
    run(&mut replay, r#"datapack disable "file/p""#);
    check(&mut replay, true);
    replay.game.shutdown();
}

/// Which archetype has an item is looked up in the tags each time, so a
/// cube goes by the ones in use when it settles into a new block.
#[test]
fn sulphur_cubes_go_by_the_tags_in_use() {
    use glowberry_data::archetypes::{Archetype, archetype};
    if !alone() {
        return;
    }
    let mut replay = open();
    let world = world(&replay);
    let of = |item: &str| archetype(ItemId::from_name(item).unwrap());
    let cube = |replay: &mut Replay, block: &str| -> Slot {
        let summon = "summon sulfur_cube ~ ~ ~ {NoAI:1b,equipment:{body:{id:";
        run(replay, &format!("{summon}\"{block}\",count:1}}}}}}"));
        replay.wait(0.2);
        replay.game.entities.mob_slots().last().unwrap()
    };
    let holds = |replay: &Replay, slot| {
        let mob = replay.game.entities.mob(slot);
        assert!(sulfur::laden(mob) && !sulfur::cargo(mob).unsettled);
        sulfur::cargo(mob).archetype
    };
    let same = |a: Option<&'static Archetype>, b: Option<&'static Archetype>| {
        a.map(std::ptr::from_ref) == b.map(std::ptr::from_ref)
    };
    let hot = of("magma_block");
    assert!(hot.is_some() && of("stick").is_none());
    let old = cube(&mut replay, "magma_block");
    assert!(same(holds(&replay, old), hot));

    // The stick takes the place of the hot blocks.
    let hot_tag = "data/minecraft/tags/item/sulfur_cube_archetype/hot.json";
    let stick = r#"{"replace": true, "values": ["stick"]}"#;
    put(&world, "p", &[(hot_tag.into(), stick.into())]);
    run(&mut replay, "reload");
    assert!(same(of("stick"), hot) && of("magma_block").is_none());
    assert!(has("minecraft:sulfur_cube_swallowable", "stick"));
    assert!(!has("minecraft:sulfur_cube_swallowable", "magma_block"));
    // A cube keeps what it has settled into. New ones find the new tags, and
    // a block without an archetype leaves them as they were.
    assert!(same(holds(&replay, old), hot));
    let new = cube(&mut replay, "stick");
    assert!(same(holds(&replay, new), hot));
    let plain = cube(&mut replay, "magma_block");
    assert!(holds(&replay, plain).is_none());

    // A tag that is gone altogether has no blocks.
    let broken = r##"{"values": ["#t:gone"]}"##;
    put(&world, "p", &[(hot_tag.into(), broken.into())]);
    run(&mut replay, "reload");
    assert!(of("magma_block").is_none() && of("stick").is_none());
    put(&world, "p", &[]);
    run(&mut replay, "reload");
    assert!(same(of("magma_block"), hot));
    replay.game.shutdown();
}

#[test]
fn packs_are_turned_on_and_off_in_place() {
    if !alone() {
        return;
    }
    let mut replay = open();
    let world = world(&replay);
    let text = |n: i32| vec![("data/t/function/text.mcfunction".into(), format!("say {n}"))];
    put(&world, "q", &text(3));
    let unseen = "datapack enable \"file/q\"";
    assert_eq!(run(&mut replay, unseen), ["Unknown data pack 'file/q'"]);
    run(&mut replay, "datapack list");
    let outcome = |ok: &str, n: &str| -> Outcome { [ok.into(), n.into()] };
    let value = |replay: &mut Replay, command: &str| {
        let (said, outcome) = replay.value(command);
        (lines(&said).join(" | "), outcome)
    };
    // Only a listing or a reload sees new packs, and only a reload turns
    // them on.
    let (said, result) = value(&mut replay, "datapack disable \"file/p\"");
    assert_eq!(said, "Disabling data pack [file/p (world)]");
    assert_eq!(result, outcome("1", "1"));
    assert!(TagKey::lookup("minecraft:item", "t:fuel").is_none());
    run(&mut replay, "save-all flush");
    let lists = |world: &Path| {
        let level = glowberry_anvil::LevelData::read(world).unwrap().unwrap();
        let (on, off) = level.data_packs().unwrap();
        let own = |ids: Vec<&str>| {
            let ids = ids
                .into_iter()
                .filter(|id| id.contains('/') || *id == "vanilla");
            ids.map(str::to_owned).collect::<Vec<_>>()
        };
        (own(on), own(off))
    };
    let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        lists(&world),
        (owned(&["vanilla"]), owned(&["file/p", "file/q"]))
    );

    let first = "datapack enable \"file/q\" first";
    assert_eq!(value(&mut replay, first).1, outcome("1", "2"));
    let before = "datapack enable \"file/p\" before vanilla";
    assert_eq!(value(&mut replay, before).1, outcome("1", "3"));
    let ids = |replay: &Replay| {
        let packs = replay.game.world.packs().enabled();
        packs.map(|pack| pack.id.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&replay), ["file/q", "file/p", "vanilla"]);
    run(&mut replay, "save-all flush");
    assert_eq!(lists(&world).0, ["file/q", "file/p", "vanilla"]);

    for (command, said) in [
        ("enable \"file/p\"", "Pack 'file/p' is already enabled!"),
        ("enable \"file/x\"", "Unknown data pack 'file/x'"),
        ("disable \"file/x\"", "Unknown data pack 'file/x'"),
        ("enable vanilla", "Pack 'vanilla' is already enabled!"),
        (
            "disable trade_rebalance",
            "Pack 'trade_rebalance' is not enabled!",
        ),
        (
            "disable vanilla",
            "Glowberry can't run without vanilla's own data pack",
        ),
    ] {
        let found = value(&mut replay, &format!("datapack {command}"));
        assert_eq!(found, (said.into(), outcome("0", "0")), "{command}");
    }

    // A pack taken off the disk goes with the next reload.
    std::fs::remove_dir_all(world.join("datapacks/q")).unwrap();
    run(&mut replay, "reload");
    assert_eq!(ids(&replay), ["file/p", "vanilla"]);

    let made = "datapack create made {text:\"about it\",bold:true}";
    assert_eq!(value(&mut replay, made).1, outcome("1", "1"));
    let meta = std::fs::read_to_string(world.join("datapacks/made/pack.mcmeta")).unwrap();
    let meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
    assert_eq!(meta["pack"]["description"]["bold"], true);
    let said = run(&mut replay, "datapack list available");
    assert_eq!(
        said,
        ["There are 1 data pack(s) available: [file/made (world)]"]
    );
    let (said, result) = value(&mut replay, "datapack create ../made x");
    assert_eq!(result, outcome("-1", "-1"), "{said}");
    replay.game.shutdown();
}

/// Tables are kept for good, so going over the same ones must keep nothing.
#[test]
fn repeated_reloads_keep_nothing_new() {
    if !alone() {
        return;
    }
    let mut replay = open();
    let world = world(&replay);
    let mut reload = |files: Vec<(String, String)>| {
        put(&world, "p", &files);
        assert_eq!(run(&mut replay, "reload")[..1], ["Reloading!"]);
        kept_bytes()
    };
    let one = reload(version(1));
    assert_eq!(reload(version(1)), one);

    // The first version needs a new table once the second adds its tag.
    let second = reload(version(2));
    assert!(second > one, "{one} then {second}");
    let both = reload(version(1));
    assert!(both < one + (4 << 20), "{one} then {both}");
    // Check both an unchanged pack and switching back to each known version.
    for n in [1, 2, 2, 1] {
        assert_eq!(reload(version(n)), both);
    }
    replay.game.shutdown();
}

#[test]
fn a_reload_gets_along_with_everything_else_going_on() {
    if !alone() {
        return;
    }
    let mut replay = open_in(Replay::open_on_threads);
    let world = world(&replay);
    // Two at once, with chunks on their way in, a save under way and a
    // second player joining before either is done.
    put(&world, "p", &version(2));
    replay.say(0, "tp Alice 4000 -60 4000", 4);
    replay.say(0, "save-all", 4);
    replay.say(0, "reload", 4);
    replay.say(0, "reload", 4);
    sent(&mut replay);
    replay.join("Bob");
    replay.chat();
    replay.wait(0.1);
    replay.arrive();
    let wait = Wait::new("the reloads");
    while replay.game.reloads.is_some() {
        wait.on_thread();
        replay.tick();
    }
    replay.wait(0.2);
    let loads = lines(&replay.chat());
    assert_eq!(
        loads.iter().filter(|line| *line == "load 2").count(),
        1,
        "{loads:?}"
    );
    assert_eq!(
        sent(&mut replay)
            .iter()
            .filter(|name| **name == "tags")
            .count(),
        2
    );

    // A stand part of the way through finishes what it was brewing.
    run(
        &mut replay,
        r#"setblock 4001 -60 4001 brewing_stand{BrewTime:20,Fuel:5,Items:[{Slot:0b,id:"minecraft:potion",count:1,components:{"minecraft:potion_contents":{potion:"minecraft:water"}}},{Slot:3b,id:"minecraft:nether_wart",count:1}]}"#,
    );
    run(&mut replay, "reload");
    replay.wait(1.5);
    let stand = glowberry_protocol::packets::block::BlockPos::new(4001, -60, 4001);
    let brewed = replay.game.world.block_entity(stand).unwrap();
    let brewed = brewed.data.save_nbt(stand, replay.game.world.game_time());
    let brewed = format!("{brewed:?}");
    assert!(brewed.contains("minecraft:awkward"), "{brewed}");

    // In the Nether, with the world standing still: the packets go out and
    // `load` waits for a step.
    put(&world, "p", &version(1));
    run(&mut replay, "tick freeze");
    run(&mut replay, "execute in the_nether run tp Alice 0 100 0");
    sent(&mut replay);
    run(&mut replay, "reload");
    replay.tick();
    // Even when frozen, a player checks the biome every 20 ticks. Alice
    // can make progress in the Nether before the reload thread finishes.
    // Only a full reset belongs to the reload.
    let packets = sent(&mut replay);
    assert_eq!(
        packets.strip_prefix(&["progress"]).unwrap_or(&packets),
        RESENT
    );
    assert!(!lines(&replay.chat()).contains(&"load 1".to_owned()));
    run(&mut replay, "tick step 2");
    replay.wait(0.1);
    run(&mut replay, "tick unfreeze");

    // Whoever asked can leave. The reload carries on without them.
    put(&world, "p", &version(2));
    replay.say(0, "reload", 4);
    replay.leave("Alice");
    let wait = Wait::new("the reloads");
    while replay.game.reloads.is_some() {
        wait.on_thread();
        replay.tick();
    }
    assert!(has("t:only_2", "stick"));
    replay.game.shutdown();
}

/// Vanilla hands out what the menu was showing and takes the ingredients,
/// even if the recipe has gone.
#[test]
fn a_result_on_show_is_paid_for_after_a_reload() {
    use crate::crafting::consume_grid;
    if !alone() {
        return;
    }
    let mut replay = open();
    let dirt = ItemStack::new(ItemId::from_name("dirt").unwrap(), 5, None);
    let mut grid = [dirt, ItemStack::EMPTY, ItemStack::EMPTY, ItemStack::EMPTY];
    put(&world(&replay), "p", &[]);
    run(&mut replay, "reload");
    assert_ne!(crafts("dirt").0, "minecraft:diamond");
    consume_grid(&mut grid, &mut Default::default(), &mut |_| {});
    assert_eq!(grid[0].count(), 4);
    replay.game.shutdown();
}

#[test]
fn bad_cooking_recipes_name_the_pack_and_file() {
    if !alone() {
        return;
    }
    let mut replay = open();
    for (result, time) in [
        (r#""minecraft:missing""#, 200_u64),
        (r#"{"id":"minecraft:missing"}"#, 200),
        (r#"{"id":"minecraft:glass","count":256}"#, 200),
        (r#""minecraft:glass""#, 2_147_483_648),
    ] {
        let recipe = format!(
            r#"{{"type":"minecraft:smelting","ingredient":"minecraft:sand",
            "result":{result},"cookingtime":{time}}}"#
        );
        put(
            &world(&replay),
            "p",
            &[("data/t/recipe/glass.json".into(), recipe)],
        );
        let replies = run(&mut replay, "reload");
        assert!(
            replies
                .iter()
                .any(|s| s.contains("file/p") && s.contains("data/t/recipe/glass.json")),
            "{replies:?}"
        );
    }
}

#[test]
fn attack_criteria_match_vanilla() {
    if !alone() {
        return;
    }
    let trace = std::env::var_os("GLOWBERRY_HELMET_TRACE");
    for wearer in ["alice", "witness"] {
        let dir = tempfile::tempdir().unwrap();
        let helmet = include_str!("../../../../../tools/scoreboard-probe/helmet.json");
        put(
            dir.path(),
            "p",
            &[("data/test/advancement/helmet.json".into(), helmet.into())],
        );
        let mut replay = Replay::open(dir, CONFIG);
        replay.join("alice");
        replay.join("witness");
        replay.arrive();
        replay.wait(3.5);
        replay.say(0, "gamerule keep_inventory true", 4);
        replay.say(
            0,
            &format!("item replace entity {wearer} armor.head with iron_helmet"),
            4,
        );
        replay.say(0, "damage witness 100 player_attack by alice", 4);
        assert!(replay.game.players[1].vitals.is_dead());
        let progress = &replay.game.players[0].progress;
        let entry = tree::get(tree::find("test:helmet").unwrap());
        let recording = trace.as_ref().map(|path| {
            std::fs::read_to_string(Path::new(path).join(wearer).join("vanilla.tsv")).unwrap()
        });
        let target = wearer == "witness";
        for (key, expected) in [
            ("hurt", target),
            ("kill", target),
            ("source", !target),
            ("blow", !target),
        ] {
            let id = entry
                .criteria()
                .find(|&c| tree::criterion_name(c) == key)
                .unwrap();
            let met = progress.met(id);
            assert_eq!(met, expected, "{wearer} {key}");
            if let Some(trace) = &recording {
                let row = format!("criterion\t{wearer}\t{key}\t{met}");
                assert!(trace.lines().any(|line| line == row), "{row}");
            }
        }
    }
}

#[test]
fn pack_templates_follow_reloads_and_yield_to_world_files() {
    use glowberry_data::block;
    use glowberry_protocol::packets::block::BlockPos;
    use glowberry_structures::saved::Capture;

    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "p", &[]);
    put(dir.path(), "tests", &[(
        "data/p/test_instance/room.json".into(),
        r#"{"type":"function","function":"minecraft:always_pass","structure":"p:room","environment":"minecraft:default","max_ticks":20,"setup_ticks":10}"#.into(),
    )]);
    let write = |path: &Path, state| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut capture = Capture::new([1; 3]);
        capture.block([0; 3], state, true, None);
        capture
            .finish()
            .write(std::fs::File::create(path).unwrap())
            .unwrap();
    };
    let pack = dir.path().join("datapacks/p/data/p/structure");
    write(
        &dir.path()
            .join("datapacks/p/data/minecraft/structure/t/new.nbt"),
        block::IRON_BLOCK,
    );
    write(&pack.join("a.nbt"), block::GOLD_BLOCK);
    write(&pack.join("b.nbt"), block::GOLD_BLOCK);
    write(&pack.join("room.nbt"), block::STONE);
    write(
        &dir.path().join("generated/p/structure/b.nbt"),
        block::DIAMOND_BLOCK,
    );
    let mut replay = Replay::open(dir, CONFIG);
    replay.join("Alice");
    replay.arrive();
    replay.run(r#"setblock 2 -60 2 structure_block{mode:"LOAD",name:"p:a",posX:1,posY:0,posZ:2,sizeX:1,sizeY:1,sizeZ:1}"#);
    replay.run("setblock 1 -60 2 redstone_block");
    assert_eq!(
        replay.game.world.block(BlockPos::new(3, -60, 4)),
        block::GOLD_BLOCK
    );
    let place = |replay: &mut Replay, name, x| {
        let command = format!("place template p:{name} {x} -60 4");
        assert_eq!(replay.value(&command).1[1], "1");
        replay.game.world.block(BlockPos::new(x, -60, 4))
    };
    assert_eq!(
        replay.value("place template minecraft:t/new 7 -60 4").1[1],
        "1"
    );
    assert_eq!(
        replay.game.world.block(BlockPos::new(7, -60, 4)),
        block::IRON_BLOCK
    );
    assert_eq!(place(&mut replay, "a", 4), block::GOLD_BLOCK);
    assert_eq!(place(&mut replay, "b", 5), block::DIAMOND_BLOCK);
    write(&pack.join("a.nbt"), block::IRON_BLOCK);
    run(&mut replay, "reload");
    assert_eq!(place(&mut replay, "a", 6), block::IRON_BLOCK);
    replay.run("gamemode creative Alice");
    replay.run("test run p:room");
    assert!(replay.game.game_tests.is_some());
    replay.run("test stop");
    run(&mut replay, r#"datapack disable "file/p""#);
    assert_eq!(replay.value("place template p:a 7 -60 4").1[1], "0");
}
