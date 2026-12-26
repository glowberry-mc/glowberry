//! What a command cart may do to the list it takes its turn in. The turns
//! are those `tools/admin-probe/teleport.py` recorded on vanilla.
use super::*;
use crate::game::{
    Dimension, commands,
    entity_chunks::tests::{TestWorld, copy_folder, join_probe, load, open_game},
};
use glowberry_data::packets::play::clientbound as id;
use glowberry_protocol::Reader;
use std::collections::HashMap;

const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };
const AWAY: &str = "execute in the_nether run tp";

/// Two chunks to stand on, one in each dimension, and a rail with power.
fn world() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-turns-{}", Uuid::new_v4())));
    let pack = dir.0.join("datapacks/probe");
    let functions = pack.join("data/probe/function");
    std::fs::create_dir_all(&functions).unwrap();
    let meta = r#"{"pack": {"description": "", "min_format": [120, 0], "max_format": 1000}}"#;
    std::fs::write(pack.join("pack.mcmeta"), meta).unwrap();
    for name in ["early", "late", "cart"] {
        let there = format!("{AWAY} @e[tag={name}] 12.5 104 4.5");
        let back = format!("tp @e[tag={name}] 12.5 100 4.5");
        let lines = format!("{there}\n{back}\n");
        std::fs::write(functions.join(format!("{name}.mcfunction")), lines).unwrap();
    }
    // Generating the Nether would take a while.
    let mut game = open_game(&dir.0);
    game.enter(Dimension::Nether);
    for (x, z) in (-2..=2).flat_map(|x| (-2..=2).map(move |z| (x, z))) {
        game.world.add_test_chunk(ChunkPos { x, z }, 0);
        let corner = BlockPos::new(x * 16, 0, z * 16);
        game.world.set_block(corner, block::BEDROCK);
    }
    game.shutdown();
    let game = open(&dir);
    (dir, game)
}

fn open(dir: &TestWorld) -> Game {
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    game.enter(Dimension::Nether);
    load(&mut game, ORIGIN);
    game.enter(Dimension::Overworld);
    for line in [
        "forceload add 0 0",
        "execute in the_nether run forceload add 0 0",
        "gamerule spawn_mobs false",
        "setblock 4 99 4 redstone_block",
        "setblock 4 100 4 activator_rail[powered=true]",
    ] {
        run(&mut game, line);
    }
    game
}

fn run(game: &mut Game, line: &str) {
    commands::console(game, line);
    game.enter(Dimension::Overworld);
}

fn cart(game: &mut Game, command: &str, more: &str) {
    let line = format!(
        "summon command_block_minecart 4.5 100 4.5 {{Tags:[cart],Command:\"{command}\"{more}}}"
    );
    run(game, &line);
}

fn tnt(game: &mut Game, name: &str, x: u8, dimension: Dimension) {
    let place = dimension.id();
    let nbt = format!("{{Tags:[{name}],NoGravity:1b,fuse:100}}");
    run(
        game,
        &format!("execute in {place} run summon tnt {x}.5 104 12.5 {nbt}"),
    );
}

/// Where everything is and how many turns it has had, by its tag.
fn seen(game: &mut Game) -> HashMap<String, (Dimension, i64)> {
    let mut found = HashMap::new();
    for dimension in [Dimension::Overworld, Dimension::Nether] {
        game.enter(dimension);
        for slot in game.entities.all_slots() {
            let nbt = game.entities.snapshot_data(slot).unwrap();
            let tag = nbt.list("Tags").unwrap()[0].as_str().unwrap().to_owned();
            let turns = match (nbt.get("fuse"), nbt.int("Age")) {
                (Some(fuse), _) => 100 - fuse.as_long().unwrap(),
                (None, Some(age)) => i64::from(age) + 100,
                _ => 0,
            };
            assert_eq!(found.insert(tag, (dimension, turns)), None);
        }
    }
    game.enter(Dimension::Overworld);
    found
}

