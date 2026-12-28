//! Edits checked without a recording to hand.

use std::{fs, os::unix::fs::FileExt, path::Path};

use glowberry_data::{block, packets::play::clientbound as id};
use glowberry_features::Worldgen;
use glowberry_protocol::{codec::Reader, packets::block::BlockPos};

use super::super::{replay::Replay, *};
use crate::world::{chunk::ChunkPos, wait::Wait};

fn open() -> Replay {
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    replay.run("forceload add 0 0 47 47");
    super::recorded::load(&mut replay, Dimension::Overworld, [0, 0, 47, 47]);
    replay
}

/// What `command` counted.
fn count(replay: &mut Replay, command: &str) -> i32 {
    let (_, [_, result]) = replay.value(command);
    result.parse().unwrap()
}

fn is(replay: &mut Replay, test: &str) -> bool {
    count(replay, &format!("execute if {test}")) > 0
}

#[test]
fn a_mirrored_template_keeps_the_whole_turn_in_a_mobs_rotation() {
    let mut replay = open();
    replay.run("gamerule spawn_mobs false");
    // Given a tick, it now and then turns its head.
    replay.run("tick freeze");
    assert_eq!(
        count(
            &mut replay,
            "place template village/plains/villagers/unemployed 20 -60 20 counterclockwise_90 left_right"
        ),
        1
    );
    assert!(is(
        &mut replay,
        "entity @e[type=villager,nbt={Rotation:[401.17838f,0f]}]"
    ));
}

#[test]
fn setblock_sets_occupancy_on_both_halves_of_a_bed() {
    let mut replay = open();
    replay.run("setblock 4 -60 4 red_bed[part=foot,facing=south]");
    replay.run("setblock 4 -60 5 red_bed[part=head,facing=south,occupied=true]");
    for z in [4, 5] {
        assert!(is(
            &mut replay,
            &format!("block 4 -60 {z} red_bed[occupied=true]")
        ));
    }
    replay.run("setblock 4 -60 4 red_bed[part=foot,facing=south]");
    assert!(is(&mut replay, "block 4 -60 5 red_bed[occupied=true]"));
    replay.run("setblock 4 -60 4 red_bed[part=foot,facing=south,occupied=false]");
    assert!(is(&mut replay, "block 4 -60 5 red_bed[occupied=false]"));
}

#[test]
fn a_command_block_sends_snbt_text_to_its_viewer() {
    let mut replay = open();
    replay.run(
        r#"setblock 4 -60 4 command_block{Command:"tellraw @a [hi,{text:' there',bold:1b}]"}"#,
    );
    replay.run("setblock 4 -60 5 redstone_block");
    replay.tick();
    assert!(
        replay
            .chat()
            .iter()
            .any(|tag| replay::plain(tag) == "hi there")
    );
}

#[test]
fn a_fossil_replaces_the_flat_world_floor() {
    let mut replay = open();
    assert_eq!(
        count(&mut replay, "place structure nether_fossil 24 -60 24"),
        1
    );
    assert!(is(&mut replay, "block 24 -61 16 bone_block"));
}

#[test]
fn only_a_strict_fill_leaves_sand_hanging() {
    let mut replay = open();
    assert_eq!(count(&mut replay, "fill 4 -50 4 6 -50 6 sand strict"), 9);
    assert_eq!(count(&mut replay, "fill 14 -50 4 16 -50 6 sand"), 9);
    for _ in 0..5 {
        replay.tick();
    }
    assert!(is(&mut replay, "block 5 -50 5 sand"));
    assert!(is(&mut replay, "block 15 -50 5 air"));
}

#[test]
fn a_cloned_pot_keeps_its_sherds_and_item() {
    let mut replay = open();
    let pot = "decorated_pot{sherds:{front:{id:'minecraft:archer_pottery_sherd'}},item:{id:'minecraft:diamond',count:3}}";
    replay.run(&format!("setblock 4 -60 4 {pot}"));
    assert_eq!(count(&mut replay, "clone 4 -60 4 4 -60 4 5 -60 4"), 1);
    assert!(is(&mut replay, &format!("block 5 -60 4 {pot}")));
}

