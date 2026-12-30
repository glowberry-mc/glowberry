//! Placement against vanilla: each `tools/structure-probe place` dump under
//! `$GLOWBERRY_STRUCTURE_PROBE/place/` is replayed on the same layered
//! terrain with the same seeds, and must leave the blocks vanilla left.
//!
//! Chests must match in loot table and seed. Other block entities are
//! checked for where they are and what they are: vanilla rewrites their
//! data as it loads it, Glowberry keeps the template's. Entities are checked
//! for kind, place, block and rotation. Identities and shulker yaw are random.
//! Cities also check the banners, potions, elytra and sentry data. A ruin's
//! drowned is also checked for what the level's random gave it: its hand,
//! its age, follow range, what it holds and what it rides. Ticks are checked for where
//! they are and what they are for. A swamp hut's
//! fences are checked for where they are: vanilla joins them to their
//! neighbours once the chunk is finished, after the probe has stopped, so
//! only a real world (`cargo xtask worlddiff --structures`) shows their
//! sides.
//!
//! `$GLOWBERRY_STRUCTURE_PROBE/spawn/` holds `spawn` dumps: thousands of
//! drowned, each from a level random seeded with its number, which must
//! come out as vanilla's did.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glowberry_data::{BlockId, BlockState, FluidId, SyncedRegistry, block};
use glowberry_features::{
    block_entity::{default_data, with_metadata},
    decoration::{FeatureWorld, Heightmap},
    random::{CarverRandom, FeatureRandom},
};
use glowberry_nbt::{Compound, Limits, Tag, read_disk_compound_slice};
use glowberry_structures::{
    Bounds, LevelRandoms, Start, Terrain, World,
    definition::{Kind, structures},
    pieces, spawn,
};
use glowberry_terrain::{Estimate, random::Xoroshiro};

/// The heights of the probe's fake level and of the generator behind it.
#[derive(Clone, Copy)]
struct Heights {
    bottom: i32,
    /// One above the highest block.
    top: i32,
    sea_level: i32,
    /// The highest block the generator fills.
    generated: i32,
}

const OVERWORLD: Heights = Heights {
    bottom: -64,
    top: 320,
    sea_level: 63,
    generated: 319,
};

/// What the probe has under `PROBE_DIMENSION=the_nether`.
const NETHER: Heights = Heights {
    bottom: 0,
    top: 256,
    sea_level: 32,
    generated: 127,
};

/// The probe's fake level: layers of blocks from the bottom of the world,
/// the same in every column but for boxes of columns with layers of their
/// own, `layers / x1..x2 z1..z2 : layers`.
struct Layered {
    heights: Heights,
    layers: Vec<BlockState>,
    boxes: Vec<([i32; 4], Vec<BlockState>)>,
    changed: HashMap<[i32; 3], BlockState>,
    non_air: HashMap<[i32; 3], usize>,
    block_entities: BTreeMap<[i32; 3], Compound>,
    entities: Vec<Compound>,
    /// Every tick asked for, as the probe prints them.
    ticks: BTreeSet<String>,
    biome: u16,
    seed: i64,
    flat_depth: bool,
    peaceful: bool,
    brightness: u8,
    /// The level's own random for the chunk being placed.
    random: Xoroshiro,
}

