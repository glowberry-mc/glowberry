//! Light against the vanilla reference dumps.
//!
//! Each scenario rebuilds a world the reference harness builds, lights it
//! the same way and checks every dumped value: block and sky light in each
//! box, which sections store light, which sections are reported as changed
//! after an edit, and the exact `light_update` bytes vanilla would send.
//! The dumps are never committed; point `GLOWBERRY_LIGHT_REF` at a directory
//! of them to run these. Without it they pass without checking anything.

mod common;

use std::{collections::HashMap, fs, path::PathBuf};

use common::{World, state};
use glowberry_light::{Channel, ChunkLight, SectionLight};
use glowberry_protocol::{Clientbound, packets::play::LightUpdate};

/// Checks a dump file step by step. `steps` builds the world, then for each
/// step makes the edits that lead to it.
struct Check {
    name: &'static str,
    lines: Vec<String>,
    at: usize,
    step: usize,
    /// Dumps from before the harness recorded light updates have none.
    has_updates: bool,
    failures: Vec<String>,
}

impl Check {
    fn open(name: &'static str) -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("GLOWBERRY_LIGHT_REF")?);
        let path = dir.join(format!("{name}.txt"));
        let Ok(text) = fs::read_to_string(&path) else {
            eprintln!("skipping {name}: no {}", path.display());
            return None;
        };
        Some(Self {
            name,
            has_updates: text.contains("\nLIGHT "),
            lines: text.lines().map(str::to_owned).collect(),
            at: 0,
            step: 0,
            failures: Vec::new(),
        })
    }

    fn fail(&mut self, message: String) {
        if self.failures.len() < 20 {
            self.failures.push(format!("{}: {message}", self.name));
        }
    }

    /// The next `STEP` box: every value, then the light updates it reports.
    fn step(&mut self, world: &mut World) {
        let header: Vec<String> = self.lines[self.at].split(' ').map(str::to_owned).collect();
        assert_eq!(header[0], "STEP", "{} line {}", self.name, self.at);
        let label = header[1].clone();
        let n: Vec<i32> = header[3..9].iter().map(|v| v.parse().unwrap()).collect();
        self.at += 1;
        let mut wrong = 0;
        for y in n[1]..=n[4] {
            for z in n[2]..=n[5] {
                let row = self.lines[self.at].clone();
                self.at += 1;
                for (i, x) in (n[0]..=n[3]).enumerate() {
                    let expected = (
                        u8::from_str_radix(&row[i * 2..i * 2 + 1], 16).unwrap(),
                        u8::from_str_radix(&row[i * 2 + 1..i * 2 + 2], 16).unwrap(),
                    );
                    let actual = world.level(x, y, z);
                    if actual != expected {
                        if wrong < 5 {
                            self.fail(format!(
                                "{label} at {x} {y} {z}: (block, sky) {actual:?}, vanilla {expected:?}"
                            ));
                        }
                        wrong += 1;
                    }
                }
            }
        }
        if wrong > 0 {
            self.fail(format!("{label}: {wrong} values differ"));
        }

        // Light updates: vanilla's first step also holds what lighting new
        // chunks reported, which no player would be sent.
        let mut vanilla = HashMap::new();
        while self.at < self.lines.len() && self.lines[self.at].starts_with("LIGHT ") {
            let parts: Vec<&str> = self.lines[self.at].split(' ').collect();
            let pos = (
                parts[1].parse::<i32>().unwrap(),
                parts[2].parse::<i32>().unwrap(),
            );
            let masks = [mask(parts[5]), mask(parts[6])];
            vanilla.insert(pos, (masks, parts[7].to_owned()));
            self.at += 1;
        }
        let first = self.step == 0;
        self.step += 1;
        let mut ours = HashMap::new();
        for (&pos, chunk) in &mut world.chunks.0 {
            let changed = chunk.light.take_changed();
            if changed != [0, 0] {
                ours.insert(pos, changed);
            }
        }
        if first || !self.has_updates {
            return;
        }
        for &pos in &world.order {
            let theirs = vanilla.get(&pos);
            let mine = ours.get(&pos);
            match (theirs, mine) {
                (None, None) => {}
                (Some((masks, bytes)), Some(changed)) if masks == changed => {
                    let chunk = &world.chunks.0[&pos];
                    let data = chunk.light.packet_data(*changed);
                    let packet = LightUpdate {
                        x: pos.0,
                        z: pos.1,
                        light: &data,
                    };
                    let mut out = bytes::BytesMut::new();
                    packet.write(&mut out);
                    let hex: String = out.iter().map(|b| format!("{b:02x}")).collect();
                    if &hex != bytes {
                        self.fail(format!("{label}: light_update bytes for {pos:?} differ"));
                    }
                }
                _ => self.fail(format!(
                    "{label}: changed sections for {pos:?}: ours {mine:?}, vanilla {:?}",
                    theirs.map(|t| t.0)
                )),
            }
        }
    }