#[test]
fn a_clone_that_moves_onto_itself_keeps_what_chests_hold() {
    let mut replay = open();
    replay.run("setblock 4 -60 4 chest{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3}]}");
    replay.run("setblock 5 -60 4 gold_block");
    let moved = count(&mut replay, "clone 4 -60 4 5 -60 4 5 -60 4 replace move");
    assert_eq!(moved, 2);
    for test in [
        "block 4 -60 4 air",
        "block 6 -60 4 gold_block",
        "items block 5 -60 4 container.0 diamond[count=3]",
    ] {
        assert!(is(&mut replay, test), "{test}");
    }
    let drops = "entity @e[type=item]";
    assert!(!is(&mut replay, drops), "the chest spilt");
}

#[test]
fn edits_past_the_limit_change_nothing() {
    let mut replay = open();
    replay.run("gamerule max_block_modifications 8");
    assert_eq!(count(&mut replay, "fill 4 -60 4 5 -59 5 stone"), 8);
    for command in [
        "fill 4 -60 4 5 -59 6 dirt",
        "clone 4 -60 4 5 -59 6 14 -60 4",
        "fillbiome 4 -60 4 5 -59 6 desert",
    ] {
        assert_eq!(count(&mut replay, command), 0, "{command}");
    }
    assert!(is(&mut replay, "block 4 -60 4 stone"));
    assert!(!is(&mut replay, "biome 4 -60 4 desert"));
}

#[test]
fn biomes_are_painted_block_by_block() {
    let mut replay = open();
    assert_eq!(count(&mut replay, "fillbiome 3 -60 3 3 -60 3 desert"), 1);
    assert!(is(&mut replay, "biome 3 -60 3 desert"));
    assert!(!is(&mut replay, "biome 2 -60 3 desert"));
    let mut fill = |filter| {
        count(
            &mut replay,
            &format!("fillbiome 2 -60 3 4 -60 3 taiga{filter}"),
        )
    };
    assert_eq!(fill(" replace desert"), 1);
    assert_eq!(fill(""), 2);
}

#[test]
fn a_seeded_template_wears_the_same_way_each_time() {
    let mut replay = open();
    let mut place = |x: i32, rest: &str| {
        let command = format!("place template igloo/top {x} -60 4 none none {rest}");
        assert_eq!(count(&mut replay, &command), 1);
        let cells = (0..7 * 5 * 8).map(|n| [n % 7, n / 7 % 5, n / 35]);
        cells
            .map(|[dx, dy, dz]| {
                replay
                    .game
                    .world
                    .block(BlockPos::new(x + dx, dy - 60, 4 + dz))
            })
            .collect::<Vec<_>>()
    };
    let worn = place(4, "0.5 7");
    assert_eq!(worn, place(14, "0.5 7"));
    assert_ne!(worn, place(24, "1.0 7"));
}

#[test]
fn block_names_complete_a_part_at_a_time() {
    let offers = |text: &str, tags| {
        let mut out = Vec::new();
        let start = arguments::suggest_block(text, tags, &mut out);
        let words: Vec<_> = out.into_iter().map(|entry| entry.text).collect();
        (start, words.join(" "))
    };
    assert_eq!(offers("chest", false), (5, "[ {".into()));
    assert_eq!(offers("oak_slab[ty", false), (9, "type=".into()));
    let (start, values) = offers("oak_slab[type=bo", false);
    assert_eq!((start, values.as_str()), (14, "bottom double top"));
    assert_eq!(offers("oak_slab[type=top,", false).1, "waterlogged=");
    assert_eq!(offers("#slabs", true), (6, "[".into()));
    assert_eq!(offers("#slabs", false).1, "");
}

