//! Loot tables, predicates and item modifiers from packs: what a reload does
//! to a roll under way, and packs that ask for far too much.

use glowberry_data::definitions;
use glowberry_protocol::packets::block::BlockPos;

use super::{
    super::{Stage, advance},
    *,
};
use crate::{block_entity::BlockEntityData, game::tables::watch};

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
    let wait = Wait::new("the reload");
    loop {
        advance(&mut replay.game);
        let reloads = replay.game.reloads.as_ref().unwrap();
        if matches!(reloads.current.as_ref().unwrap().stage, Stage::Done(_)) {
            return;
        }
        wait.on_thread();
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
fn spawner_skips_empty_equipment_rolls() {
    if !alone() {
        return;
    }
    let gear = r#"{"pools":[
        {"rolls":1,"entries":[{"type":"item","name":"diamond"}]},
        {"rolls":1,"entries":[{"type":"item","name":"stick","modifier":{"type":"set_count","count":0}}]}
    ]}"#;
    let mut replay = with(&files(&[("data/t/loot_table/gear.json", gear)]));
    run(
        &mut replay,
        r#"setblock 3 -60 4 spawner{Delay:0s,SpawnCount:1s,SpawnData:{entity:{id:"minecraft:pig",NoAI:1b,Pos:[3.5d,-60.0d,2.5d]},equipment:{loot_table:"t:gear"},custom_spawn_rules:{}}}"#,
    );
    replay.wait(0.2);
    let entities = &replay.game.entities;
    let pig = entities
        .mob_slots()
        .map(|slot| entities.mob(slot))
        .find(|mob| mob.pos == [3.5, -60., 2.5])
        .expect("spawner pig");
    assert_eq!(pig.equipment("mainhand").item().name(), "minecraft:diamond");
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
        let mut wait = Wait::new("the map's destination");
        while replay.game.world.waiting_for_map(pos) {
            wait.on_world(&replay.game.world);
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
    let mut wait = Wait::new("the function");
    while !replay.game.later.is_empty() {
        wait.on_world(&replay.game.world);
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
fn packs_that_ask_for_too_much_are_stopped() {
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
    // Without the limits none of these would come back.
    let mut quick = |command: &str| run(&mut replay, command);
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

/// Whatever is stopped partway leaves items, blocks and what is in them as
/// they were.
#[test]
fn what_is_stopped_costs_nothing() {
    if !alone() {
        return;
    }
    let fifty = |one: &str| vec![one; 50].join(",");
    // A count that can't be worked out is a zero, and this one never is.
    let mut pack = fan(
        "context_int_provider",
        5,
        r#"{"type": "score", "target": {
        "type": "fixed", "name": "x"}, "score": "x"}"#,
        |next| {
            let inputs = fifty(&format!("\"{next}\""));
            format!(r#"{{"type": "add", "inputs": [{inputs}]}}"#)
        },
    );
    let count = r#"{"type": "set_count", "count": "t:f0"}"#;
    let limit = r#"{"type": "limit_count", "limit": {"max": "t:f0"}}"#;
    let heavy = |item: &str| {
        format!(
            r#"{{"pools": [{{"rolls": 3, "entries": [{{"type": "item", "name": "{item}"}}]}},
                {{"rolls": "t:f0", "entries": []}}]}}"#
        )
    };
    pack.extend(files(&[
        ("data/t/item_modifier/count.json", count),
        ("data/t/item_modifier/limit.json", limit),
        (
            "data/t/item_modifier/half.json",
            &format!(
                r#"{{"type": "sequence", "functions": [{{"type": "set_name", "name": "Half"}}, {count}]}}"#
            ),
        ),
        ("data/t/loot_table/box.json", &heavy("dirt")),
        (
            "data/minecraft/loot_table/chests/simple_dungeon.json",
            &heavy("dirt"),
        ),
        (
            "data/minecraft/loot_table/blocks/shulker_box.json",
            &heavy("dirt"),
        ),
    ]));
    let mut replay = with(&pack);
    let failed = ["An unexpected error occurred while trying to execute that command"];

    let pos = BlockPos::new(2, -60, 1);
    run(
        &mut replay,
        "setblock 2 -60 1 chest{Items:[{Slot:0b,id:stone,count:7}]}",
    );
    run(
        &mut replay,
        "summon armor_stand 5 -60 5 {equipment:{mainhand:{id:stone,count:7}}}",
    );
    run(&mut replay, "item replace entity Alice weapon with stone 7");
    for modifier in ["count", "limit", "half"] {
        for target in [
            "entity Alice weapon",
            "block 2 -60 1 container.0",
            "entity @e[type=armor_stand] weapon",
        ] {
            let said = run(&mut replay, &format!("item modify {target} t:{modifier}"));
            assert_eq!(said, failed, "{modifier} on {target}");
            let kept = format!("execute if items {target} stone[!custom_name]");
            let kept = run(&mut replay, &kept);
            assert_eq!(kept, ["Test passed. Count: 7"], "{modifier} on {target}");
        }
        let copy = "item replace entity Alice weapon from block 2 -60 1 container.0";
        assert_eq!(run(&mut replay, &format!("{copy} t:{modifier}")), failed);
        let kept = "execute if items entity Alice weapon stone[!custom_name]";
        assert_eq!(run(&mut replay, kept), ["Test passed. Count: 7"]);
    }
    assert_eq!(chest(&replay, pos).0, [("minecraft:stone".to_owned(), 7)]);
    let place = "loot replace block 2 -60 1 container.0 loot t:box";
    assert_eq!(run(&mut replay, place), failed);
    assert_eq!(chest(&replay, pos).0, [("minecraft:stone".to_owned(), 7)]);

    // A chest and a cart stay shut, with nothing going in meanwhile.
    let shut = (Vec::new(), Some("t:box".to_owned()));
    run(&mut replay, "setblock 2 -60 1 air");
    run(&mut replay, "setblock 2 -60 1 chest{LootTable:\"t:box\"}");
    replay.click(pos);
    assert!(replay.game.players[0].open_container.is_none());
    let put = "item replace block 2 -60 1 container.0 with stone";
    assert_eq!(run(&mut replay, put), failed);
    run(
        &mut replay,
        "setblock 2 -59 1 hopper{Items:[{Slot:0b,id:stone,count:7}]}",
    );
    replay.wait(1.0);
    assert_eq!(chest(&replay, pos), shut);
    assert_eq!(
        chest(&replay, BlockPos::new(2, -59, 1)).0,
        [("minecraft:stone".to_owned(), 7)]
    );
    run(
        &mut replay,
        "summon chest_minecart 5 -60 2 {LootTable:\"t:box\"}",
    );
    let cart = "@e[type=chest_minecart,limit=1]";
    let put = format!("item replace entity {cart} container.0 with stone");
    assert_eq!(run(&mut replay, &put), failed);
    let table = run(&mut replay, &format!("data get entity {cart} LootTable"));
    assert!(table[0].contains("t:box"), "{table:?}");

    // What breaks can't try again, so it goes by vanilla's own table.
    run(&mut replay, "gamerule random_tick_speed 0");
    run(&mut replay, "setblock 2 -59 1 air");
    run(&mut replay, "setblock 2 -60 1 air");
    run(&mut replay, "kill @e[type=!player]");
    run(&mut replay, "clear Alice");
    run(
        &mut replay,
        "setblock 2 -60 1 chest{LootTable:\"chests/simple_dungeon\",LootTableSeed:42L}",
    );
    run(&mut replay, "setblock 2 -60 1 air destroy");
    let spilt = run(&mut replay, "execute if entity @e[type=item]");
    assert_ne!(spilt, ["Test passed. Count: 1"], "only the chest");
    let dirt = "execute if items entity @e[type=item] contents dirt";
    assert_eq!(run(&mut replay, dirt), ["Test failed"]);
    run(&mut replay, "kill @e[type=item]");
    run(
        &mut replay,
        "setblock 2 -60 1 shulker_box{Items:[{Slot:3b,id:emerald,count:5}]}",
    );
    run(&mut replay, "setblock 2 -60 1 air destroy");
    let kept = "execute if items entity @e[type=item] contents \
        shulker_box[container=[{slot:3,item:{id:emerald,count:5}}]]";
    assert_eq!(run(&mut replay, kept), ["Test passed. Count: 1"]);
    replay.game.shutdown();
}