    /// A `SECTIONS` block: which sections store light.
    fn sections(&mut self, world: &World) {
        let header: Vec<i32> = self.lines[self.at]
            .split(' ')
            .skip(1)
            .map(|v| v.parse().unwrap())
            .collect();
        self.at += 1;
        let (x, z) = (header[0], header[1]);
        let light = &world.chunks.0[&(x, z)].light;
        let min_section = world.height.min_light_y() >> 4;
        for index in 0..world.height.light_sections() {
            let parts: Vec<i32> = self.lines[self.at]
                .split(' ')
                .map(|v| v.parse().unwrap())
                .collect();
            self.at += 1;
            assert_eq!(parts[0], min_section + index as i32);
            let stored = light.is_stored(index);
            if (parts[2] == 1, parts[4] == 1) != (stored, stored) {
                self.fail(format!(
                    "sections of ({x}, {z}) at section {}: ours stored {stored}, vanilla {parts:?}",
                    parts[0]
                ));
            }
        }
    }

    fn done(self) {
        assert!(self.at == self.lines.len(), "{}: unread lines", self.name);
        assert!(self.failures.is_empty(), "{}", self.failures.join("\n"));
    }
}

/// A `[1,2,3]` list as a mask.
fn mask(list: &str) -> u64 {
    list.trim_matches(['[', ']'])
        .split(',')
        .filter(|s| !s.is_empty())
        .fold(0, |m, i| m | 1 << i.parse::<u32>().unwrap())
}

const STONE: &str = "stone";
const AIR: &str = "air";
const TORCH: &str = "torch";

fn open_air() -> World {
    let mut world = World::new(0, 64);
    world.chunks(-1..=1, -1..=1);
    world.fill([-16, 0, -16], [31, 0, 31], state(STONE));
    world.light_all();
    world
}

#[test]
fn torch_open() {
    let Some(mut check) = Check::open("torch_open") else {
        return;
    };
    let mut world = open_air();
    check.step(&mut world);
    world.edit(8, 1, 8, state(TORCH));
    world.run();
    check.step(&mut world);
    world.edit(8, 1, 8, state(AIR));
    world.run();
    check.step(&mut world);
    check.done();
}

#[test]
fn open_air_sources() {
    let Some(mut check) = Check::open("open_air_sources") else {
        return;
    };
    let mut world = open_air();
    check.step(&mut world);
    for source in [
        "campfire[lit=true]",
        "soul_campfire[lit=true]",
        "redstone_ore[lit=true]",
        "deepslate_redstone_ore[lit=true]",
        "candle[lit=true]",
        "candle_cake[lit=true]",
        TORCH,
        "soul_torch",
        "redstone_torch",
        "lantern",
        "glowstone",
        "lantern[hanging=true]",
        "redstone_torch[lit=false]",
    ] {
        let source = state(source);
        world.edit(8, 8, 8, source);
        world.run();
        check.step(&mut world);

        world.edit(8, 8, 8, state(AIR));
        world.edit(16, 8, 8, source);
        world.run();
        check.step(&mut world);

        world.edit(16, 8, 8, state(AIR));
        world.run();
        check.step(&mut world);
    }
    for finish in 0..8 {
        for lit in [true, false] {
            let bulb = state(&format!("copper_bulb[lit={lit}]"))
                .with_copper_finish(finish)
                .unwrap();
            world.edit(16, 8, 8, bulb);
            world.run();
            check.step(&mut world);
        }
    }
    for charge in [0, 1, 2, 3, 4, 3, 2, 1, 0] {
        let anchor = state(&format!("respawn_anchor[charges={charge}]"));
        world.edit(16, 8, 8, anchor);
        world.run();
        check.step(&mut world);
    }
    world.edit(16, 8, 8, state(AIR));
    for block in ["brown_mushroom", AIR] {
        world.edit(8, 8, 8, state(block));
        world.run();
        check.step(&mut world);
    }
    check.done();
}

