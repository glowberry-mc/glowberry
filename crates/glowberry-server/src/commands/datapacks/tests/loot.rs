//! Loot tables, predicates and item modifiers from packs: what a reload does
//! to a roll under way, and packs that ask for far too much.

use std::time::{Duration, Instant};

use glowberry_data::definitions;
use glowberry_protocol::packets::block::BlockPos;

use super::{
    super::{Stage, advance},
    *,
};
use crate::block_entity::BlockEntityData;

type Files = Vec<(String, String)>;

fn files(files: &[(&str, &str)]) -> Files {
    let files = files.iter();
    files.map(|&(p, b)| (p.to_owned(), b.to_owned())).collect()
}

/// A world with the pack `p`, and Alice standing by a few chests.
fn with(files: &[(String, String)]) -> Replay {
    with_config(files, CONFIG)
}

fn with_config(files: &[(String, String)], config: &str) -> Replay {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "p", files);
    let mut replay = Replay::open(dir, config);
    replay.join("Alice");
    replay.arrive();
    run(&mut replay, "gamemode creative Alice");
    run(&mut replay, "tp Alice 0.5 -60 0.5");
    replay.arrive();
    replay
}

/// Puts new files in and reloads.
fn swap(replay: &mut Replay, files: &[(String, String)]) {
    put(&world(replay), "p", files);
    let said = run(replay, "reload");
    replay.wait(0.1);
    assert_eq!(said[..1], ["Reloading!"]);
    assert!(!said.iter().any(|line| line.contains("failed")), "{said:?}");
}

/// Puts new files in and has them read, for the next look at the commands
/// that wait to take them on.
fn ready(replay: &mut Replay, files: &[(String, String)]) {
    put(&world(replay), "p", files);
    replay.say(0, "reload", 4);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        advance(&mut replay.game);
        let reloads = replay.game.reloads.as_ref().unwrap();
        if matches!(reloads.current.as_ref().unwrap().stage, Stage::Done(_)) {
            return;
        }
        assert!(Instant::now() < deadline, "the reload hangs");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// What a chest holds, and the table it still has to roll.
fn chest(replay: &Replay, pos: BlockPos) -> (Vec<(String, i32)>, Option<String>) {
    let entity = replay.game.world.block_entity(pos).unwrap();
    let BlockEntityData::Storage(storage) = &entity.data else {
        panic!("{pos:?} is no chest");
    };
    let items = storage
        .items
        .iter()
        .filter(|stack| !stack.is_empty())
        .map(|stack| (stack.item().name().to_owned(), stack.count()))
        .collect();
    let table = storage
        .extra
        .as_deref()
        .and_then(|own| own.str("LootTable"));
    (items, table.map(str::to_owned))
}

fn one(item: &str) -> (Vec<(String, i32)>, Option<String>) {
    (vec![(format!("minecraft:{item}"), 1)], None)
}

fn emerald() -> Files {
    files(&[
        ("data/t/loot_table/box.json", &table("emerald")),
        (
            "data/minecraft/loot_table/blocks/dirt.json",
            &table("emerald"),
        ),
    ])
}

#[test]
fn chests_roll_the_tables_in_use_when_they_open() {
    if !alone() {
        return;
    }
    let boxes = |item: &str| {
        let table = table(item);
        files(&[
            ("data/t/loot_table/box.json", &table),
            ("data/minecraft/loot_table/blocks/dirt.json", &table),
        ])
    };
    let mut replay = with(&boxes("gold_ingot"));
    let [open, shut, last] = [1, 2, 3].map(|z| BlockPos::new(2, -60, z));
    for pos in [open, shut, last] {
        let BlockPos { x, y, z } = pos;
        run(
            &mut replay,
            &format!("setblock {x} {y} {z} chest{{LootTable:\"t:box\"}}"),
        );
    }
    let dug = |replay: &mut Replay| {
        run(replay, "clear Alice");
        run(replay, "setblock 4 -60 4 dirt");
        run(replay, "loot give Alice mine 4 -60 4")[0].clone()
    };
    assert_eq!(
        dug(&mut replay),
        "Dropped 1 [Gold Ingot] from loot table minecraft:blocks/dirt"
    );
    replay.click(open);
    assert_eq!(chest(&replay, open), one("gold_ingot"));

    // One that was open keeps what it rolled, and its menu.
    swap(&mut replay, &emerald());
    assert!(replay.game.players[0].open_container.is_some());
    assert_eq!(chest(&replay, open), one("gold_ingot"));
    assert_eq!(chest(&replay, shut), (vec![], Some("t:box".to_owned())));
    replay.click(shut);
    assert_eq!(chest(&replay, shut), one("emerald"));
    assert_eq!(
        dug(&mut replay),
        "Dropped 1 [Emerald] from loot table minecraft:blocks/dirt"
    );

    // Without the pack the block has vanilla's table again, and the last
    // chest names one that is nowhere.
    swap(&mut replay, &[]);
    assert!(!definitions::any());
    assert_eq!(
        dug(&mut replay),
        "Dropped 1 [Dirt] from loot table minecraft:blocks/dirt"
    );
    replay.click(last);
    assert_eq!(chest(&replay, last), (vec![], None));
    replay.game.shutdown();
}

/// A mob can name a table of its own, with a seed that only its death uses.
/// The stacks are vanilla's.
#[test]
fn mobs_drop_from_the_tables_they_name() {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), CONFIG);
    replay.join("Alice");
    replay.arrive();
    let mut given = |own: &str| {
        run(
            &mut replay,
            &format!("summon pig 0 -60 3 {{NoAI:1b,{own}}}"),
        );
        let said = run(&mut replay, "loot give Alice kill @e[type=pig,limit=1]");
        run(&mut replay, "kill @e[type=pig]");
        let entities = &replay.game.entities;
        let left: Vec<_> = entities
            .slots()
            .filter(|slot| slot.pool() == crate::entity::ITEMS)
            .map(|slot| &entities.item(slot).stack)
            .map(|stack| format!("{} {}", stack.count(), &stack.item().name()[10..]))
            .collect();
        run(&mut replay, "kill @e[type=item]");
        (said[0].clone(), left.join(", "))
    };
    let stone = r#"DeathLootTable:"blocks/stone""#;
    let (said, left) = given(stone);
    assert_eq!(
        said,
        "Dropped 1 [Cobblestone] from loot table minecraft:blocks/stone"
    );
    assert_eq!(left, "1 cobblestone");
    // A command doesn't mind a baby.
    let (said, left) = given(&format!("Age:-1000,{stone}"));
    assert_eq!(
        said,
        "Dropped 1 [Cobblestone] from loot table minecraft:blocks/stone"
    );
    assert_eq!(left, "");
    let (said, left) = given(r#"DeathLootTable:"t:none""#);
    assert_eq!(said, "Dropped 0 items from loot table t:none");
    assert_eq!(left, "");
    let dungeon = r#"DeathLootTable:"chests/simple_dungeon",DeathLootTableSeed:42L"#;
    assert_eq!(
        given(dungeon).1,
        "1 name_tag, 5 leather, 1 leather, 3 wheat, 4 coal, 3 rotten_flesh, 3 gunpowder, 4 string"
    );
    replay.game.shutdown();
}