/// Once a tick's steps are gone packs get no more in it, however many times
/// they ask, but vanilla's own tables go on.
#[test]
fn a_tick_only_has_so_many_steps() {
    if !alone() {
        return;
    }
    let always = r#"{"type": "random_chance", "chance": 1}"#;
    let all = |count: usize| {
        let terms = vec![always; count].join(",");
        format!(r#"{{"type": "all_of", "terms": [{terms}]}}"#)
    };
    let count = |test: &str, times: usize| {
        let line = format!("execute if predicate t:{test} run scoreboard players add {test} n 1\n");
        line.repeat(times)
    };
    let mut pack = files(&[
        ("data/t/predicate/long.json", &all(10_000)),
        ("data/t/predicate/short.json", &all(20)),
        (
            "data/t/function/spend.mcfunction",
            &format!(
                "{}{}loot give Alice loot blocks/stone\n",
                count("long", 200),
                count("short", 200)
            ),
        ),
    ]);
    pack.push((
        "data/t/function/little.mcfunction".into(),
        count("short", 5),
    ));
    let mut replay = with(&pack);
    run(&mut replay, "scoreboard objectives add n dummy");
    let score = |replay: &mut Replay, name: &str| {
        let board = replay.game.world.board();
        let score = board.objective("n").and_then(|n| board.score(name, n));
        score.map_or(0, |score| score.value)
    };
    run(&mut replay, "function t:spend");
    let long = score(&mut replay, "long");
    assert!((1..100).contains(&long), "{long}");
    assert_eq!(score(&mut replay, "short"), 0);
    let given = run(&mut replay, "clear Alice cobblestone");
    assert_eq!(given, ["Removed 1 item(s) from player Alice"]);

    run(&mut replay, "function t:little");
    assert_eq!(score(&mut replay, "short"), 5);
    replay.game.shutdown();
}

/// Going through a long list takes as many steps as it is long, whatever it
/// is a list of.
#[test]
fn long_lists_take_more_steps() {
    if !alone() {
        return;
    }
    const LEN: usize = 100_000;
    let long = |one: &str, len: usize| vec![one; len].join(",");
    let list = |one: &str| long(one, LEN);
    let sums = ["add", "mul", "max", "min", "avg"].map(|how| {
        let number = format!(r#"{{"type": "{how}", "inputs": [{}]}}"#, list("1"));
        let test =
            format!(r#"{{"type": "int_value_check", "value": {number}, "test": {{"min": 1}}}}"#);
        (how, test)
    });
    let tags = format!(
        r#"{{"type": "entity_properties", "entity": "this", "predicate": {{
            "entity_tags": {{"none_of": [{}]}}}}}}"#,
        list(r#""a""#)
    );
    let mut tests = vec![("tags", tags)];
    tests.extend(sums);
    // Of so many pools only the last gives anything.
    let empty = long(r#"{"rolls": 0, "entries": []}"#, 30_000);
    let last = r#"{"rolls": 1, "entries": [{"type": "item", "name": "emerald"}]}"#;
    let mut pack = files(&[(
        "data/t/loot_table/pools.json",
        &format!(r#"{{"pools": [{empty}, {last}]}}"#),
    )]);
    for (name, test) in &tests {
        pack.push((format!("data/t/predicate/{name}.json"), test.clone()));
        pack.push((
            format!("data/t/function/{name}.mcfunction"),
            format!("execute if predicate t:{name} run give Alice emerald\n").repeat(100),
        ));
    }
    pack.push((
        "data/t/function/pools.mcfunction".into(),
        "loot give Alice loot t:pools\n".repeat(100),
    ));
    let mut replay = with(&pack);
    for name in tests.iter().map(|(name, _)| *name).chain(["pools"]) {
        run(&mut replay, "clear Alice");
        run(&mut replay, &format!("function t:{name}"));
        let mut had = 0;
        if let [said] = run(&mut replay, "clear Alice emerald").as_slice() {
            had = said
                .split(' ')
                .nth(1)
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        }
        assert!((1..100).contains(&had), "{name}: {had} of 100");
    }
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

/// One that is stopped whatever it is given.
const ENDLESS: &str = r#"{"rolls": 2147483647, "entries": []}"#;

fn endless() -> String {
    format!(r#"{{"pools": [{ENDLESS}]}}"#)
}

/// A roll that is over leaves its lists where they are.
#[test]
fn a_stopped_roll_does_no_more_work() {
    if !alone() {
        return;
    }
    const LEN: usize = 10_000;
    let long = |one: &str| vec![one; LEN].join(",");
    let pool = |entries: &str| format!(r#"{{"pools": [{{"rolls": 1, "entries": [{entries}]}}]}}"#);
    let item = r#"{"type": "item", "name": "stone"}"#;
    let never =
        r#"{"type": "item", "name": "stone", "condition": {"type": "random_chance", "chance": 0}}"#;
    let tag = |expand: bool| {
        format!(r##"{{"type": "tag", "items": "#minecraft:planks", "expand": {expand}}}"##)
    };
    let slots = r#"{"type": "slot_range", "source": "this", "slots": "hotbar.*"}"#;
    let chest_with = |modifier: &str| {
        pool(&format!(
            r#"{{"type": "item", "name": "chest", "modifier": {modifier}}}"#
        ))
    };
    let sum = format!(r#"{{"type": "add", "inputs": [{}]}}"#, long("1"));
    let children = |kind: &str, of: &str| {
        pool(&format!(
            r#"{{"type": "{kind}", "children": [{}]}}"#,
            long(of)
        ))
    };
    let tables = [
        (
            "pools",
            format!(
                r#"{{"pools": [{}]}}"#,
                long(r#"{"rolls": 0, "entries": []}"#)
            ),
        ),
        ("entries", pool(&long(item))),
        ("group", children("group", item)),
        ("sequence", children("sequence", item)),
        ("alternatives", children("alternatives", never)),
        ("expanded", pool(&long(&tag(true)))),
        (
            "members",
            format!(
                r#"{{"pools": [{{"rolls": {LEN}, "entries": [{}]}}]}}"#,
                tag(false)
            ),
        ),
        (
            "slots",
            pool(&format!(
                r#"{{"type": "slots", "slot_source": {{"type": "group", "terms": [{}]}}}}"#,
                long(slots)
            )),
        ),
        (
            "contents",
            chest_with(&format!(
                r#"{{"type": "set_contents", "component": "container", "entries": [{}]}}"#,
                long(item)
            )),
        ),
        (
            "modifiers",
            chest_with(&format!(
                "[{}]",
                long(r#"{"type": "set_count", "count": 1}"#)
            )),
        ),
        (
            "number",
            format!(r#"{{"pools": [{{"rolls": {sum}, "entries": []}}]}}"#),
        ),
        (
            "test",
            format!(
                r#"{{"pools": [{{"rolls": 1, "entries": [], "condition": {{"type": "all_of", "terms": [{}]}}}}]}}"#,
                long(r#"{"type": "random_chance", "chance": 1}"#)
            ),
        ),
    ];
    let pack = tables.iter();
    let pack = pack.map(|(name, table)| (format!("data/t/loot_table/{name}.json"), table.clone()));
    let mut replay = with(&pack.collect::<Files>());
    for (name, _) in &tables {
        // Stopped at the start, on the way in and somewhere in the list.
        for steps in [0, 1_000, 6_000, 12_000, 18_000, 25_000] {
            watch::leave(steps);
            let command = format!("loot replace entity Alice weapon loot t:{name}");
            replay.say(0, &command, 4);
            assert_eq!(watch::late(), 0, "{name} with {steps}");
        }
        watch::leave(1_000);
        replay.say(0, &format!("loot spawn 5 -60 5 loot t:{name}"), 4);
        assert_eq!(watch::left(), 0, "{name}");
    }
    replay.game.shutdown();
}

/// The limit on stacks holds for a pack's table that one of vanilla's names,
/// even for plain items and for what a furnace has made of them.
#[test]
fn nested_tables_keep_to_the_limit_on_stacks() {
    if !alone() {
        return;
    }
    // More stacks than one roll can have, but few enough to be counted.
    let many = |item: &str| {
        table(item).replace(
            "\"}]",
            "\", \"modifier\": {\"type\": \"set_count\", \"count\": 640000}}]",
        )
    };
    let mut replay = with(&files(&[
        (
            "data/minecraft/loot_table/entities/sheep/white.json",
            &many("dirt"),
        ),
        (
            "data/minecraft/loot_table/gameplay/fishing/fish.json",
            &many("cod"),
        ),
    ]));
    run(&mut replay, "difficulty easy");
    run(
        &mut replay,
        "item replace entity Alice weapon with \
            diamond_sword[enchantments={looting:255,fire_aspect:1}]",
    );
    let failed = ["An unexpected error occurred while trying to execute that command"];
    for mob in ["sheep", "elder_guardian"] {
        run(
            &mut replay,
            &format!("summon {mob} 9 -60 9 {{NoAI:1b,Color:0b}}"),
        );
        let said = run(
            &mut replay,
            &format!("loot spawn 5 -60 5 kill @e[type={mob},limit=1]"),
        );
        assert_eq!(said, failed, "{mob}");
        let items = run(&mut replay, "execute if entity @e[type=item]");
        assert_eq!(items, ["Test failed"], "{mob}");
        run(&mut replay, "kill @e[type=!player]");
        replay.wait(2.0);
        run(&mut replay, "kill @e[type=item]");
    }
    replay.game.shutdown();
}

/// Hoppers and carts look into a container on every tick. One whose table is
/// stopped must not take every tick's steps, nor be shut for good.
#[test]
fn machines_leave_a_stopped_table_alone() {
    if !alone() {
        return;
    }
    const CHESTS: i32 = 12;
    const GEM: &str = r#"{"rolls": 1, "entries": [{"type": "item", "name": "emerald"}]}"#;
    // This stops for a machine, which is nobody.
    let nobody = r#"{"type": "inverted", "term": {"type": "entity_properties", "entity": "this", "predicate": {}}}"#;
    let somebody = r#"{"type": "entity_properties", "entity": "this", "predicate": {}}"#;
    let given = |test: &str| {
        let pool = ENDLESS.replace(r#""rolls""#, &format!(r#""condition": {test}, "rolls""#));
        format!(r#"{{"pools": [{pool}, {GEM}]}}"#)
    };
    let mut pack = files(&[
        ("data/t/loot_table/shy.json", &given(nobody)),
        ("data/t/loot_table/proud.json", &given(somebody)),
        (
            "data/t/loot_table/slow.json",
            &format!(r#"{{"pools": [{{"rolls": 150000, "entries": []}}, {GEM}]}}"#),
        ),
        ("data/t/loot_table/cart.json", &endless()),
        ("data/t/loot_table/rail.json", &endless()),
    ]);
    let mut stopped = String::new();
    let mut slow = String::new();
    for z in 0..CHESTS {
        pack.push((format!("data/t/loot_table/box{z}.json"), endless()));
        stopped += &format!(
            "setblock 6 -60 {z} hopper\nsetblock 6 -59 {z} chest{{LootTable:\"t:box{z}\"}}\n"
        );
        slow += &format!(
            "setblock 8 -60 {z} hopper\nsetblock 8 -59 {z} chest{{LootTable:\"t:slow\"}}\n"
        );
    }
    stopped += "setblock 6 -60 -2 hopper\nsetblock 6 -59 -2 chest{LootTable:\"t:shy\"}\n\
        setblock 3 -60 3 rail\nsetblock 3 -59 3 chest{LootTable:\"t:cart\"}\n\
        summon hopper_minecart 3.5 -60 3.5\n\
        setblock 3 -60 5 detector_rail\nsummon chest_minecart 3.5 -60 5.5 {LootTable:\"t:rail\"}\n";
    pack.push(("data/t/function/stopped.mcfunction".into(), stopped));
    pack.push(("data/t/function/slow.mcfunction".into(), slow));
    let mut replay = with(&pack);

    // A few rounds, well apart, until every table is known to be too much.
    run(&mut replay, "function t:stopped");
    let mut busy = Vec::new();
    for tick in 0..100 {
        replay.tick();
        if watch::left() < watch::FULL {
            busy.push(tick);
        }
    }
    assert!(busy.len() <= 5, "{busy:?}");
    assert!(busy.windows(2).all(|two| two[1] - two[0] >= 18), "{busy:?}");
    assert!(busy.iter().all(|&tick| tick < 80), "{busy:?}");

    // A player never waits, and isn't nobody.
    let pos = BlockPos::new(6, -59, -2);
    assert_eq!(chest(&replay, pos), (vec![], Some("t:shy".to_owned())));
    run(&mut replay, "tp Alice 5.0 -60 -1.5");
    // Nor does what stops for one count against a machine.
    let proud = BlockPos::new(6, -59, -4);
    run(
        &mut replay,
        "setblock 6 -59 -4 chest{LootTable:\"t:proud\"}",
    );
    replay.click(proud);
    assert_eq!(chest(&replay, proud).1, Some("t:proud".to_owned()));
    run(&mut replay, "setblock 6 -60 -4 hopper");
    replay.wait(0.5);
    assert_eq!(chest(&replay, BlockPos::new(6, -60, -4)), one("emerald"));
    replay.click(pos);
    assert_eq!(chest(&replay, pos), one("emerald"));

    // One that only met an empty budget is filled soon after.
    run(&mut replay, "function t:slow");
    replay.wait(2.0);
    for z in 0..CHESTS {
        assert_eq!(
            chest(&replay, BlockPos::new(8, -60, z)),
            one("emerald"),
            "{z}"
        );
    }

    // A pack that no longer asks for too much gets another chance.
    let mut mended: Files = (0..CHESTS)
        .map(|z| (format!("data/t/loot_table/box{z}.json"), table("emerald")))
        .collect();
    for name in ["cart", "rail"] {
        mended.push((format!("data/t/loot_table/{name}.json"), table("emerald")));
    }
    swap(&mut replay, &mended);
    replay.wait(2.0);
    for z in 0..CHESTS {
        assert_eq!(
            chest(&replay, BlockPos::new(6, -60, z)),
            one("emerald"),
            "{z}"
        );
    }
    for cart in ["hopper", "chest"] {
        let held = format!("execute if items entity @e[type={cart}_minecart] container.* emerald");
        assert_eq!(run(&mut replay, &held), ["Test passed. Count: 1"], "{cart}");
    }
    replay.game.shutdown();
}

/// Making stacks takes steps too, so asking again and again doesn't get a
/// tick any more of them.
#[test]
fn a_tick_only_makes_so_many_stacks() {
    if !alone() {
        return;
    }
    const EACH: i32 = 8_000;
    let many = table("stone").replace(
        "\"}]",
        &format!(
            "\", \"modifier\": {{\"type\": \"set_count\", \"count\": {}}}}}]",
            EACH * 64
        ),
    );
    let ask = "execute store success score made n run \
        loot replace entity Alice weapon loot t:many\n\
        scoreboard players operation all n += made n\n";
    let mut replay = with(&files(&[
        ("data/t/loot_table/many.json", &many),
        ("data/t/function/ask.mcfunction", &ask.repeat(1_000)),
    ]));
    run(&mut replay, "scoreboard objectives add n dummy");
    run(&mut replay, "scoreboard players set all n 0");
    replay.tick();
    replay.say(0, "function t:ask", 4);
    assert_eq!(watch::left(), 0);
    let board = replay.game.world.board();
    let made = board.score("all", board.objective("n").unwrap()).unwrap();
    let stacks = made.value * EACH;
    assert!((EACH..=65_536).contains(&stacks), "{stacks}");
    replay.game.shutdown();
}

/// A pot keeps machines waiting as a chest does, and only machines.
#[test]
fn machines_leave_a_stopped_pot_alone() {
    if !alone() {
        return;
    }
    const POTS: i32 = 5;
    let mut pack = Files::new();
    let mut build = String::new();
    for z in 0..POTS {
        pack.push((format!("data/t/loot_table/pot{z}.json"), endless()));
        build += &format!(
            "setblock 6 -60 {z} hopper\n\
             setblock 6 -59 {z} decorated_pot{{LootTable:\"t:pot{z}\"}}\n"
        );
    }
    pack.push(("data/t/loot_table/gem.json".into(), table("emerald")));
    pack.push(("data/t/function/build.mcfunction".into(), build));
    let mut replay = with(&pack);
    run(&mut replay, "function t:build");
    let busy = (0..100).filter(|_| {
        replay.tick();
        watch::left() < watch::FULL
    });
    let busy = busy.collect::<Vec<_>>();
    assert!(busy.len() <= 2, "{busy:?}");

    // One that only met an empty budget keeps a command waiting, but nobody
    // who clicks on it, nor whoever breaks it.
    let gem = "decorated_pot{LootTable:\"t:gem\"}";
    let put = |replay: &mut Replay| {
        run(replay, "setblock 2 -60 1 air");
        run(replay, &format!("setblock 2 -60 1 {gem}"));
        watch::leave(0);
        let fill = "item replace block 2 -60 1 container.0 with stone";
        for steps in [0, watch::FULL] {
            watch::leave(steps);
            replay.say(0, fill, 4);
        }
        let entity = replay.game.world.block_entity(BlockPos::new(2, -60, 1));
        let BlockEntityData::Display(pot) = &entity.unwrap().data else {
            panic!("no pot");
        };
        assert!(pot.pending().is_some(), "filled too soon");
    };
    let holds = "execute if items block 2 -60 1 container.0 emerald";
    put(&mut replay);
    replay.click(BlockPos::new(2, -60, 1));
    assert_eq!(run(&mut replay, holds), ["Test passed. Count: 1"]);
    put(&mut replay);
    run(&mut replay, "setblock 2 -60 1 air destroy");
    let dropped = "execute if items entity @e[type=item] contents emerald";
    assert_eq!(run(&mut replay, dropped), ["Test passed. Count: 1"]);
    replay.game.shutdown();
}

/// Neither a cart that is given something else nor a container whose packs
/// have changed waits for what stopped it before.
#[test]
fn a_change_ends_the_wait() {
    if !alone() {
        return;
    }
    let slow = |item: &str| {
        let none = r#"{"rolls": 150000, "entries": []}"#;
        table(item).replace("[{\"rolls\"", &format!("[{none}, {{\"rolls\""))
    };
    let pack = |item: &str| {
        files(&[
            ("data/t/loot_table/slow.json", &slow(item)),
            ("data/t/loot_table/gem.json", &table("emerald")),
        ])
    };
    let mut replay = with(&pack("diamond"));
    // The second try has all the steps it needs and still has to wait.
    let stop = |replay: &mut Replay, holder: &str| {
        for steps in [0, watch::FULL] {
            watch::leave(steps);
            let failed = "An unexpected error occurred while trying to execute that command";
            let looked = run(replay, &format!("execute if items {holder} container.1 *"));
            assert_eq!(looked, [failed], "{holder}");
        }
    };
    for kind in ["chest_minecart", "oak_chest_boat"] {
        run(
            &mut replay,
            &format!("summon {kind} 3.5 -60 3.5 {{LootTable:\"t:slow\"}}"),
        );
        let cart = format!("@e[type={kind},limit=1]");
        let filled = format!("execute if items entity {cart} container.1 emerald");
        for change in ["LootTable:\"t:gem\"", "Items:[{Slot:3b,id:emerald}]"] {
            stop(&mut replay, &format!("entity {cart}"));
            replay.say(0, &format!("data merge entity {cart} {{{change}}}"), 4);
            replay.say(
                0,
                &format!("item replace entity {cart} container.1 with emerald"),
                4,
            );
            let passed = run(&mut replay, &filled);
            assert_eq!(passed, ["Test passed. Count: 1"], "{kind} {change}");
            run(
                &mut replay,
                &format!("data merge entity {cart} {{Items:[],LootTable:\"t:slow\"}}"),
            );
        }
    }

    run(&mut replay, "setblock 2 -60 1 chest{LootTable:\"t:slow\"}");
    stop(&mut replay, "block 2 -60 1");
    let started = replay.game.world.game_time();
    ready(&mut replay, &pack("emerald"));
    replay.tick();
    replay.say(0, "item replace block 2 -60 1 container.1 with emerald", 4);
    assert!(replay.game.world.game_time() < started + 15);
    assert_eq!(chest(&replay, BlockPos::new(2, -60, 1)).1, None);
    replay.game.shutdown();
}

/// Any finite number loads, however large.
#[test]
fn huge_numbers_stay_in_range() {
    if !alone() {
        return;
    }
    let bonus = r#"{"pools": [{"rolls": 1, "bonus_rolls": 1e38,
        "entries": [{"type": "item", "name": "stone"}]}]}"#;
    let looting = r#"{"pools": [{"rolls": 1, "entries": [{"type": "item", "name": "bone", "modifier": [
        {"type": "enchanted_count_increase", "enchantment": "looting", "count": 1e38},
        {"type": "limit_count", "limit": {"max": 3}}]}]}]}"#;
    let mut replay = with(&files(&[
        ("data/t/loot_table/box.json", bonus),
        ("data/minecraft/loot_table/entities/pig.json", looting),
    ]));
    run(&mut replay, "attribute Alice luck base set 1024");
    replay.tick();
    let pos = BlockPos::new(2, -60, 1);
    run(&mut replay, "setblock 2 -60 1 chest{LootTable:\"t:box\"}");
    replay.click(pos);
    assert_eq!(chest(&replay, pos), (vec![], Some("t:box".to_owned())));

    run(
        &mut replay,
        "item replace entity Alice weapon with diamond_sword[enchantments={looting:3}]",
    );
    run(&mut replay, "summon pig 9 -60 9 {NoAI:1b}");
    run(&mut replay, "loot give Alice kill @e[type=pig,limit=1]");
    let given = run(&mut replay, "clear Alice bone");
    assert_eq!(given, ["Removed 3 item(s) from player Alice"]);
    replay.game.shutdown();
}

/// Vaults and brushes keep the key and the table for another go.
#[test]
fn a_stopped_vault_or_brush_can_be_tried_again() {
    if !alone() {
        return;
    }
    // Vanilla's own would give something, which must not come out instead.
    let id = "minecraft:chests/simple_dungeon";
    let path = "data/minecraft/loot_table/chests/simple_dungeon.json";
    let mut replay = with(&files(&[(path, &endless())]));
    run(&mut replay, "gamemode survival Alice");
    let vault = format!(
        "setblock 2 -60 1 vault[vault_state=active]{{config:{{loot_table:\"{id}\",\
            key_item:{{id:stone,count:1}}}},server_data:{{}}}}"
    );
    run(&mut replay, &vault);
    run(&mut replay, "item replace entity Alice weapon with stone 2");
    let sand = BlockPos::new(0, -61, 0);
    let buried = format!("setblock 0 -61 0 suspicious_sand{{LootTable:\"{id}\"}}");
    run(&mut replay, &buried);
    run(&mut replay, "tp Alice 0.5 -60 0.5 0 90");
    let state = |replay: &Replay| {
        let entity = replay.game.world.block_entity(sand).unwrap();
        let BlockEntityData::Brush(brush) = &entity.data else {
            panic!("no brushable block");
        };
        let item = brush.data.compound("item").and_then(|item| item.str("id"));
        (
            brush.strokes,
            brush.data.contains("LootTable"),
            item.map(str::to_owned),
        )
    };
    let go = |replay: &mut Replay| {
        replay.click(BlockPos::new(2, -60, 1));
        let index = replay.game.locate(1).unwrap();
        let hand = glowberry_protocol::packets::block::Hand::Main;
        replay.game.tick_brush(index, hand, 5);
    };
    go(&mut replay);
    let keys = "execute if items entity Alice weapon stone";
    assert_eq!(run(&mut replay, keys), ["Test passed. Count: 2"]);
    assert_eq!(state(&replay), (0, true, None));

    swap(&mut replay, &files(&[(path, &table("emerald"))]));
    go(&mut replay);
    assert_eq!(run(&mut replay, keys), ["Test passed. Count: 1"]);
    let item = Some("minecraft:emerald".to_owned());
    assert_eq!(state(&replay), (1, false, item));
    replay.game.shutdown();
}

/// The file only says that an advancement is done, so its reward has to be
/// in there too, even one the tick had no steps left for.
#[test]
fn a_reward_that_was_stopped_still_comes() {
    if !alone() {
        return;
    }
    let mut replay = with(&files(&[
        ("data/t/loot_table/gem.json", &table("emerald")),
        (
            "data/t/advancement/gem.json",
            r#"{"criteria": {"a": {"trigger": "inventory_changed",
                "conditions": {"items": [{"items": "diamond"}]}}},
                "rewards": {"loot": ["t:gem"]}}"#,
        ),
    ]));
    let has = |replay: &mut Replay| {
        run(replay, "execute if items entity Alice container.* emerald")
            == ["Test passed. Count: 1"]
    };
    // It comes with the next tick.
    watch::leave(0);
    replay.say(0, "advancement grant Alice only t:gem", 4);
    assert_eq!(replay.game.players[0].owed, ["t:gem"]);
    replay.tick();
    assert!(has(&mut replay), "in the next tick");

    // Or with a save, before that is written.
    let again = |replay: &mut Replay| {
        run(replay, "clear Alice");
        run(replay, "advancement revoke Alice only t:gem");
    };
    again(&mut replay);
    watch::leave(0);
    replay.say(0, "advancement grant Alice only t:gem", 4);
    replay.game.save();
    let held = |replay: &Replay| {
        let inventory = &replay.game.players[0].inventory;
        (0..46).any(|slot| inventory.slot(slot).item().name() == "minecraft:emerald")
    };
    assert!(held(&replay), "with a save");

    // Or as they leave, with something they still had on the cursor.
    let leaves: [fn(Replay) -> Replay; 2] = [
        |mut replay| {
            replay.leave("Alice");
            replay
        },
        |Replay { game, dir, .. }| {
            game.shutdown();
            Replay::open(dir, CONFIG)
        },
    ];
    for leave in leaves {
        again(&mut replay);
        let diamond = ItemId::from_name("minecraft:diamond").unwrap();
        let carried = glowberry_protocol::item::ItemStack::new(diamond, 1, None);
        replay.game.players[0].inventory.carried = carried;
        watch::leave(0);
        replay = leave(replay);
        replay.rejoin("Alice");
        replay.arrive();
        assert!(has(&mut replay), "after leaving");
    }
    replay.game.shutdown();
}

#[test]
fn cancelled_map_commands_leave_the_sequence_and_destination_alone() {
    if !alone() {
        return;
    }
    let map = r##"{"random_sequence":"t:maps","pools":[{"rolls":1,"entries":[
        {"type":"item","name":"map"},{"type":"item","name":"map"}],
        "modifier":{"type":"exploration_map","destination":"#minecraft:village","skip_existing_chunks":false}}]}"##;
    let files = files(&[("data/t/loot_table/box.json", map)]);
    let mut replay = with_config(
        &files,
        r#"{"level-type":"minecraft:flat","level-seed":"42"}"#,
    );
    let pos = BlockPos::new(2, -60, 0);
    let command = "loot insert 2 -60 0 loot t:box";
    let barrel = r#"setblock 2 -60 0 barrel{Items:[{Slot:0b,id:"minecraft:stick",count:1}]}"#;
    let before = replay.game.world.sequence("t:maps").state();
    run(&mut replay, barrel);
    replay.say(0, command, 4);
    assert_eq!(replay.game.later.len(), 1);
    replay.say(0, "setblock 2 -60 0 air", 4);
    replay.say(0, barrel, 4);
    replay.tick();
    assert!(replay.game.later.is_empty());
    assert_eq!(chest(&replay, pos), one("stick"));
    ready(&mut replay, &emerald());
    replay.say(0, command, 4);
    assert_eq!(replay.game.later.len(), 2);
    replay.tick();
    assert_eq!(chest(&replay, pos), one("stick"));
    swap(&mut replay, &files);
    replay.say(0, command, 4);
    assert_eq!(replay.game.later.len(), 1);
    replay.leave("Alice");
    replay.game.run_later();
    assert!(replay.game.later.is_empty());
    assert_eq!(chest(&replay, pos), one("stick"));
    assert_eq!(replay.game.world.sequence("t:maps").state(), before);
    replay.game.shutdown();
}