#[test]
fn torch_sealed_box() {
    let Some(mut check) = Check::open("torch_sealed_box") else {
        return;
    };
    let mut world = World::new(0, 64);
    world.chunk(0, 0);
    world.fill([0, 0, 0], [15, 0, 15], state(STONE));
    world.fill([4, 1, 4], [10, 7, 10], state(STONE));
    world.fill([5, 2, 5], [9, 6, 9], state(AIR));
    world.light_all();
    check.step(&mut world);
    for (x, block) in [(7, TORCH), (9, TORCH), (7, AIR), (9, AIR)] {
        world.edit(x, 2, 7, state(block));
        world.run();
        check.step(&mut world);
    }
    check.done();
}

#[test]
fn glowstone_under_water() {
    let Some(mut check) = Check::open("glowstone_under_water") else {
        return;
    };
    let mut world = World::new(0, 64);
    world.chunk(0, 0);
    world.fill([0, 0, 0], [15, 0, 15], state(STONE));
    world.fill([0, 1, 0], [15, 10, 15], state("water"));
    world.light_all();
    check.step(&mut world);
    for block in ["glowstone", "water"] {
        world.edit(8, 3, 8, state(block));
        world.run();
        check.step(&mut world);
    }
    check.done();
}

const BOTTOM_SLAB: &str = "oak_slab[type=bottom]";
const TOP_SLAB: &str = "oak_slab[type=top]";
const STAIR_EAST_BOTTOM: &str = "oak_stairs[facing=east,half=bottom,shape=straight]";
const STAIR_WEST_TOP: &str = "oak_stairs[facing=west,half=top,shape=straight]";

#[test]
fn slabs_and_stairs() {
    let Some(mut check) = Check::open("slabs_and_stairs") else {
        return;
    };
    let mut world = World::new(0, 64);
    world.chunk(0, 0);
    world.fill([0, 0, 0], [15, 0, 15], state(STONE));
    world.fill([0, 1, 0], [15, 10, 15], state(STONE));
    world.fill([1, 2, 1], [14, 9, 14], state(AIR));
    world.fill([1, 5, 1], [6, 5, 6], state(BOTTOM_SLAB));
    world.fill([8, 5, 1], [14, 5, 6], state(TOP_SLAB));
    world.fill([4, 2, 8], [4, 8, 13], state(STONE));
    world.set_raw(4, 3, 10, state(BOTTOM_SLAB));
    world.set_raw(5, 3, 10, state(TOP_SLAB));
    world.set_raw(4, 5, 10, state(BOTTOM_SLAB));
    world.set_raw(5, 5, 10, state(BOTTOM_SLAB));
    world.set_raw(10, 3, 10, state(STAIR_EAST_BOTTOM));
    world.set_raw(11, 3, 10, state(STAIR_WEST_TOP));
    world.set_raw(
        10,
        4,
        11,
        state("oak_stairs[facing=north,half=bottom,shape=inner_left]"),
    );
    world.set_raw(
        11,
        4,
        11,
        state("oak_stairs[facing=south,half=top,shape=outer_right]"),
    );
    world.set_raw(12, 3, 10, state("piston_head[facing=north]"));
    world.set_raw(3, 14, 3, state(BOTTOM_SLAB));
    world.set_raw(6, 14, 3, state(TOP_SLAB));
    world.set_raw(9, 14, 3, state(STAIR_EAST_BOTTOM));
    world.set_raw(12, 14, 3, state(STAIR_WEST_TOP));
    world.set_raw(3, 15, 8, state(BOTTOM_SLAB));
    world.set_raw(3, 14, 8, state(TOP_SLAB));
    world.light_all();
    check.step(&mut world);
    for (x, y, z) in [(3, 6, 3), (11, 6, 3), (3, 3, 10), (3, 5, 10), (9, 3, 10)] {
        world.edit(x, y, z, state(TORCH));
    }
    world.run();
    check.step(&mut world);
    check.done();
}