/// A chest with a map in it waits for a search, and can see the packs change
/// before it is filled.
#[test]
fn a_chest_that_waits_for_a_map_rolls_what_there_is_by_then() {
    if !alone() {
        return;
    }
    let map = r##"{"pools": [{"rolls": 1, "entries": [{"type": "item", "name": "map",
        "modifier": {"type": "exploration_map", "destination": "#minecraft:village",
            "skip_existing_chunks": false}}]}]}"##;
    let map = files(&[("data/t/loot_table/box.json", map)]);
    let mut replay = with_config(&map, r#"{"level-type": "minecraft:flat"}"#);
    for (z, next, holds) in [(1, emerald(), one("emerald")), (2, vec![], (vec![], None))] {
        let pos = BlockPos::new(2, -60, z);
        run(
            &mut replay,
            &format!("setblock 2 -60 {z} chest{{LootTable:\"t:box\"}}"),
        );
        ready(&mut replay, &next);
        replay.click(pos);
        assert!(replay.game.world.waiting_for_map(pos));
        replay.game.run_later();
        assert!(replay.game.later.is_empty());
        let deadline = Instant::now() + Duration::from_secs(60);
        while replay.game.world.waiting_for_map(pos) {
            assert!(Instant::now() < deadline, "the search hangs");
            std::thread::sleep(Duration::from_millis(1));
            replay.tick();
        }
        assert_eq!(chest(&replay, pos), holds);
        swap(&mut replay, &map);
    }
    replay.game.shutdown();
}