/// The client puts the word where the answer says, over as much as it says.
#[test]
fn a_completion_replaces_only_the_part_being_typed() {
    let mut replay = open();
    let typed = "/setblock 1 1 1 oak_slab[type=bo";
    while replay.players[0].1.try_recv().is_ok() {}
    complete(&mut replay.game, 0, 7, typed);
    let packet = replay.players[0].1.try_recv().unwrap();
    let mut r = Reader::new(&packet);
    assert_eq!(r.varint().unwrap(), id::COMMAND_SUGGESTIONS);
    let [answers, start, length] = [(); 3].map(|()| r.varint().unwrap());
    assert_eq!((answers, start, length), (7, typed.len() as i32 - 2, 2));
}

/// Any other feature that goes missing would leave `/place` half finished.
#[test]
fn all_named_features_can_be_placed() {
    let worldgen = Worldgen::load();
    let missing: Vec<_> = Worldgen::feature_ids()
        .filter(|id| !worldgen.configured_feature(id).is_built())
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
    let mut replay = open();
    assert_eq!(count(&mut replay, "place feature desert_well 8 -60 8"), 1);
    assert!(is(&mut replay, "block 8 -60 8 water"));
    assert_eq!(count(&mut replay, "place feature bonus_chest 24 0 24"), 1);
    let chests = (16..32)
        .flat_map(|x| (16..32).map(move |z| BlockPos::new(x, -60, z)))
        .filter(|&pos| replay.game.world.block(pos).block() == block::CHEST.block())
        .count();
    assert_eq!(chests, 1);
}

/// Vanilla reports success at the ceiling even when the chest would
/// be outside the dimension. One lower, all four torches fit too.
#[test]
fn bonus_chest_at_the_build_limit() {
    let mut replay = flat();
    let game = &mut replay.game;
    let features = Worldgen::load();
    let chest = features.configured_feature("minecraft:bonus_chest");
    for dimension in Dimension::ALL {
        game.enter(dimension);
        for x in 0..3 {
            for z in 0..3 {
                game.world.add_test_chunk(ChunkPos { x, z }, 0);
            }
        }
        let top = game.world.max_y();
        let layer = |y| (15..=32).flat_map(move |x| (15..=32).map(move |z| BlockPos::new(x, y, z)));
        for (floor, expected) in [(top, [0, 0, 0]), (top - 1, [1, 4, 1])] {
            for pos in layer(top) {
                game.world.set_block(pos, block::AIR);
            }
            for pos in layer(floor) {
                game.world.set_block(pos, block::STONE);
            }
            assert!(place::draw(game, false, |canvas, random| {
                chest.place(canvas, random, [24, 100, 24], &|_, _| true)
            }));
            let mut found = [0; 3];
            for pos in layer(floor + 1) {
                let state = game.world.block(pos).block();
                found[0] += i32::from(state == block::CHEST.block());
                found[1] += i32::from(state == block::TORCH.block());
                found[2] += i32::from(game.world.block_entity(pos).is_some());
            }
            assert_eq!(found, expected, "{dimension:?} floor {floor}");
        }
    }
}

const FLAT: &str = "minecraft:flat";
const CHEST: &str = "chest{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3}]}";

fn flat() -> Replay {
    Replay::open(tempfile::tempdir().unwrap(), FLAT)
}

/// The same with real threads, for a test that holds the IO thread up.
fn flat_on_threads() -> Replay {
    Replay::open_on_threads(tempfile::tempdir().unwrap(), FLAT)
}

fn until(replay: &mut Replay, what: &str, mut done: impl FnMut(&mut Replay) -> bool) {
    let mut wait = Wait::new(what);
    while !done(replay) {
        wait.on_world(&replay.game.world);
        replay.tick();
    }
}