fn map_world() -> Replay {
    let map = r##"{"type":"item","name":"plains_village_map","modifier":{"type":"exploration_map","destination":"#minecraft:village","skip_existing_chunks":false}}"##;
    let pool = format!(r#"{{"rolls":1,"entries":[{map}]}}"#);
    let named = format!(
        r#"{{"random_sequence":"t:maps","pools":[{pool},{{"rolls":1,"entries":[{{"type":"item","name":"stick","modifier":{{"type":"set_count","count":{{"type":"uniform","min":1,"max":60}}}}}}]}}]}}"#
    );
    let weighted = format!(
        r#"{{"pools":[{{"rolls":1,"entries":[{map},{{"type":"item","name":"apple"}}]}}]}}"#
    );
    let mut replay = with_config(
        &files(&[
            ("data/t/loot_table/map.json", &named),
            (
                "data/t/loot_table/plain.json",
                &named.replace(&pool, r#"{"rolls":1,"entries":[]}"#),
            ),
            ("data/t/loot_table/weighted.json", &weighted),
            (
                "data/minecraft/trade_set/farmer/level_1.json",
                r#"{"random_sequence":"t:maps","amount":1,"trades":["t:map"]}"#,
            ),
            (
                "data/minecraft/trade_set/fisherman/level_1.json",
                r#"{"amount":1,"trades":["t:chance"]}"#,
            ),
            (
                "data/t/villager_trade/chance.json",
                r##"{"merchant_predicate":{"type":"random_chance","chance":0.5},"wants":{"id":"stick"},"gives":{"id":"map"},"given_item_modifier":{"type":"exploration_map","destination":"#minecraft:village","skip_existing_chunks":false}}"##,
            ),
            (
                "data/t/villager_trade/map.json",
                r##"{"wants":{"id":"stick"},"gives":{"id":"map"},"given_item_modifier":{"type":"exploration_map","destination":"#minecraft:village","skip_existing_chunks":false}}"##,
            ),
        ]),
        r#"{"level-type":"minecraft:flat"}"#,
    );
    run(&mut replay, "random reset t:maps 42 false false");
    run(&mut replay, "setblock 2 -60 0 barrel");
    replay
}

const MAP: &str = "loot insert 2 -60 0 loot t:map";
const PLAIN: &str = "loot insert 2 -60 0 loot t:plain";
const BARREL: BlockPos = BlockPos::new(2, -60, 0);

#[test]
fn map_commands_queue_in_draw_order() {
    if !alone() {
        return;
    }
    let mut r = map_world();
    let before = r.game.world.sequence("t:maps").state();
    r.say(0, "loot replace block 2 -60 0 container.0 loot t:map", 4);
    r.say(0, "loot replace block 2 -60 0 container.2 loot t:map", 4);
    r.say(0, "loot give @s loot t:plain", 4);
    assert_eq!(r.game.later.len(), 3);
    assert_eq!(r.game.world.sequence("t:maps").state(), before);
    run(&mut r, "say finish");
    assert_eq!(
        chest(&r, BARREL)
            .0
            .iter()
            .map(|(_, n)| *n)
            .collect::<Vec<_>>(),
        [1, 25, 1, 19]
    );
    r.game.shutdown();
}

#[test]
fn map_commands_keep_the_roll_across_a_reset() {
    if !alone() {
        return;
    }
    let mut r = map_world();
    r.say(0, MAP, 4);
    r.say(0, "random reset t:maps 1234 false false", 4);
    let reset = r.game.world.sequence("t:maps").state();
    run(&mut r, "say finish");
    assert_eq!(chest(&r, BARREL).0[1].1, 25);
    assert_eq!(r.game.world.sequence("t:maps").state(), reset);
    r.game.shutdown();
}

#[test]
fn map_commands_wait_for_a_merchant_and_release_on_cancellation() {
    if !alone() {
        return;
    }
    let mut r = map_world();
    run(
        &mut r,
        r#"summon villager 1 -60 0.5 {NoAI:1b,Tags:[farmer],VillagerData:{profession:"minecraft:farmer",level:1,type:"minecraft:plains"}}"#,
    );
    let slot = r.tagged("farmer");
    r.game.use_villager(0, slot, true);
    assert_eq!(r.game.trade_draws.len(), 1);
    r.say(0, PLAIN, 4);
    assert_eq!(r.game.later.len(), 1);
    run(&mut r, "say finish");
    assert_eq!(chest(&r, BARREL).0[0].1, 19);
    r.say(0, MAP, 4);
    r.say(0, "setblock 2 -60 0 air", 4);
    r.game.run_later();
    let before = r.game.world.sequence("t:maps").state();
    r.say(0, "loot give @s loot t:plain", 4);
    assert!(r.game.later.is_empty());
    assert_ne!(r.game.world.sequence("t:maps").state(), before);
    r.game.shutdown();
}

#[test]
fn map_commands_keep_unsequenced_choices() {
    if !alone() {
        return;
    }
    let mut r = map_world();
    let seed = |pick| {
        (0..)
            .map(crate::rng::Rng::seeded)
            .find(|rng| rng.clone().below(2) == pick)
            .unwrap()
    };
    r.game.world.rng = seed(0);
    r.say(0, "loot insert 2 -60 0 loot t:weighted", 4);
    assert_eq!(r.game.later.len(), 1);
    let mut wait = Wait::new("weighted map");
    while !r.game.later.is_empty() {
        r.game.world.rng = seed(1);
        wait.on_world(&r.game.world);
        r.tick();
    }
    assert_eq!(chest(&r, BARREL), one("plains_village_map"));
    r.game.shutdown();
}

#[test]
fn map_commands_unsequenced_merchant_keeps_its_predicate() {
    if !alone() {
        return;
    }
    let mut r = map_world();
    run(
        &mut r,
        r#"summon villager 1 -60 0.5 {NoAI:1b,Tags:[fish],VillagerData:{profession:"minecraft:fisherman",level:1,type:"minecraft:plains"}}"#,
    );
    let slot = r.tagged("fish");
    r.game.world.rng = (0..)
        .map(crate::rng::Rng::seeded)
        .find(|rng| {
            let mut copy = rng.clone();
            copy.below(1);
            copy.next_f32() < 0.5
        })
        .unwrap();
    r.game.use_villager(0, slot, true);
    assert_eq!(r.game.trade_draws.len(), 1);
    let mut wait = Wait::new("merchant");
    while !r.game.trade_draws.is_empty() {
        r.game.world.rng = (0..)
            .map(crate::rng::Rng::seeded)
            .find(|rng| rng.clone().next_f32() >= 0.5)
            .unwrap();
        wait.on_world(&r.game.world);
        r.game.finish_map_trades();
        if !r.game.trade_draws.is_empty() {
            r.tick();
        }
    }
    assert!(r.game.players[0].open_container.is_some());
    r.game.shutdown();
}