/// A function carries on with its own lines, and its rolls use the tables of
/// the moment.
#[test]
fn a_function_that_waits_rolls_the_tables_there_are_by_then() {
    if !alone() {
        return;
    }
    let mut old = files(&[
        ("data/t/loot_table/box.json", &table("gold_ingot")),
        (
            "data/t/function/later.mcfunction",
            "loot give @s loot t:box\nspreadplayers 3000 3000 1 9 false @s\nloot give @s loot t:box\nexecute if predicate t:yes run say yes",
        ),
        (
            "data/t/predicate/yes.json",
            r#"{"type": "random_chance", "chance": 1}"#,
        ),
    ]);
    let mut replay = with(&old);
    old[0].1 = table("emerald");
    old.truncate(1);
    // The function starts on the old tables and waits for its chunks behind
    // the reload.
    ready(&mut replay, &old);
    replay.say(0, "function t:later", 4);
    assert_eq!(replay.game.later.len(), 2);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !replay.game.later.is_empty() {
        assert!(Instant::now() < deadline, "the function hangs");
        std::thread::sleep(Duration::from_millis(1));
        replay.tick();
    }
    let said = lines(&replay.chat());
    assert!(!said.iter().any(|line| line.contains("yes")), "{said:?}");
    for item in ["gold_ingot", "emerald"] {
        let said = run(&mut replay, &format!("clear Alice {item}"));
        assert_eq!(said, ["Removed 1 item(s) from player Alice"], "{item}");
    }
    replay.game.shutdown();
}

/// Files that each lead to `fan` more of the next, `deep` times over.
fn fan(folder: &str, deep: usize, last: &str, link: impl Fn(&str) -> String) -> Files {
    let path = |i: usize| format!("data/t/{folder}/f{i}.json");
    let mut files = vec![(path(deep), last.to_owned())];
    files.extend((0..deep).map(|i| (path(i), link(&format!("t:f{}", i + 1)))));
    files
}

/// Everything here loads, as in vanilla. What it asks for comes to an end
/// anyway, and soon.
#[test]
fn packs_that_ask_for_too_much_are_cut_short() {
    if !alone() {
        return;
    }
    let many = |one: &str| vec![one; 50].join(",");
    let huge = r#"{"pools": [{"rolls": 2147483647, "entries": [
        {"type": "item", "name": "stone", "modifier": {"type": "set_count", "count": 2147483647}}]}]}"#;
    let filled = r#"{"pools": [{"rolls": 1, "entries": [{"type": "item", "name": "chest", "modifier":
        {"type": "set_contents", "component": "container", "entries": [
            {"type": "loot_table", "value": "t:huge"}]}}]}]}"#;
    let mut pack = files(&[
        ("data/t/loot_table/huge.json", huge),
        ("data/t/loot_table/filled.json", filled),
        ("data/minecraft/loot_table/blocks/dirt.json", huge),
        ("data/minecraft/loot_table/entities/pig.json", huge),
    ]);
    pack.extend(fan("loot_table", 12, &table("stone"), |next| {
        let entry = format!(r#"{{"type": "loot_table", "value": "{next}"}}"#);
        format!(
            r#"{{"pools": [{{"rolls": 50, "entries": [{}]}}]}}"#,
            many(&entry)
        )
    }));
    let never = r#"{"type": "random_chance", "chance": 0}"#;
    pack.extend(fan("predicate", 12, never, |next| {
        let term = format!("\"{next}\"");
        format!(r#"{{"type": "any_of", "terms": [{}]}}"#, many(&term))
    }));
    let more = r#"{"type": "set_count", "count": 1, "add": true}"#;
    pack.extend(fan("item_modifier", 12, more, |next| {
        let step = format!("\"{next}\"");
        format!(r#"{{"type": "sequence", "functions": [{}]}}"#, many(&step))
    }));
    // Small files that make big items.
    let lines = r#"{"type": "set_lore", "mode": "append", "lore": ["a", "b"]}"#;
    let long = "x".repeat(50_000);
    let data = format!(r#"{{"type": "set_custom_data", "tag": {{"a": "{long}"}}}}"#);
    pack.extend(fan("item_modifier/lines", 6, lines, |next| {
        let step = format!("\"{next}\"").replace(":", ":lines/");
        format!(r#"{{"type": "sequence", "functions": [{}]}}"#, many(&step))
    }));
    pack.extend(fan("item_modifier/data", 6, &data, |next| {
        let step = format!("\"{next}\"").replace(":", ":data/");
        format!(r#"{{"type": "sequence", "functions": [{}]}}"#, many(&step))
    }));
    let one = r#"{"type": "set_components", "components": {"max_stack_size": 1}}"#;
    pack.extend(fan("loot_table/nest", 6, &table("chest"), |next| {
        let next = next.replace(":", ":nest/");
        format!(
            r#"{{"pools": [{{"rolls": 1, "entries": [{{"type": "item", "name": "chest", "modifier": [
                {one}, {{"type": "set_contents", "component": "container", "entries": [
                    {{"type": "loot_table", "value": "{next}"}}]}},
                {{"type": "set_count", "count": 256}}]}}]}}]}}"#
        )
    }));
    pack.extend(files(&[(
        "data/t/loot_table/copies.json",
        &format!(
            r#"{{"pools": [{{"rolls": 1, "entries": [{{"type": "item", "name": "stone", "modifier": [
                {data}, {{"type": "set_count", "count": 2147483647}}]}}]}}]}}"#
        ),
    )]));
    let mut replay = with(&pack);
    let mut quick = |command: &str| {
        let start = Instant::now();
        let said = run(&mut replay, command);
        let took = start.elapsed();
        assert!(took < Duration::from_secs(20), "{command}: {took:?}");
        said
    };
    quick("reload");
    for table in ["huge", "filled", "f0", "nest/f0", "copies"] {
        quick("clear Alice");
        quick(&format!("loot give Alice loot t:{table}"));
        quick(&format!("loot spawn 5 -60 5 loot t:{table}"));
        quick("kill @e[type=item]");
    }
    quick("setblock 5 -60 5 dirt");
    quick("setblock 5 -60 5 air destroy");
    quick("summon pig 5 -60 5");
    quick("kill @e[type=pig]");
    assert!(
        quick("execute if predicate t:f0 run say yes")
            .iter()
            .all(|line| !line.contains("yes"))
    );
    quick("item replace entity Alice weapon with stone");
    for modifier in ["f0", "lines/f0", "data/f0"] {
        quick(&format!("item modify entity Alice weapon t:{modifier}"));
    }
    // A selector asks it of everybody.
    quick("execute as @e[predicate=t:f0] run say yes");
    let items = replay.game.entities.len();
    assert!(items < 40_000, "{items} entities");
    replay.tick();

    // The next tick's ordinary drops still come.
    run(&mut replay, "clear Alice");
    assert_eq!(
        run(&mut replay, "loot give Alice loot blocks/stone"),
        ["Dropped 1 [Cobblestone]"]
    );
    replay.game.shutdown();
}