#[test]
fn nobody_loses_or_gains_a_turn() {
    use Dimension::{Nether, Overworld};
    let (_dir, mut game) = world();
    let young = "NoAI:1b,Age:-100";
    let riders = format!(
        ",Passengers:[{{id:cow,Tags:[rider],{young},Passengers:[{{id:chicken,Tags:[top],{young}}}]}}]"
    );
    let there = (Nether, 4);
    let twice = (Nether, 5);
    // It only joins the list again, for the next tick.
    let back = (Overworld, 3);
    let gone = (Overworld, -1);
    for (command, changed) in [
        ("say nothing", vec![]),
        (
            &*format!("{AWAY} @e[tag=early] 12.5 104 4.5"),
            vec![("early", twice)],
        ),
        (
            &format!("{AWAY} @e[tag=late] 12.5 104 4.5"),
            vec![("late", there)],
        ),
        (
            &format!("{AWAY} @e[type=tnt] 12.5 104 4.5"),
            vec![("early", twice), ("late", there), ("later", there)],
        ),
        (
            &format!("{AWAY} @s 12.5 104 4.5"),
            vec![("cart", (Nether, 0)), ("rider", there), ("top", there)],
        ),
        (
            &format!("{AWAY} @e[tag=rider] 12.5 104 4.5"),
            vec![("rider", there), ("top", there)],
        ),
        (
            &format!("{AWAY} @e[tag=top] 12.5 104 4.5"),
            vec![("top", there)],
        ),
        (
            &format!("{AWAY} @e 12.5 104 4.5"),
            vec![
                ("early", twice),
                ("late", there),
                ("later", there),
                ("cart", (Nether, 0)),
                ("rider", there),
                ("top", there),
            ],
        ),
        ("function probe:early", vec![("early", (Overworld, 4))]),
        ("function probe:late", vec![("late", back)]),
        ("function probe:cart", vec![("rider", back), ("top", back)]),
        ("kill @s", vec![("cart", gone)]),
        (
            "kill @e[type=tnt]",
            ["early", "late", "later", "elsewhere"]
                .map(|name| (name, gone))
                .into(),
        ),
    ] {
        run(&mut game, "kill @e");
        for _ in 0..25 {
            game.tick();
        }
        assert!(seen(&mut game).is_empty());
        tnt(&mut game, "elsewhere", 4, Nether);
        tnt(&mut game, "early", 4, Overworld);
        cart(&mut game, command, &riders);
        tnt(&mut game, "late", 6, Overworld);
        tnt(&mut game, "later", 8, Overworld);
        for _ in 0..4 {
            game.tick();
        }
        let mut expected = HashMap::from(
            ["early", "late", "later", "rider", "top"].map(|name| (name, (Overworld, 4))),
        );
        expected.insert("elsewhere", there);
        expected.insert("cart", (Overworld, 0));
        expected.extend(changed);
        expected.retain(|_, at| *at != gone);
        let expected = expected.into_iter().map(|(name, at)| (name.to_owned(), at));
        assert_eq!(seen(&mut game), expected.collect(), "{command}");
    }
    game.shutdown();
}

/// A player's mounts tick on their own while the world is frozen.
#[test]
fn a_frozen_mount_may_send_the_next_one_away() {
    let (_dir, mut game) = world();
    let _alice = join_probe(&mut game, [2.5, 101., 2.5]);
    let _bob = join_probe(&mut game, [2.5, 101., 2.5]);
    cart(&mut game, &format!("{AWAY} @e[tag=boat] 12.5 104 4.5"), "");
    run(&mut game, "summon oak_boat 8.5 100 8.5 {Tags:[boat]}");
    let mounts: Vec<_> = game.entities.all_slots().collect();
    for (index, slot) in mounts.into_iter().enumerate() {
        let id = game.entities.identity(slot).0;
        game.board_player(index, id);
    }
    run(&mut game, "tick freeze");
    for _ in 0..4 {
        game.tick();
    }
    let seen = seen(&mut game);
    assert_eq!(seen["boat"].0, Dimension::Nether);
    assert_eq!(seen["cart"].0, Dimension::Overworld);
    game.shutdown();
}

/// Whoever was watching sees it go once, and a save on the same tick has it
/// in one place.
#[test]
fn what_leaves_is_seen_off_once_and_saved_once() {
    let (dir, mut game) = world();
    let mut packets = join_probe(&mut game, [2.5, 101., 2.5]);
    game.players[0].game_mode = GameMode::Spectator;
    game.players[0].view.radius = 4;
    game.players[0].chunks.sent.insert(ORIGIN);
    tnt(&mut game, "early", 4, Dimension::Overworld);
    cart(
        &mut game,
        &format!("{AWAY} @e[type=!player] 12.5 104 4.5"),
        "",
    );
    tnt(&mut game, "late", 6, Dimension::Overworld);
    let slots = game.entities.all_slots();
    let mut left: Vec<_> = slots.map(|slot| game.entities.identity(slot).0).collect();
    let mut gone = Vec::new();
    // What a kill right after the save would leave.
    let killed = TestWorld(dir.0.with_extension("killed"));
    for _ in 0..6 {
        game.tick();
        if gone.is_empty() && game.entities.is_empty() {
            game.save_and_flush();
            copy_folder(&dir.0, &killed.0);
        }
        while let Ok(packet) = packets.try_recv() {
            let mut r = Reader::new(&packet);
            if r.varint().unwrap() == id::REMOVE_ENTITIES {
                gone.extend((0..r.varint().unwrap()).map(|_| r.varint().unwrap()));
            }
        }
    }
    gone.sort_unstable();
    left.sort_unstable();
    assert_eq!(gone, left);
    game.shutdown();
    let mut game = open(&killed);
    game.tick();
    let places = seen(&mut game);
    assert_eq!(places.len(), 3);
    assert!(places.values().all(|&(at, _)| at == Dimension::Nether));
    game.shutdown();
}