fn is_loaded(replay: &Replay, x: i32) -> bool {
    replay.game.world.loaded(ChunkPos { x, z: 0 }).is_some()
}

/// Runs `/forceload` and waits for what it loads.
fn force(replay: &mut Replay, areas: &[&str]) {
    for area in areas {
        replay.run(&format!("forceload add {area}"));
    }
    replay.wait(0.);
}

/// Gives a clone that finds a gap, then takes away what kept `ticket`
/// loaded, up to chunk `x`, before the gap has been read.
fn clone_while_leaving(replay: &mut Replay, clone: &str, ticket: &str, x: i32) {
    let paused = replay.game.world.pause_io();
    dispatch(&mut replay.game, Sender::Console, clone, 4);
    assert_eq!(
        replay.game.later.len(),
        1,
        "{clone} had nothing to wait for"
    );
    dispatch(
        &mut replay.game,
        Sender::Console,
        &format!("forceload remove {ticket}"),
        4,
    );
    for _ in 0..5 {
        replay.tick();
    }
    assert!(is_loaded(replay, x), "chunk {x} left a waiting edit");
    drop(paused);
    until(replay, "an end to the clone", |r| r.game.later.is_empty());
}

#[test]
fn a_waiting_clone_keeps_its_source() {
    let mut replay = flat_on_threads();
    force(&mut replay, &["0 0 63 0", "320 0"]);
    replay.run("fill 0 -60 0 63 -60 0 gold_block");
    let clone = "clone 0 -60 0 63 -60 0 320 -60 0";
    clone_while_leaving(&mut replay, clone, "0 0 63 0", 0);
    force(&mut replay, &["320 0 383 0"]);
    for x in [320, 350, 383] {
        assert!(is(&mut replay, &format!("block {x} -60 0 gold_block")));
    }
    until(&mut replay, "the source to be let go", |r| !is_loaded(r, 0));
}

#[test]
fn a_waiting_move_keeps_its_destination() {
    let mut replay = flat_on_threads();
    force(&mut replay, &["0 0", "160 0", "640 0 800 0"]);
    replay.run(&format!("setblock 0 -60 0 {CHEST}"));
    let clone = "clone 0 -60 0 160 -60 0 640 -60 0 replace move";
    clone_while_leaving(&mut replay, clone, "640 0 800 0", 40);
    force(&mut replay, &["640 0"]);
    assert!(is(
        &mut replay,
        "items block 640 -60 0 container.0 diamond[count=3]"
    ));
    assert!(is(&mut replay, "block 0 -60 0 air"));
}

/// Swaps the byte that names how a stored chunk is compressed, and returns
/// the one that was there.
fn swap_compression(world: &Path, [x, z]: [i32; 2], new: u8) -> u8 {
    let region = Dimension::Overworld.folder(world);
    let region = region.join(format!("region/r.{}.{}.mca", x >> 5, z >> 5));
    let file = fs::File::options().read(true).write(true).open(region);
    let file = file.unwrap();
    let mut location = [0; 4];
    let index = (x & 31) + (z & 31) * 32;
    file.read_exact_at(&mut location, index as u64 * 4).unwrap();
    let at = u64::from(u32::from_be_bytes(location) >> 8) * 4096 + 4;
    let mut old = [0];
    assert_ne!(at, 4, "chunk {x} {z} was never saved");
    file.read_exact_at(&mut old, at).unwrap();
    file.write_all_at(&[new], at).unwrap();
    old[0]
}

fn reopen(replay: Replay, between: impl FnOnce(&Path)) -> Replay {
    let Replay { game, dir, .. } = replay;
    game.shutdown();
    between(dir.path());
    Replay::open(dir, FLAT)
}