impl Layered {
    fn new(spec: &str, biome: &str, seed: i64) -> Self {
        let layers = |spec: &str| {
            let mut layers = Vec::new();
            let mut properties = false;
            for layer in spec.trim().split(|character| match character {
                '[' => {
                    properties = true;
                    false
                }
                ']' => {
                    properties = false;
                    false
                }
                ',' => !properties,
                _ => false,
            }) {
                let (name, count) = layer.split_once('*').unwrap_or((layer, "1"));
                let state: BlockState = name
                    .trim()
                    .parse()
                    .unwrap_or_else(|_| panic!("block {name}"));
                layers.extend(std::iter::repeat_n(state, count.parse().unwrap()));
            }
            layers
        };
        let mut columns = spec.split('/');
        let base = layers(columns.next().unwrap());
        let boxes = columns
            .map(|column| {
                let (spans, spec) = column.split_once(':').expect("a box and its layers");
                let mut ends = spans
                    .split_whitespace()
                    .flat_map(|span| span.split(".."))
                    .map(|end| end.parse().unwrap());
                (std::array::from_fn(|_| ends.next().unwrap()), layers(spec))
            })
            .collect();
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        Self {
            heights: OVERWORLD,
            layers: base,
            boxes,
            changed: HashMap::new(),
            non_air: HashMap::new(),
            block_entities: BTreeMap::new(),
            entities: Vec::new(),
            ticks: BTreeSet::new(),
            biome: biomes.id_of(biome).unwrap() as u16,
            seed,
            flat_depth: false,
            peaceful: false,
            brightness: 0,
            random: Xoroshiro::from_seed(0),
        }
    }

    /// The block the terrain has at a position before anything is placed.
    fn layer(&self, [x, y, z]: [i32; 3]) -> BlockState {
        let column = self
            .boxes
            .iter()
            .rfind(|([x1, x2, z1, z2], _)| (*x1..=*x2).contains(&x) && (*z1..=*z2).contains(&z))
            .map_or(&self.layers, |(_, layers)| layers);
        usize::try_from(y - self.heights.bottom)
            .ok()
            .and_then(|i| column.get(i).copied())
            .unwrap_or(block::AIR)
    }
}

impl FeatureWorld for Layered {
    fn with_level_random<T>(
        &mut self,
        draw: impl FnOnce(&mut dyn glowberry_terrain::random::Rng) -> T,
    ) -> T {
        draw(&mut self.random)
    }

    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.changed
            .get(&[x, y, z])
            .copied()
            .unwrap_or_else(|| self.layer([x, y, z]))
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        if (self.heights.bottom..self.heights.top).contains(&y) {
            let section = [x >> 4, y >> 4, z >> 4];
            let old = self.block(x, y, z);
            let old_air = old.data().is_air();
            let new_air = state.data().is_air();
            let count = self.non_air.get(&section).copied().unwrap_or_else(|| {
                let [sx, sy, sz] = section.map(|part| part << 4);
                let count = (0..4096)
                    .filter(|index| {
                        !self
                            .layer([
                                sx + (index & 15),
                                sy + (index >> 8),
                                sz + ((index >> 4) & 15),
                            ])
                            .data()
                            .is_air()
                    })
                    .count();
                self.non_air.insert(section, count);
                count
            });
            if old_air != new_air {
                self.non_air.insert(
                    section,
                    count + usize::from(!new_air) - usize::from(!old_air),
                );
            }
            if old.block() != state.block() {
                self.block_entities.remove(&[x, y, z]);
                if let Some((id, data)) = default_data(state) {
                    self.set_block_entity([x, y, z], id, data);
                }
            }
            self.changed.insert([x, y, z], state);
        }
    }

    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound) {
        self.block_entities
            .insert(pos, with_metadata(pos, id, data));
    }

    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        self.ticks
            .insert(format!("{x} {y} {z} block {}", id.name()));
    }

    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, id: FluidId) {
        self.ticks
            .insert(format!("{x} {y} {z} fluid {}", id.name()));
    }

    fn mark_post_processing(&mut self, _: i32, _: i32, _: i32) {}

    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        let counts = |state: BlockState| {
            let data = state.data();
            match heightmap.kept() {
                Heightmap::OceanFloor => data.is_ocean_floor(),
                Heightmap::MotionBlocking => data.is_motion_blocking(),
                Heightmap::MotionBlockingNoLeaves => data.is_motion_blocking_no_leaves(),
                _ => !data.is_air(),
            }
        };
        // The worldgen heightmaps stay as terrain left them.
        let frozen = matches!(
            heightmap,
            Heightmap::WorldSurfaceWg | Heightmap::OceanFloorWg
        );
        (self.heights.bottom..self.heights.top)
            .rev()
            .find(|&y| {
                counts(if frozen {
                    self.layer([x, y, z])
                } else {
                    self.block(x, y, z)
                })
            })
            .map_or(self.heights.bottom, |y| y + 1)
    }

    fn light_level(&self, _: [i32; 3]) -> u8 {
        self.brightness
    }

    fn biome(&self, _: i32, _: i32, _: i32) -> u16 {
        self.biome
    }

    fn is_cold(&self, _: u16, _: [i32; 3]) -> bool {
        false
    }

    fn sea_level(&self) -> i32 {
        self.heights.sea_level
    }

    fn bounds(&self) -> glowberry_features::value::Bounds {
        glowberry_features::value::Bounds {
            min_y: self.heights.bottom,
            max_y: self.heights.top - 1,
        }
    }

    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        vec![self.biome]
    }

    fn seed(&self) -> i64 {
        self.seed
    }
}