#[test]
fn sky_overhang() {
    let Some(mut check) = Check::open("sky_overhang") else {
        return;
    };
    let mut world = World::new(0, 64);
    world.chunk(0, 0);
    world.chunk(0, 1);
    world.fill([0, 0, 0], [15, 0, 31], state(STONE));
    world.fill([0, 10, 0], [15, 10, 15], state(STONE));
    world.fill([0, 1, 0], [0, 9, 15], state(STONE));
    world.fill([15, 1, 0], [15, 9, 15], state(STONE));
    world.fill([0, 1, 0], [15, 9, 0], state(STONE));
    world.light_all();
    check.step(&mut world);
    world.edit_fill([0, 10, 16], [15, 10, 16], state(STONE));
    world.run();
    check.step(&mut world);
    check.done();
}

#[test]
fn separately_saved_chunks_match_vanilla_at_the_shared_face() {
    let fixture = || {
        let mut world = World::new(0, 64);
        world.chunks(0..=0, 0..=1);
        world.fill([0, 0, 0], [15, 0, 31], state(STONE));
        world.fill([0, 10, 0], [15, 10, 15], state(STONE));
        world.set_raw(0, 5, 16, state("glowstone"));
        world.set_raw(15, 5, 15, state(TORCH));
        world
    };

    let mut apart = fixture();
    let south = apart.chunks.0.remove(&(0, 1)).unwrap();
    apart.engine.chunk_loaded(0, 0);
    apart.run();

    let north = apart.chunks.0.remove(&(0, 0)).unwrap();
    apart.chunks.0.insert((0, 1), south);
    apart.engine.chunk_loaded(0, 1);
    apart.run();
    apart.chunks.0.insert((0, 0), north);

    assert_eq!(apart.level(0, 5, 15).0, 0);
    assert_eq!(apart.level(15, 5, 16).0, 0);
    assert_eq!(apart.level(8, 5, 15).1, 0);
    for chunk in apart.chunks.0.values_mut() {
        let arrays = |channel| {
            (0..apart.height.light_sections())
                .map(|i| {
                    chunk
                        .light
                        .saved_layer(channel, i)
                        .map(SectionLight::to_nibbles)
                })
                .collect()
        };
        chunk.light = ChunkLight::from_saved(
            apart.height,
            true,
            arrays(Channel::Sky),
            arrays(Channel::Block),
        );
    }

    let north = apart.chunks.0.remove(&(0, 0)).unwrap();
    apart.engine.chunk_loaded(0, 1);
    apart.run();
    apart.chunks.0.insert((0, 0), north);
    apart.engine.chunk_loaded(0, 0);
    apart.run();

    assert_eq!(apart.chunks.0[&(0, 0)].light.settled_faces(), 0b0010);
    assert_eq!(apart.chunks.0[&(0, 1)].light.settled_faces(), 0b0001);
    assert!(apart.chunks.0[&(0, 0)].light.is_unsaved());
    assert!(apart.chunks.0[&(0, 1)].light.is_unsaved());
    assert_eq!(apart.level(0, 5, 15).0, 14);
    assert_eq!(apart.level(15, 5, 16).0, 13);
    assert_eq!(apart.level(8, 5, 15).1, 14);

    // Reloading already-consistent chunks without settled_faces marks the
    // face settled in memory without flagging either chunk unsaved.
    for chunk in apart.chunks.0.values_mut() {
        let arrays = |channel| {
            (0..apart.height.light_sections())
                .map(|i| {
                    chunk
                        .light
                        .saved_layer(channel, i)
                        .map(SectionLight::to_nibbles)
                })
                .collect()
        };
        chunk.light = ChunkLight::from_saved(
            apart.height,
            true,
            arrays(Channel::Sky),
            arrays(Channel::Block),
        );
    }
    apart.engine.chunk_loaded(0, 0);
    apart.engine.chunk_loaded(0, 1);
    apart.run();
    assert_eq!(apart.chunks.0[&(0, 0)].light.settled_faces(), 0b0010);
    assert_eq!(apart.chunks.0[&(0, 1)].light.settled_faces(), 0b0001);
    assert!(!apart.chunks.0[&(0, 0)].light.is_unsaved());
    assert!(!apart.chunks.0[&(0, 1)].light.is_unsaved());

    let mut together = fixture();
    together.light_all();
    for y in -16..80 {
        for x in 0..16 {
            for z in 0..32 {
                assert_eq!(
                    apart.level(x, y, z),
                    together.level(x, y, z),
                    "(block, sky) at {x} {y} {z}"
                );
            }
        }
    }

    if let Some(mut check) = Check::open("saved_border") {
        check.step(&mut apart);
        check.done();
    }
}

