//! Edits checked without a recording to hand.

use glowberry_features::Worldgen;
use glowberry_protocol::packets::block::BlockPos;

use super::super::{replay::Replay, *};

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

/// Any other feature that goes missing would leave `/place` half finished.
#[test]
fn all_but_three_features_can_be_placed() {
    let worldgen = Worldgen::load();
    let missing: Vec<_> = Worldgen::feature_ids()
        .filter(|id| !worldgen.configured_feature(id).is_built())
        .collect();
    let known = ["bonus_chest", "desert_well", "void_start_platform"];
    assert_eq!(missing, known.map(|name| format!("minecraft:{name}")));
}