impl World for Layered {
    fn add_entity(&mut self, data: Compound) {
        self.entities.push(data);
    }

    fn random(&mut self) -> &mut Xoroshiro {
        &mut self.random
    }

    fn peaceful(&self) -> bool {
        self.peaceful
    }
}

impl Terrain for Layered {
    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        FeatureWorld::height(self, heightmap, x, z)
    }

    fn biome(&self, _: [i32; 3]) -> u16 {
        self.biome
    }

    fn sea_level(&self) -> i32 {
        if self.flat_depth {
            -63
        } else {
            FeatureWorld::sea_level(self)
        }
    }

    fn min_y(&self) -> i32 {
        if self.flat_depth {
            0
        } else {
            self.heights.bottom
        }
    }

    fn top_y(&self) -> i32 {
        self.heights.generated
    }

    fn column(&self, x: i32, z: i32) -> Box<[Estimate]> {
        (self.heights.bottom..self.heights.top)
            .map(|y| {
                let state = self.layer([x, y, z]);
                if state.data().is_air() {
                    Estimate::Air
                } else if state.block() == block::LAVA.block() {
                    Estimate::Lava
                } else if state.block() == block::WATER.block() {
                    Estimate::Water
                } else {
                    Estimate::Solid
                }
            })
            .collect()
    }

    fn is_cold(&self, biome: u16, pos: [i32; 3]) -> bool {
        FeatureWorld::is_cold(self, biome, pos)
    }
}