#[test]
fn roof_hole() {
    let Some(mut check) = Check::open("roof_hole") else {
        return;
    };
    let mut world = World::new(0, 64);
    world.chunks(-1..=1, -1..=1);
    world.fill([-16, 0, -16], [31, 0, 31], state(STONE));
    world.fill([-16, 12, -16], [31, 12, 31], state(STONE));
    world.fill([-16, 1, -16], [-16, 11, 31], state(STONE));
    world.fill([31, 1, -16], [31, 11, 31], state(STONE));
    world.fill([-16, 1, -16], [31, 11, -16], state(STONE));
    world.fill([-16, 1, 31], [31, 11, 31], state(STONE));
    world.light_all();
    check.step(&mut world);
    for block in [AIR, "glass", "oak_leaves", BOTTOM_SLAB, STONE] {
        world.edit(8, 12, 8, state(block));
        world.run();
        check.step(&mut world);
    }
    check.done();
}

#[test]
fn leaves_and_glass() {
    let Some(mut check) = Check::open("leaves_and_glass") else {
        return;
    };
    let mut world = World::new(0, 64);
    world.chunk(0, 0);
    world.fill([0, 0, 0], [15, 0, 15], state(STONE));
    world.fill([2, 1, 2], [4, 10, 4], state(STONE));
    world.fill([3, 1, 3], [3, 10, 3], state(AIR));
    world.fill([3, 6, 3], [3, 9, 3], state("glass"));
    world.fill([6, 1, 2], [8, 10, 4], state(STONE));
    world.fill([7, 1, 3], [7, 10, 3], state(AIR));
    world.fill([7, 6, 3], [7, 9, 3], state("oak_leaves"));
    world.fill([10, 1, 2], [12, 10, 4], state(STONE));
    world.fill([11, 1, 3], [11, 10, 3], state(AIR));
    world.set_raw(11, 6, 3, state("tinted_glass"));
    world.fill([1, 1, 9], [14, 3, 11], state(STONE));
    world.fill([2, 2, 10], [13, 2, 10], state(AIR));
    world.set_raw(5, 2, 10, state("glass"));
    world.set_raw(7, 2, 10, state("oak_leaves"));
    world.set_raw(9, 2, 10, state("oak_leaves"));
    world.set_raw(11, 2, 10, state("tinted_glass"));
    world.light_all();
    check.step(&mut world);
    for (x, y, z) in [(3, 1, 3), (7, 1, 3), (11, 1, 3), (2, 2, 10)] {
        world.edit(x, y, z, state(TORCH));
    }
    world.run();
    check.step(&mut world);
    check.done();
}

#[test]
fn chunk_and_section_borders() {
    let Some(mut check) = Check::open("chunk_and_section_borders") else {
        return;
    };
    let mut world = World::new(0, 96);
    world.chunks(-1..=1, -1..=1);
    world.fill([0, 0, 0], [31, 0, 31], state(STONE));
    world.fill([0, 64, 0], [15, 64, 15], state(STONE));
    world.fill([20, 1, 0], [20, 63, 15], state(STONE));
    world.fill([12, 16, 12], [19, 16, 19], state(STONE));
    world.light_all();
    check.step(&mut world);
    check.step(&mut world);
    check.sections(&world);
    check.sections(&world);
    world.edit(15, 15, 15, state(TORCH));
    world.edit(0, 16, 0, state(TORCH));
    world.run();
    check.step(&mut world);
    check.step(&mut world);
    world.edit(15, 64, 8, state(AIR));
    world.run();
    check.step(&mut world);
    world.edit(15, 15, 15, state(AIR));
    world.edit(15, 64, 8, state(STONE));
    world.run();
    check.step(&mut world);
    check.step(&mut world);
    check.done();
}