/// A world with chests in chunks 0 and 3 where the stored copy of chunk 1
/// can't be read, and the byte that repairs it.
fn damaged() -> (Replay, u8) {
    let mut replay = flat();
    force(&mut replay, &["0 0 63 0"]);
    for at in ["0 -60 0", "20 -60 0", "48 -60 0"] {
        assert_eq!(count(&mut replay, &format!("setblock {at} {CHEST}")), 1);
    }
    let mut good = 0;
    let replay = reopen(replay, |dir| good = swap_compression(dir, [1, 0], 0x7f));
    (replay, good)
}

/// Every chest [`damaged`] put down has its diamonds after a restart.
fn chests_survive(replay: Replay, good: u8) {
    let mut replay = reopen(replay, |dir| {
        assert_eq!(swap_compression(dir, [1, 0], good), 0x7f);
    });
    replay.wait(0.);
    for at in ["0 -60 0", "20 -60 0", "48 -60 0"] {
        let test = format!("items block {at} container.0 diamond[count=3]");
        assert!(is(&mut replay, &test), "the chest at {at}");
    }
}

#[test]
fn edits_refuse_a_chunk_that_cannot_be_read() {
    let (mut replay, good) = damaged();
    replay.join("Alice");
    replay.wait(0.);
    for command in [
        "clone 0 -60 0 5 -60 0 15 -60 0 replace move",
        "clone 15 -60 0 20 -60 0 48 -60 0",
        "setblock 20 -60 0 stone",
        "fill 0 -60 0 48 -60 0 stone",
        "fillbiome 0 -60 0 48 -60 0 desert",
        "place feature oak 0 -60 0",
        "place template igloo/top 12 -60 0",
        "place structure igloo 20 -60 8",
    ] {
        let (replies, [ok, _]) = replay.value(command);
        assert_eq!(ok, "0", "{command}");
        let said: String = replies.iter().map(super::super::replay::plain).collect();
        assert!(said.contains("can't be read"), "{command}: {said}");
    }
    assert!(!is(&mut replay, "biome 0 -60 0 desert"));
    chests_survive(replay, good);
}

/// The unreadable chunk only turns up once the command is waiting for it.
#[test]
fn edits_let_go_when_a_chunk_turns_out_unreadable() {
    let (mut replay, good) = damaged();
    replay.run("forceload remove all");
    // Two rings come with each, so chunk 1 is a gap between them.
    force(&mut replay, &["-48 0", "80 0", "480 0 640 0"]);
    assert!(!is_loaded(&replay, 1));
    for command in [
        "clone -48 -60 0 80 -60 0 480 -60 0 replace move",
        "fill -48 -60 0 80 -60 0 stone",
    ] {
        assert_eq!(count(&mut replay, command), 0, "{command}");
        until(&mut replay, "a refused edit to let go", |r| {
            !is_loaded(r, 1)
        });
    }
    replay.run("forceload add 0 0 63 0");
    chests_survive(replay, good);
}

#[test]
fn a_chunk_two_areas_share_is_read_once() {
    let mut replay = flat();
    replay.join("Alice");
    force(&mut replay, &["0 0", "4399 0"]);
    // 269 chunks are missing under each box, so two apart are too many.
    let moved = count(&mut replay, "clone 0 -61 0 4399 -61 0 0 -61 1 replace move");
    assert_eq!(moved, 4400);
    let gone = |r: &mut Replay| !is_loaded(r, 100);
    until(&mut replay, "the row to be let go", gone);
    let apart = "clone 0 -60 0 4399 -60 0 0 -60 32";
    let (replies, _) = replay.value(apart);
    assert_eq!(super::super::replay::plain(&replies[0]), super::TOO_FAR);
}

/// A layout with a spruce that writes past every piece's box.
struct Overhang {
    command: &'static str,
    /// Loads every chunk the boxes are in and not [`Self::chunk`].
    forced: &'static str,
    /// A chunk that only its leaves get to.
    chunk: [i32; 2],
}