fn unhex(text: &str) -> Compound {
    let bytes: Vec<u8> = (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    read_disk_compound_slice(&mut &bytes[..], Limits::unlimited()).unwrap()
}

fn describe(state: BlockState) -> String {
    let mut out = state.block().name().to_owned();
    let properties: Vec<String> = state
        .properties()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if !properties.is_empty() {
        out += &format!("[{}]", properties.join(","));
    }
    out
}

/// What of an entity must match: its kind, where it is, how it faces and the
/// block it belongs to if it has one. For a ruin's drowned and what it rides,
/// what [`mob_summary`] lists as well.
fn entity_summary(nbt: &Compound, kind: Kind) -> String {
    let id = nbt.str("id").unwrap_or("?");
    let mob = match id {
        "minecraft:drowned" | "minecraft:zombie_nautilus" | "minecraft:chicken" => {
            mob_summary(nbt, true)
        }
        "minecraft:shulker" => {
            // Each sentry has its own unseeded yaw.
            return format!(
                "{id} {:?} {:?} {:?} {:?} {:?} {}",
                nbt.list("Pos"),
                nbt.float("Health"),
                nbt.byte("AttachFace"),
                nbt.byte("Color"),
                nbt.byte("Peek"),
                mob_summary(nbt, true)
            );
        }
        "minecraft:item_frame" if matches!(kind, Kind::EndCity) => {
            format!(
                "{:?} {:?} {:?} {:?}",
                nbt.byte("Facing"),
                nbt.compound("Item")
                    .map(|item| (item.str("id"), item.int("count"))),
                nbt.byte("ItemRotation"),
                nbt.float("ItemDropChance")
            )
        }
        "minecraft:chest_minecart" => {
            format!("{:?} {:?}", nbt.str("LootTable"), nbt.long("LootTableSeed"))
        }
        "minecraft:elder_guardian" | "minecraft:vindicator" | "minecraft:evoker" => {
            format!("{:?} {}", nbt.float("Health"), mob_summary(nbt, true))
        }
        "minecraft:allay" if matches!(kind, Kind::Mansion) => {
            format!("{:?} {}", nbt.float("Health"), mob_summary(nbt, true))
        }
        _ => String::new(),
    };
    format!(
        "{id} {:?} {:?} {:?} {mob}",
        nbt.list("Pos"),
        nbt.list("Rotation"),
        nbt.get("block_pos")
    )
}

/// What the level's random decides about a spawned mob and its riders.
/// `persistence` leaves out whether it is kept for good, which the piece
/// that spawns it decides.
fn mob_summary(nbt: &Compound, persistence: bool) -> String {
    let flag = |key: &str| nbt.bool(key).unwrap_or(false);
    let follow = nbt
        .compound_list("attributes")
        .into_iter()
        .flatten()
        .find(|entry| entry.str("id") == Some("minecraft:follow_range"))
        .and_then(|entry| {
            let modifier = entry.compound_list("modifiers")?.next()?;
            Some((
                entry.double("base")?,
                modifier.str("id")?,
                modifier.str("operation")?,
                modifier.double("amount")?,
            ))
        });
    let held = |slot: &str| {
        let item = nbt.compound("equipment")?.compound(slot)?;
        item.str("id")
    };
    let cooldown = nbt
        .compound("Brain")
        .and_then(|brain| brain.compound("memories"))
        .and_then(|memories| memories.compound("minecraft:attack_target_cooldown"))
        .and_then(|memory| memory.int("value"));
    // A chicken is logged as it is added, before its rider is given
    // anything to hold.
    let chicken = nbt.str("id") == Some("minecraft:chicken");
    let riders: Vec<String> = nbt
        .compound_list("Passengers")
        .into_iter()
        .flatten()
        .map(|rider| {
            let mut rider = rider.clone();
            if chicken {
                rider.remove("equipment");
            }
            mob_summary(&rider, persistence)
        })
        .collect();
    format!(
        "{} left={} baby={} jockey={} kept={} {:?} {:?} {:?} {:?} {cooldown:?} {follow:?} {riders:?}",
        nbt.str("id").unwrap_or("?"),
        flag("LeftHanded"),
        flag("IsBaby"),
        flag("IsChickenJockey"),
        persistence && flag("PersistenceRequired"),
        held("mainhand"),
        held("offhand"),
        nbt.str("variant"),
        nbt.str("sound_variant"),
    )
}

/// What of a block entity must match.
fn block_entity_summary(nbt: &Compound, kind: Kind) -> (String, Compound) {
    let id = nbt.str("id").unwrap_or("?");
    let loot = format!(
        "{id} {:?} {:?}",
        nbt.str("LootTable"),
        nbt.long("LootTableSeed")
    );
    let keys: &[&str] = match id {
        "minecraft:banner" if matches!(kind, Kind::EndCity) => &["patterns"],
        "minecraft:brewing_stand" if matches!(kind, Kind::EndCity) => &["Items"],
        "minecraft:trial_spawner" => &["normal_config", "ominous_config"],
        "minecraft:vault" => &["config"],
        "minecraft:decorated_pot" => &["sherds"],
        "minecraft:mob_spawner" => &["SpawnData", "SpawnPotentials"],
        _ => &[],
    };
    let mut data = Compound::new();
    for &key in keys {
        if key == "config"
            && let Some(config) = nbt.compound(key)
        {
            // Vanilla leaves the standard vault loot table out when it saves.
            let mut config = config.clone();
            if config.str("loot_table").is_none() {
                config.insert("loot_table", "minecraft:chests/trial_chambers/reward");
            }
            data.insert(key, Tag::compound(config));
        } else if let Some(value) = nbt.get(key) {
            data.insert(key, value.clone());
        }
    }
    (loot, data)
}

/// Replays one dump, returning what differs.
fn replay(name: &str, text: &str) -> Vec<String> {
    let mut lines = text.lines();
    // run <structure> <seed> <cx> <cz> | <terrain> | <biome>
    let header = lines.next().unwrap();
    let mut parts = header.split(" | ");
    let fields: Vec<&str> = parts.next().unwrap().split(' ').collect();
    let (terrain, biome) = (parts.next().unwrap(), parts.next().unwrap());
    let seed: i64 = fields[1].parse().unwrap();
    let (index, definition) = structures()
        .enumerate()
        .find(|(_, entry)| entry.id() == fields[0])
        .unwrap();
    let step = definition.step();
    let kind = definition.kind();
    let index = structures()
        .take(index)
        .filter(|entry| entry.step() == step)
        .count();

    let mut lines = lines.peekable();
    let mut world = Layered::new(terrain, biome, seed);
    // A dump of the Nether says so on its second line.
    if lines.next_if_eq(&"dimension the_nether").is_some() {
        world.heights = NETHER;
    }
    if lines.next_if_eq(&"dimension the_end").is_some() {
        world.heights = Heights {
            sea_level: 0,
            ..NETHER
        };
    }
    world.peaceful = parts.next() == Some("peaceful");
    world.brightness = parts.next().map_or(0, |value| value.parse().unwrap());
    // The probe's flat generator supplies the depth of built underground structures.
    world.flat_depth = matches!(kind, Kind::Stronghold | Kind::Mineshaft { .. });
    let level_randoms = LevelRandoms::new(seed);
    let mut start: Option<Start> = None;
    let mut wrong = Vec::new();
    let mut last_tag = None;
    let mut blocks: BTreeMap<[i32; 3], String> = BTreeMap::new();
    let mut block_entities = BTreeMap::new();
    let mut entities = Vec::new();
    let mut ticks = BTreeSet::new();
    for line in lines {
        let fields: Vec<&str> = line.split(' ').collect();
        let pos =
            |at: usize| -> [i32; 3] { std::array::from_fn(|i| fields[at + i].parse().unwrap()) };
        match fields[0] {
            "nbt" if start.is_none() && fields.len() == 2 => {
                let tag = unhex(fields[1]);
                let vanilla =
                    Start::from_nbt(definition.id(), &tag).expect("a start this crate builds");
                if matches!(
                    kind,
                    Kind::Jigsaw(_)
                        | Kind::Stronghold
                        | Kind::Fortress
                        | Kind::Mineshaft { .. }
                        | Kind::Monument
                        | Kind::Mansion
                        | Kind::EndCity
                        | Kind::NetherFossil { .. }
                ) {
                    let mut random = CarverRandom::default();
                    random.chunk_seed(seed, vanilla.chunk.0, vanilla.chunk.1);
                    let ours =
                        pieces::begin(&kind, &world, &mut random, vanilla.chunk, seed, |_| true)
                            .expect("a start on the probe's flat generator");
                    if ours.pieces != vanilla.pieces {
                        let first = ours
                            .pieces
                            .iter()
                            .zip(&vanilla.pieces)
                            .position(|(a, b)| a != b);
                        wrong.push(format!(
                            "start has {} pieces, vanilla has {}, first differing piece: {first:?}",
                            ours.pieces.len(),
                            vanilla.pieces.len()
                        ));
                    }
                }
                start = Some(vanilla);
            }
            "chunk" => {
                let chunk: (i32, i32) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
                let mut random = FeatureRandom::default();
                let decoration = random.decoration_seed(seed, chunk.0 * 16, chunk.1 * 16);
                random.feature_seed(decoration, index, step);
                world.random = level_randoms.of_chunk(chunk);
                let start = start.as_mut().expect("a start before its chunks");
                // These pieces remember placement decisions across chunk saves.
                if matches!(kind, Kind::DesertPyramid | Kind::OceanRuin { .. }) {
                    let saved = start.nbt();
                    *start = Start::from_nbt(definition.id(), &saved).expect("saved start");
                    assert_eq!(start.nbt(), saved);
                }
                start.place(&mut world, &mut random, &Bounds::of_chunk(chunk));
            }
            "nbt" if fields[1] == "after" => last_tag = Some(unhex(fields[2])),
            // A rider is saved by what it rides, and alone comes out empty.
            "final" if fields[1] == "entity" => {
                let entity = unhex(fields[2]);
                if !entity.is_empty() {
                    entities.push(entity_summary(&entity, kind));
                }
            }
            "final" if fields[1] == "tick" => {
                ticks.insert(fields[2..].join(" "));
            }
            "final" => {
                blocks.insert(pos(1), fields[4].to_owned());
            }
            "block" if fields[1] == "entity" => {
                block_entities.insert(pos(2), block_entity_summary(&unhex(fields[5]), kind));
            }
            _ => {}
        }
    }

    let ours: BTreeMap<[i32; 3], String> = world
        .changed
        .iter()
        // The probe reads ordinary air from a section with no non-air blocks,
        // even if a piece has written cave air into it.
        .filter(|&(&pos, &state)| {
            world.non_air[&pos.map(|axis| axis >> 4)] != 0 && state != world.layer(pos)
        })
        .map(|(&pos, &state)| (pos, describe(state)))
        .collect();
    for (pos, theirs) in &blocks {
        match ours.get(pos) {
            Some(ours) if ours == theirs => {}
            ours => wrong.push(format!("{pos:?}: ours {ours:?}, theirs {theirs}")),
        }
    }
    for (pos, ours) in &ours {
        if !blocks.contains_key(pos) {
            wrong.push(format!("{pos:?}: ours {ours}, theirs untouched"));
        }
    }
    let ours: BTreeMap<_, _> = world
        .block_entities
        .iter()
        .map(|(&pos, nbt)| (pos, block_entity_summary(nbt, kind)))
        .collect();
    if ours != block_entities {
        wrong.push(format!(
            "block entities: ours {ours:?}, theirs {block_entities:?}"
        ));
    }
    let mut ours: Vec<String> = world
        .entities
        .iter()
        .map(|entity| entity_summary(entity, kind))
        .collect();
    ours.sort();
    entities.sort();
    if ours != entities {
        wrong.push(format!("entities: ours {ours:?}, theirs {entities:?}"));
    }
    for tick in world.ticks.symmetric_difference(&ticks) {
        let side = if ticks.contains(tick) {
            "theirs"
        } else {
            "ours"
        };
        wrong.push(format!("tick only in {side}: {tick}"));
    }
    let start = start.expect("a start");
    if Some(start.nbt()) != last_tag {
        wrong.push(format!(
            "start: ours {:?}, theirs {last_tag:?}",
            start.nbt()
        ));
    }
    let total = wrong.len();
    // `GLOWBERRY_STRUCTURE_WRONG` lists more than the first dozen.
    let listed = std::env::var("GLOWBERRY_STRUCTURE_WRONG").ok();
    wrong.truncate(listed.and_then(|count| count.parse().ok()).unwrap_or(12));
    wrong
        .into_iter()
        .map(|line| format!("{name} ({total} wrong): {line}"))
        .collect()
}

#[test]
fn structures_above_an_end_drop_stop_at_the_dimension_floor() {
    use glowberry_structures::{command::Plan, start::place_pieces};

    let terrain = glowberry_terrain::End::new(42);
    let chunk = (0, 2);
    for (id, lowest) in [
        ("minecraft:ocean_ruin_cold", 2),
        ("minecraft:ocean_ruin_warm", 2),
        ("minecraft:mansion", 1),
    ] {
        let mut world = Layered::new("air / 0..1 32..33 : air*100,stone", "minecraft:the_end", 42);
        world.heights = Heights {
            sea_level: 0,
            ..NETHER
        };
        let plan = Plan::structure(id, chunk).unwrap();
        let mut pieces = plan.lay_out(&terrain, 42).unwrap();
        place_pieces(
            &mut pieces,
            &mut world,
            &mut FeatureRandom::default(),
            &Bounds::of_chunk(chunk),
        );
        let bottom = world.changed.keys().map(|pos| pos[1]).min();
        assert_eq!(bottom, Some(lowest), "{id}");
    }
}

#[test]
fn mansion_wall_replaces_the_litter_support_across_a_template_edge() {
    use glowberry_features::block::Direction;
    let mut world = Layered::new("air", "minecraft:dark_forest", 7);
    let pos = [-3392, 108, -2513];
    for (floor, expected) in [
        (block::STONE, block::LEAF_LITTER),
        (block::COBBLESTONE_WALL, block::AIR),
    ] {
        world.set_block(pos[0], pos[1] - 1, pos[2], floor);
        assert_eq!(
            world.reshape(pos, block::LEAF_LITTER, Direction::Down, floor),
            expected
        );
    }
}

#[test]
fn places_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
        eprintln!("GLOWBERRY_STRUCTURE_PROBE unset: structure placement not checked");
        return;
    };
    let only = std::env::var("GLOWBERRY_STRUCTURE_ONLY").ok();
    let incomplete = |what: &str| -> ! {
        eprintln!("GLOWBERRY_INCOMPLETE_RECORDING");
        panic!("incomplete recording: {what}");
    };
    let mut files: Vec<_> = std::fs::read_dir(std::path::Path::new(&dir).join("place"))
        .unwrap_or_else(|e| incomplete(&format!("missing place dir: {e}")))
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let mut wrong = Vec::new();
    let mut replayed = 0;
    for path in files {
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        if only.as_deref().is_some_and(|only| !name.contains(only)) {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| incomplete(&format!("unreadable {name}: {e}")));
        let runs = text
            .strip_prefix("run ")
            .unwrap_or_else(|| incomplete(&format!("no run header in {name}")));
        for run in runs.split("\nrun ") {
            wrong.extend(replay(&name, run));
            replayed += 1;
        }
    }
    eprintln!("{replayed} placements replayed");
    if replayed == 0 {
        incomplete("no placement dumps");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Whatever a camp lays down or hangs up says which block that is on, not
/// where the template's author had it.
#[test]
fn camp_entities_know_their_own_blocks() {
    let (terrain, biome) = ("bedrock,stone*126,dirt*2,grass_block", "minecraft:forest");
    let (index, definition) = structures()
        .enumerate()
        .find(|(_, entry)| entry.id() == "minecraft:abandoned_camp_forest")
        .unwrap();
    let mut found = 0;
    for seed in 1..=8 {
        let mut world = Layered::new(terrain, biome, seed);
        let mut random = CarverRandom::default();
        random.chunk_seed(seed, 3, 5);
        let kind = definition.kind();
        let begun = pieces::begin(&kind, &world, &mut random, (3, 5), seed, |_| true).unwrap();
        let mut start = Start {
            structure: index as u16,
            chunk: (3, 5),
            pieces: begun.pieces,
        };
        for chunk in (0..8).flat_map(|x| (2..10).map(move |z| (x, z))) {
            let mut random = FeatureRandom::default();
            random.decoration_seed(seed, chunk.0 * 16, chunk.1 * 16);
            start.place(&mut world, &mut random, &Bounds::of_chunk(chunk));
        }
        for entity in &world.entities {
            let (Some(Tag::IntArray(block)), Some(at)) =
                (entity.get("block_pos"), entity.list("Pos"))
            else {
                continue;
            };
            let at = at.iter().map(|tag| match tag {
                Tag::Double(axis) => axis.floor() as i32,
                _ => panic!("{entity:?}"),
            });
            assert!(at.eq(block.iter().copied()), "{entity:?}");
            found += 1;
        }
    }
    assert!(found > 0, "no camp here has a cushion");
}

#[test]
fn spawned_mobs_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
        eprintln!("GLOWBERRY_STRUCTURE_PROBE unset: spawned mobs not checked");
        return;
    };
    let Ok(files) = std::fs::read_dir(std::path::Path::new(&dir).join("spawn")) else {
        eprintln!("no spawn dumps: spawned mobs not checked");
        return;
    };
    let mut wrong = Vec::new();
    let mut spawned = 0;
    for file in files {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        // mob <id> <biome>, then for each turn: spawn <number>, the draws
        // and `spawned <nbt as hex> <nbt as text>`.
        let mut lines = text.lines().skip_while(|line| !line.starts_with("mob "));
        let header: Vec<&str> = lines.next().expect("a mob line").split(' ').collect();
        assert_eq!(header[1], "minecraft:drowned");
        let mut world = Layered::new("bedrock,stone*90,gravel*3,water*33", header[2], 0);
        let mut turn = 0;
        for line in lines {
            let fields: Vec<&str> = line.split(' ').collect();
            match fields[0] {
                "spawn" => turn = fields[1].parse().unwrap(),
                "spawned" => {
                    world.random = Xoroshiro::from_seed(turn);
                    let ours = spawn::drowned(&mut world, [48, 31, 80]).expect("not peaceful");
                    let [ours, theirs] = [&ours, &unhex(fields[1])].map(|mob| {
                        let chicken = mob.str("id") == Some("minecraft:chicken");
                        // The whole of a chicken's rider is there by now.
                        let riders: Vec<String> = mob
                            .compound_list("Passengers")
                            .into_iter()
                            .flatten()
                            .filter(|_| chicken)
                            .map(|rider| mob_summary(rider, false))
                            .collect();
                        format!("{} {riders:?}", mob_summary(mob, false))
                    });
                    spawned += 1;
                    if ours != theirs && wrong.len() < 12 {
                        wrong.push(format!(
                            "{} turn {turn}: ours {ours}, theirs {theirs}",
                            path.display()
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    eprintln!("{spawned} mobs spawned");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Seed 42 has a ship three chunks west of the start. Check the search,
/// command layout and a single chunk placed from the saved pieces.
#[test]
fn end_city_ship() {
    use glowberry_data::villagers::MapTarget;
    use glowberry_structures::{Structures, command::Plan};

    const CITY: &str = "minecraft:end_city";
    let terrain = glowberry_terrain::End::new(42);
    let cities = Structures::end(42);
    let target = MapTarget {
        structures: &[CITY],
        radius: 1,
        decoration: "",
        zoom: 0,
        skip_known: false,
    };
    assert_eq!(
        cities.exploration_candidate(&terrain, (3, -115), target, &mut 0),
        Some((3, -115))
    );
    let starts = cities.touching(&terrain, (0, -115));
    let [start] = starts.as_slice() else {
        panic!("expected the ship")
    };
    assert_eq!(start.chunk, (3, -115));
    assert_eq!(start.pieces.len(), 88);
    let plan = Plan::structure(CITY, start.chunk).unwrap();
    assert_eq!(plan.lay_out(&terrain, 42).unwrap(), start.pieces);

    let mut saved = Start::from_nbt(CITY, &start.nbt()).unwrap();
    let mut world = Layered::new("end_stone*65", "minecraft:end_highlands", 42);
    world.heights = Heights {
        sea_level: 0,
        ..NETHER
    };
    saved.place(
        &mut world,
        &mut FeatureRandom::default(),
        &Bounds::of_chunk((0, -115)),
    );
    let frame = world
        .entities
        .iter()
        .find(|e| e.str("id") == Some("minecraft:item_frame"))
        .unwrap();
    assert_eq!(
        frame.int_array("block_pos"),
        Some([10, 129, -1832].as_slice())
    );
    assert_eq!(
        frame.compound("Item").unwrap().str("id"),
        Some("minecraft:elytra")
    );
    assert!(
        world
            .entities
            .iter()
            .any(|e| e.str("id") == Some("minecraft:shulker"))
    );
    let mut damaged = start.pieces[0].nbt();
    damaged.insert("TPX", i32::MAX);
    assert!(glowberry_structures::Piece::from_nbt(&damaged).is_none());
}