#[test]
fn world_top_and_bottom() {
    let Some(mut check) = Check::open("world_top_and_bottom") else {
        return;
    };
    let mut world = World::new(-64, 384);
    world.chunk(0, 0);
    world.fill([0, -64, 0], [15, -64, 15], state("bedrock"));
    world.set_raw(8, -64, 8, state(AIR));
    world.fill([0, 319, 0], [7, 319, 15], state(STONE));
    world.light_all();
    check.step(&mut world);
    check.step(&mut world);
    check.sections(&world);
    world.edit(8, -64, 8, state(TORCH));
    world.edit(10, 319, 8, state(TORCH));
    world.run();
    check.step(&mut world);
    check.step(&mut world);
    world.edit(8, -64, 8, state(BOTTOM_SLAB));
    world.run();
    check.step(&mut world);
    check.done();
}

#[test]
fn fresh_flat_chunk() {
    let Some(mut check) = Check::open("fresh_flat_chunk") else {
        return;
    };
    let mut world = World::new(-64, 384);
    world.chunks(-1..=1, -1..=1);
    world.fill([-16, -64, -16], [31, -64, 31], state("bedrock"));
    world.fill([-16, -63, -16], [31, -62, 31], state("dirt"));
    world.fill([-16, -61, -16], [31, -61, 31], state("grass_block"));
    world.light_all();
    check.step(&mut world);
    check.sections(&world);
    check.done();
}

#[test]
fn incremental_order() {
    let Some(mut check) = Check::open("incremental_order") else {
        return;
    };
    let mut world = World::new(0, 64);
    world.chunk(0, 0);
    world.fill([0, 0, 0], [15, 0, 15], state(STONE));
    world.fill([0, 10, 0], [15, 10, 15], state(STONE));
    world.fill([0, 1, 0], [0, 9, 15], state(STONE));
    world.fill([15, 1, 0], [15, 9, 15], state(STONE));
    world.fill([0, 1, 0], [15, 9, 0], state(STONE));
    world.fill([0, 1, 15], [15, 9, 15], state(STONE));
    world.light_all();
    world.edit(4, 2, 8, state("glowstone"));
    world.edit(7, 2, 8, state(TORCH));
    world.edit(10, 2, 8, state("soul_torch"));
    world.edit(12, 2, 8, state("redstone_torch"));
    world.run();
    check.step(&mut world);
    world.edit(4, 2, 8, state(AIR));
    world.edit(8, 2, 8, state(STONE));
    world.edit(10, 2, 8, state(AIR));
    world.run();
    check.step(&mut world);
    world.edit(8, 2, 8, state(AIR));
    world.run();
    check.step(&mut world);
    check.done();
}

#[test]
fn section_lifecycle() {
    let Some(mut check) = Check::open("section_lifecycle") else {
        return;
    };
    let mut world = World::new(0, 128);
    world.chunk(0, 0);
    world.chunk(1, 0);
    world.fill([0, 0, 0], [31, 0, 15], state(STONE));
    world.light_all();
    let sections = |check: &mut Check, world: &mut World| {
        check.sections(world);
        check.sections(world);
    };
    check.step(&mut world);
    sections(&mut check, &mut world);
    world.edit(8, 100, 8, state(STONE));
    world.run();
    check.step(&mut world);
    sections(&mut check, &mut world);
    world.edit_fill([0, 100, 0], [7, 100, 15], state(STONE));
    world.run();
    check.step(&mut world);
    sections(&mut check, &mut world);
    world.edit_fill([8, 100, 0], [15, 100, 15], state(STONE));
    world.run();
    check.step(&mut world);
    sections(&mut check, &mut world);
    world.edit_fill([0, 100, 0], [15, 100, 15], state(AIR));
    world.run();
    check.step(&mut world);
    sections(&mut check, &mut world);
    check.done();
}