/// Files nested without end are refused where they are read, on the thread
/// that reads them, and in what a command writes out.
#[test]
fn definitions_nested_too_deeply_are_refused() {
    if !alone() {
        return;
    }
    let nest = |deep: usize| {
        let open = r#"{"type": "inverted", "term": "#.repeat(deep);
        format!(
            r#"{open}{{"type": "random_chance", "chance": 1}}{}"#,
            "}".repeat(deep)
        )
    };
    let pack = |deep| files(&[("data/t/predicate/deep.json", &nest(deep))]);
    let mut replay = with(&pack(100));
    let holds = |replay: &mut Replay, test: &str| {
        let said = run(replay, &format!("execute if predicate {test}"));
        said == ["Test passed"]
    };
    assert!(holds(&mut replay, "t:deep"));
    for deep in [200, 100_000] {
        put(&world(&replay), "p", &pack(deep));
        let said = run(&mut replay, "reload");
        assert_eq!(said[1], "Reload failed; keeping old data", "{said:?}");
        assert!(holds(&mut replay, "t:deep"));
        assert!(!holds(&mut replay, &nest(deep)));
    }
    replay.game.shutdown();
}

/// Packs in `mods/` lie under the world's, and both over vanilla's own.
#[test]
fn the_last_pack_with_a_table_has_the_say() {
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // The process is this test's own.
    std::env::set_current_dir(dir.path()).unwrap();
    let dirt = |item: &str| {
        let table = table(item);
        files(&[("data/minecraft/loot_table/blocks/dirt.json", &table)])
    };
    put(dir.path(), "../mods/m", &dirt("diamond"));
    put(dir.path(), "a", &dirt("gold_ingot"));
    put(dir.path(), "b", &dirt("emerald"));
    // Takes every table for dirt under it away.
    let filter = r#"{"pack": {"description": "", "min_format": 1, "max_format": 1000}, "filter":
        {"block": [{"namespace": "minecraft", "path": "^loot_table/blocks/dirt\\.json"}]}}"#;
    put(dir.path(), "c", &files(&[("pack.mcmeta", filter)]));
    let mut replay = Replay::open(dir, CONFIG);
    replay.join("Alice");
    replay.arrive();
    let mut dug = |change: &str| {
        run(&mut replay, change);
        run(&mut replay, "setblock 4 -60 4 dirt");
        run(&mut replay, "loot give Alice mine 4 -60 4").remove(0)
    };
    let from = |item| format!("Dropped 1 [{item}] from loot table minecraft:blocks/dirt");
    assert_eq!(
        dug("datapack list"),
        "Dropped 0 items from loot table minecraft:blocks/dirt"
    );
    assert_eq!(dug("datapack disable \"file/c\""), from("Emerald"));
    assert_eq!(dug("datapack disable \"file/b\""), from("Gold Ingot"));
    assert_eq!(dug("datapack disable \"file/a\""), from("Diamond"));
    assert_eq!(dug("datapack enable \"file/b\""), from("Emerald"));
    replay.game.shutdown();
}