/// A spruce at 10516 -60 -47.
const VILLAGE: Overhang = Overhang {
    command: "place structure village_taiga 10512 -60 0",
    forced: "10496 -16 10543 31",
    chunk: [657, -4],
};
/// A spruce at 4768 -60 -1.
const STREET: Overhang = Overhang {
    command: "place jigsaw village/taiga/streets street 3 4800 -60 0",
    forced: "4800 -16 4815 15",
    chunk: [297, -1],
};
impl Overhang {
    fn force_chunk(&self, replay: &mut Replay) {
        let [x, z] = self.chunk.map(|n| n * 16);
        force(replay, &[&format!("{x} {z}")]);
    }

    fn is_whole_with_a_missing_neighbour(&self) {
        let mut replay = flat();
        force(&mut replay, &[self.forced]);
        let [x, z] = self.chunk;
        assert!(replay.game.world.loaded(ChunkPos { x, z }).is_none());
        assert_eq!(count(&mut replay, self.command), 1);
        self.force_chunk(&mut replay);
        let mut blocks = ground(&replay, self.chunk);
        let leaves = |state: BlockState| state.block() == block::SPRUCE_LEAVES.block();
        assert!(blocks.any(leaves), "the leaves past the edge were lost");
    }

    fn is_refused_with_an_unreadable_neighbour(&self) {
        let mut replay = flat();
        self.force_chunk(&mut replay);
        replay.run("forceload remove all");
        let mut replay = reopen(replay, |dir| {
            swap_compression(dir, self.chunk, 0x7f);
        });
        // Someone has to hear why.
        replay.join("Alice");
        force(&mut replay, &[self.forced]);
        let forced: Vec<_> = replay.game.world.forced.chunks().to_vec();
        let blocks = |replay: &Replay| -> Vec<BlockState> {
            let chunks = forced.iter();
            chunks.flat_map(|at| ground(replay, [at.x, at.z])).collect()
        };
        let before = blocks(&replay);
        let (replies, [ok, _]) = replay.value(self.command);
        let said: String = replies.iter().map(super::super::replay::plain).collect();
        assert_eq!(ok, "0");
        assert!(said.contains("can't be read"), "{said}");
        assert!(before == blocks(&replay), "it was half placed");
    }
}

/// The lowest blocks of a loaded chunk.
fn ground(replay: &Replay, [x, z]: [i32; 2]) -> impl Iterator<Item = BlockState> {
    let world = &replay.game.world;
    assert!(world.loaded(ChunkPos { x, z }).is_some());
    let cells = (-64..-40).flat_map(|y| (0..256).map(move |n| [n & 15, y, n >> 4]));
    cells.map(move |[dx, y, dz]| world.block(BlockPos::new(x * 16 + dx, y, z * 16 + dz)))
}

#[test]
fn a_structures_tree_keeps_the_leaves_past_its_edge() {
    VILLAGE.is_whole_with_a_missing_neighbour();
}

#[test]
fn a_jigsaws_tree_keeps_the_leaves_past_its_edge() {
    STREET.is_whole_with_a_missing_neighbour();
}

#[test]
fn a_structure_is_refused_if_a_tree_reaches_an_unreadable_chunk() {
    VILLAGE.is_refused_with_an_unreadable_neighbour();
}

#[test]
fn a_jigsaw_is_refused_if_a_tree_reaches_an_unreadable_chunk() {
    STREET.is_refused_with_an_unreadable_neighbour();
}

/// The forest camp at chunk (1, 1) in the seed 42 flat structure probe.
#[test]
fn placing_a_camp_keeps_its_cushion() {
    let mut replay = open();
    assert_eq!(
        count(
            &mut replay,
            "place structure abandoned_camp_forest 16 -60 16"
        ),
        1
    );
    assert!(is(
        &mut replay,
        r#"entity @e[type=cushion,nbt={color:"blue",block_pos:[I;14,-61,11],Pos:[14.5d,-60.0625d,11.5d],Rotation:[90f,0f]}]"#
    ));
}
