//! One-off creature population, after the chunk's features and light.

use glowberry_data::{Aabb, EntityTypeId, TagKey, spawns, tags};
use glowberry_features::random::{CarverRandom, FeatureRandom};
use glowberry_light::{Channel, LitChunk};
use glowberry_protocol::packets::block::BlockPos;
#[cfg(test)]
use uuid::Uuid;

use super::chunk::{Chunk, ChunkPos, HEIGHT, MIN_Y};
use crate::entity::{
    mob::{Mob, MobRegistry, NaturalSpawn, vanilla::mounts},
    physics::{self, Terrain},
    saved::StoredEntity,
};

const TOP: i32 = MIN_Y + HEIGHT - 1;

pub(super) fn populate(
    seed: i64,
    pos: ChunkPos,
    chunk: &Chunk,
    mobs: &MobRegistry,
    biome: impl Fn([i32; 3]) -> u16,
) -> Vec<StoredEntity> {
    let mut entries = Vec::new();
    let mut individual = None;
    let mut coat = None;
    let x = pos.x * 16;
    let z = pos.z * 16;
    positions(
        seed,
        pos,
        chunk,
        mobs,
        || biome([x, TOP, z]),
        |id, at, yaw, ordinal| {
            let Some(ty) = mobs.get(id) else { return };
            let uuid = crate::host::uuid().as_u128();
            let random = individual.get_or_insert_with(|| FeatureRandom::new(uuid as i64));
            let mut mob = Mob::new(ty, uuid, at);
            mob.yaw = yaw;
            mob.head_yaw = yaw;
            let biome = biome(at.map(|axis| axis.floor() as i32));
            if ordinal == 0 {
                coat = None;
            }
            if let Some(litter) = mob.ty.hooks.generated_litter {
                litter(&mut mob, biome, &mut coat, random);
                mob.roll_spawn_traits(random);
            } else {
                mob.set_generated(biome, ordinal, glowberry_anvil::Difficulty::Normal, random);
                mounts::generate(&mut mob, &mut coat, random);
            }
            entries.push(StoredEntity::Mob(mob));
        },
    );
    entries
}

fn positions(
    seed: i64,
    pos: ChunkPos,
    chunk: &Chunk,
    mobs: &MobRegistry,
    biome: impl FnOnce() -> u16,
    mut place: impl FnMut(EntityTypeId, [f64; 3], f32, u8),
) {
    let mut random = CarverRandom::default();
    let [min_x, min_z] = [pos.x * 16, pos.z * 16];
    random.decoration_seed(seed, min_x, min_z);
    let mut chance = random.next_f32();
    if chance >= spawns::max_creature_probability() {
        return;
    }
    let biome = biome();
    let spawns = spawns::creatures(biome);
    if spawns.entries.is_empty() {
        return;
    }
    let size: i32 = spawns
        .entries
        .iter()
        .map(|entry| i32::from(entry.weight))
        .sum();
    while chance < spawns.probability {
        let mut choice = random.below(size);
        let group = spawns
            .entries
            .iter()
            .find(|entry| {
                choice -= i32::from(entry.weight);
                choice < 0
            })
            .unwrap();
        let count = if group.min == group.max {
            group.min
        } else {
            random.between(i32::from(group.min), i32::from(group.max)) as u8
        };
        let origin = [random.below(16), random.below(16)];
        let mut sample = origin;
        let placement = Placement::for_type(mobs, group.entity);
        let mut ordinal = 0;
        'group: for _ in 0..count {
            for _ in 0..4 {
                let placed = match placement.position(chunk, [min_x, min_z], sample, biome) {
                    Attempt::Place(at) => {
                        place(group.entity, at, random.next_f32() * 360.0, ordinal);
                        ordinal += 1;
                        true
                    }
                    Attempt::Step => false,
                    // The remaining attempts repeat these checks at the
                    // same location without consuming any random draws.
                    Attempt::Stop => break 'group,
                };
                let mut step = || {
                    [
                        random.below(5) - random.below(5),
                        random.below(5) - random.below(5),
                    ]
                };
                let [dx, dz] = step();
                sample = [sample[0] + dx, sample[1] + dz];
                while !sample.iter().all(|axis| (0..16).contains(axis)) {
                    let [dx, dz] = step();
                    sample = [origin[0] + dx, origin[1] + dz];
                }
                if placed {
                    break;
                }
            }
        }
        chance = random.next_f32();
    }
}

/// Unsupported species still need placement rules: a successful attempt
/// consumes a yaw draw and ends that member's retries.
struct Placement {
    width: f32,
    height: f32,
    floor: TagKey,
    motion_blocking: bool,
    animal_light: bool,
}

enum Attempt {
    /// Basic ground placement failed, so the next attempt moves.
    Step,
    /// The species rejected the ground, light or its box struck a block.
    Stop,
    Place([f64; 3]),
}

impl Placement {
    fn ground(width: f32, height: f32, floor: TagKey) -> Self {
        Self {
            width,
            height,
            floor,
            motion_blocking: false,
            animal_light: true,
        }
    }

    fn for_type(mobs: &MobRegistry, entity: EntityTypeId) -> Self {
        const ANIMALS: TagKey = tags::block::ANIMALS_SPAWNABLE_ON;
        if let Some(mob) = mobs.get(entity) {
            let (width, height) = mob.dimensions();
            return match mob.natural_spawn() {
                Some(NaturalSpawn::Animal { ground_tag }) => Self {
                    width,
                    height,
                    floor: ground_tag,
                    motion_blocking: ground_tag == tags::block::PARROTS_SPAWNABLE_ON,
                    animal_light: true,
                },
                _ => Self {
                    animal_light: false,
                    ..Self::ground(width, height, ANIMALS)
                },
            };
        }
        match entity.name() {
            "minecraft:armadillo" => Self::ground(0.7, 0.65, tags::block::ARMADILLO_SPAWNABLE_ON),
            "minecraft:fox" => Self::ground(0.6, 0.7, tags::block::FOXES_SPAWNABLE_ON),
            "minecraft:frog" => Self::ground(0.5, 0.5, tags::block::FROGS_SPAWNABLE_ON),
            "minecraft:goat" => Self::ground(0.9, 1.3, tags::block::GOATS_SPAWNABLE_ON),
            "minecraft:panda" => Self::ground(1.3, 1.25, ANIMALS),
            "minecraft:polar_bear" => {
                Self::ground(1.4, 1.4, tags::block::POLAR_BEARS_SPAWNABLE_ON_ALTERNATE)
            }
            "minecraft:turtle" => Self::ground(1.2, 0.4, tags::block::SAND),
            _ => Self::ground(0.9, 1.0, ANIMALS),
        }
    }

    fn position(&self, chunk: &Chunk, origin: [i32; 2], [x, z]: [i32; 2], biome: u16) -> Attempt {
        let map = if self.motion_blocking { 2 } else { 3 };
        let f = |value: i32| {
            f64::from(value).clamp(f64::from(self.width), 16.0 - f64::from(self.width))
        };
        let [centre_x, centre_z] = [f(x), f(z)];
        let (cx, cz) = (centre_x.floor() as usize, centre_z.floor() as usize);
        let y = chunk.height(map, x as usize, z as usize);
        let raw_below = chunk.block(x as usize, y - 1, z as usize);
        if y <= MIN_Y || !physics::is_full_block(raw_below) {
            return Attempt::Step;
        }
        let below = chunk.block(cx, y - 1, cz);
        let block = |tag: TagKey| tag.contains(below.block().0);
        let ground = if self.floor == tags::block::POLAR_BEARS_SPAWNABLE_ON_ALTERNATE {
            block(tags::block::ANIMALS_SPAWNABLE_ON)
                || (block(self.floor)
                    && tags::worldgen_biome::POLAR_BEARS_SPAWN_ON_ALTERNATE_BLOCKS.contains(biome))
        } else {
            block(self.floor)
        };
        for dy in 0..=1 {
            let state = chunk.block(x as usize, y + dy, z as usize);
            let data = state.data();
            if !data.fluid.is_empty()
                || physics::is_full_block(state)
                || tags::block::PREVENT_MOB_SPAWNING_INSIDE.contains(state.block().0)
                || tags::block::INVALID_SPAWN_INSIDE.contains(state.block().0)
            {
                return Attempt::Step;
            }
        }
        let light = chunk.light();
        let lit = !self.animal_light
            || crate::game::animal_light_allows(
                light.level(Channel::Sky, cx, y, cz),
                light.level(Channel::Block, cx, y, cz),
            );
        if !ground || !lit || (self.floor == tags::block::SAND && y >= 67) {
            return Attempt::Stop;
        }
        let radius = f64::from(self.width) / 2.0;
        let area = Aabb {
            min: [centre_x - radius, f64::from(y), centre_z - radius],
            max: [
                centre_x + radius,
                f64::from(y) + f64::from(self.height),
                centre_z + radius,
            ],
        };
        if physics::is_stuck(&ChunkTerrain(chunk), &area) {
            return Attempt::Stop;
        }
        Attempt::Place([
            f64::from(origin[0]) + centre_x,
            f64::from(y),
            f64::from(origin[1]) + centre_z,
        ])
    }
}

struct ChunkTerrain<'a>(&'a Chunk);

impl Terrain for ChunkTerrain<'_> {
    fn block(&self, pos: BlockPos) -> glowberry_data::BlockState {
        if (0..16).contains(&pos.x) && (0..16).contains(&pos.z) {
            self.0.block(pos.x as usize, pos.y, pos.z as usize)
        } else {
            glowberry_data::BlockState::AIR
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, thread, time::Duration};

    use glowberry_data::{SyncedRegistry, block};

    use super::*;
    use crate::{
        config::{Config, LevelType},
        world::World,
    };

    const EXAMPLE: ChunkPos = ChunkPos { x: 1, z: -3 };

    fn biome_id(name: &str) -> u16 {
        SyncedRegistry::get("minecraft:worldgen/biome")
            .unwrap()
            .id_of(name)
            .unwrap() as u16
    }

    fn flat(stripes: bool, ground: glowberry_data::BlockState) -> Chunk {
        let mut chunk = Chunk::empty();
        for x in 0..16 {
            for z in 0..16 {
                let state = if stripes && x % 2 == 0 {
                    block::STONE
                } else {
                    ground
                };
                chunk.set_block(x, 63, z, state);
            }
        }
        glowberry_light::Relighter::new(glowberry_light::Height::OVERWORLD).prelight(&mut chunk);
        chunk
    }

    #[derive(Debug, PartialEq)]
    struct Animal<'a> {
        kind: &'a str,
        pos: [f64; 3],
        yaw: f32,
        variant: Option<&'a str>,
        rabbit_age: Option<i32>,
    }

    #[test]
    fn plains_herds_keep_vanilla_order_across_retries_and_mixed_spawns() {
        let mobs = MobRegistry::vanilla();
        let biome = biome_id("minecraft:plains");
        for (seed, stripes, expected) in [
            (
                42,
                false,
                &[
                    ("minecraft:pig", [22.0, 64.0, -45.0], 302.66537),
                    ("minecraft:pig", [23.0, 64.0, -46.0], 139.73438),
                    ("minecraft:pig", [21.0, 64.0, -45.0], 181.94142),
                    ("minecraft:pig", [22.0, 64.0, -47.0], 168.87027),
                ][..],
            ),
            (
                765,
                true,
                &[
                    ("minecraft:chicken", [29.0, 64.0, -44.0], 242.71994),
                    ("minecraft:donkey", [25.0, 64.0, -38.0], 4.383931),
                    ("minecraft:chicken", [29.0, 64.0, -45.0], 64.84672),
                    ("minecraft:chicken", [31.0, 64.0, -44.0], 257.0854),
                    ("minecraft:chicken", [29.0, 64.0, -44.0], 37.867405),
                ][..],
            ),
        ] {
            let entries = populate(
                seed,
                EXAMPLE,
                &flat(stripes, block::GRASS_BLOCK),
                &mobs,
                |_| biome,
            );
            let actual = summaries(entries);
            assert_eq!(
                actual
                    .into_iter()
                    .map(|animal| (animal.kind, animal.pos, animal.yaw))
                    .collect::<Vec<_>>(),
                expected,
                "seed {seed}"
            );
        }
    }

    #[test]
    fn original_animals_survive_an_offline_pregen_and_reload() {
        let path =
            std::env::temp_dir().join(format!("glowberry-population-save-{}", Uuid::new_v4()));
        let config = Config {
            world: path.clone(),
            level_type: LevelType::Normal,
            seed: Some(42),
            worldgen_threads: 2,
            ..Config::default()
        };
        super::super::pregen::run(
            &config,
            ["4", "-1", "4", "-1"].map(String::from).into_iter(),
        )
        .unwrap();
        let load = || {
            let mut world = World::open(&config).unwrap();
            let pos = ChunkPos { x: 4, z: -1 };
            world.chunk(pos);
            while world.waiting_chunks() > 0 {
                world.tick();
                thread::sleep(Duration::from_millis(1));
            }
            let entries: Vec<_> = world
                .entity_reads()
                .into_iter()
                .flat_map(|(_, read)| {
                    read.unwrap()
                        .entries
                        .into_iter()
                        .filter_map(|entry| match entry {
                            StoredEntity::Mob(mob) => Some((mob.uuid, mob.type_id, mob.pos)),
                            _ => None,
                        })
                })
                .collect();
            world.shutdown();
            entries
        };
        let first = load();
        assert!(
            first
                .iter()
                .any(|(_, ty, pos)| ty.name() == "minecraft:cow" && *pos == [72.0, 68.0, -1.0])
        );
        assert_eq!(load(), first);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn population_matches_vanilla_probe() {
        let Some(paths) = std::env::var_os("GLOWBERRY_MOB_TRACE") else {
            return;
        };
        let mob_types = MobRegistry::vanilla();
        let mut normal = HashMap::<i64, HashMap<_, _>>::new();
        let mut mismatches = 0;
        let mut compared = 0;
        let mut animals = 0;
        let mut matches = 0;
        let mut produced = 0;
        let mut skipped = HashMap::<String, usize>::new();
        let mut check = |title: &str, expected: &[Animal<'_>], actual: &[Animal<'_>]| {
            compared += 1;
            animals += expected.len();
            produced += actual.len();
            matches += expected
                .iter()
                .filter(|animal| actual.contains(animal))
                .count();
            if expected != actual {
                mismatches += 1;
                if mismatches <= 20 {
                    eprintln!("{title}\n  expected: {expected:?}\n    actual: {actual:?}");
                }
            }
        };
        let dumps: Vec<_> = std::env::split_paths(&paths)
            .map(|path| {
                let dump = std::fs::read_to_string(&path).unwrap();
                (path, dump)
            })
            .collect();
        let mut snapshots = Vec::new();
        let mut synthetic = Vec::new();
        for (path, dump) in &dumps {
            let mut lines = dump
                .lines()
                .filter(|l| {
                    l.starts_with("entity ") || l.starts_with("normal ") || l.starts_with("flat ")
                })
                .peekable();
            while let Some(header) = lines.next() {
                let mut fields = header.split_whitespace();
                let mode = fields.next().unwrap();
                let seed = fields.next().unwrap().parse().unwrap();
                let pos = ChunkPos {
                    x: fields.next().unwrap().parse().unwrap(),
                    z: fields.next().unwrap().parse().unwrap(),
                };
                let biome = fields.next().unwrap();
                let expected =
                    std::iter::from_fn(|| lines.next_if(|line| line.starts_with("entity ")))
                        .filter_map(|line| {
                            let mut fields = line.split_whitespace().skip(1);
                            let kind = fields.next().unwrap();
                            if EntityTypeId::from_name(kind)
                                .and_then(|id| mob_types.get(id))
                                .is_none()
                            {
                                *skipped.entry(kind.into()).or_default() += 1;
                                return None;
                            }
                            let pos =
                                std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
                            let yaw = fields.next().unwrap().parse().unwrap();
                            assert_eq!(fields.next().unwrap().parse::<f32>().unwrap(), 0.0);
                            let variant = fields.next().filter(|value| *value != "-");
                            Some(Animal {
                                kind,
                                pos,
                                yaw,
                                variant,
                                rabbit_age: (kind == "minecraft:rabbit")
                                    .then(|| fields.nth(1).unwrap().parse().unwrap()),
                            })
                        })
                        .collect::<Vec<_>>();
                if mode == "normal" {
                    if let Some(snapshot) = fields.next().filter(|field| *field != "-") {
                        snapshots.push((seed, pos, biome, path.with_file_name(snapshot), expected));
                    } else {
                        normal.entry(seed).or_default().insert(pos, expected);
                    }
                } else {
                    let mut fields = fields.peekable();
                    let stripes = fields.next_if_eq(&"striped").is_some();
                    let ground = fields.next().map_or(block::GRASS_BLOCK, |name| {
                        glowberry_data::BlockId::from_name(name)
                            .unwrap()
                            .default_state()
                    });
                    synthetic.push((seed, pos, biome, stripes, ground, expected));
                }
            }
        }
        for (seed, pos, biome, stripes, ground, expected) in synthetic {
            let biome = biome_id(&format!(
                "minecraft:{}",
                biome.trim_start_matches("minecraft:")
            ));
            let chunk = flat(stripes, ground);
            let entries = populate(seed, pos, &chunk, &mob_types, |_| biome);
            let actual = summaries(entries);
            check(&format!("flat {seed} {pos:?}"), &expected, &actual);
        }
        let mut generators = HashMap::new();
        for (seed, pos, biome, snapshot, expected) in snapshots {
            let data =
                glowberry_anvil::ChunkData::from_bytes(&std::fs::read(&snapshot).unwrap()).unwrap();
            let chunk =
                super::super::storage::load(data, glowberry_light::Height::OVERWORLD).unwrap();
            let generator = generators
                .entry(seed)
                .or_insert_with(|| glowberry_terrain::Generator::new(seed));
            let corner = [pos.x * 16, TOP, pos.z * 16];
            let entries = populate(seed, pos, &chunk, &mob_types, |at| {
                if at == corner {
                    return biome_id(biome);
                }
                if at[0] >> 4 == pos.x && at[2] >> 4 == pos.z {
                    return chunk.biome((at[0] & 15) as usize, at[1], (at[2] & 15) as usize);
                }
                let [x, y, z] = generator.biome_cell(at[0], at[1], at[2]);
                generator.biome_at_quart(x, y.clamp(MIN_Y >> 2, TOP >> 2), z)
            });
            check(
                &format!("vanilla terrain {seed} {pos:?}"),
                &expected,
                &summaries(entries),
            );
        }
        for (seed, expected) in normal {
            let path =
                std::env::temp_dir().join(format!("glowberry-population-{}", Uuid::new_v4()));
            let mut world = World::open(&Config {
                world: path.clone(),
                level_type: LevelType::Normal,
                worldgen_threads: 2,
                seed: Some(seed),
                ..Config::default()
            })
            .unwrap();
            let mut positions: Vec<_> = expected
                .keys()
                .flat_map(|&pos| super::super::pipeline::around(pos, 1))
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect();
            positions.sort_unstable_by_key(|pos| (pos.z, pos.x));
            for pos in positions {
                world.chunk(pos);
            }
            let mut actual = HashMap::<ChunkPos, Vec<Animal<'static>>>::new();
            while world.waiting_chunks() > 0 {
                world.tick();
                for (pos, read) in world.entity_reads() {
                    actual
                        .entry(pos)
                        .or_default()
                        .extend(summaries(read.unwrap().entries));
                }
                thread::sleep(Duration::from_millis(1));
            }
            for (pos, expected) in expected {
                check(
                    &format!("normal {seed} {pos:?}"),
                    &expected,
                    actual.get(&pos).map_or(&[], Vec::as_slice),
                );
            }
            world.shutdown();
            std::fs::remove_dir_all(path).unwrap();
        }
        eprintln!(
            "{compared} chunks, {matches}/{animals} matching vanilla animals, {produced} placed, {skipped:?} skipped"
        );
        assert_eq!(mismatches, 0);
    }

    fn summaries(entries: Vec<StoredEntity>) -> Vec<Animal<'static>> {
        entries
            .into_iter()
            .filter_map(|entry| {
                let StoredEntity::Mob(mob) = entry else {
                    return None;
                };
                Some(Animal {
                    kind: mob.type_id.name(),
                    pos: mob.pos,
                    yaw: mob.yaw,
                    variant: mob.ty.variant_name(mob.variant, false),
                    rabbit_age: (mob.type_id.name() == "minecraft:rabbit").then_some(mob.age),
                })
            })
            .collect()
    }

    #[test]
    fn animal_population_light_matches_vanilla() {
        use glowberry_light::{Channel, Height, LitChunk, Relighter};
        let Some(path) = std::env::var_os("GLOWBERRY_ANIMAL_LIGHT_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mobs = MobRegistry::vanilla();
        let mut relighter = Relighter::new(Height::OVERWORLD);
        let mut cases = 0;
        let mut striped_cases = 0;
        let mut half_lit_cases = 0;
        let mut half_lit_chunk: Option<Chunk> = None;
        for row in trace.lines() {
            if let Some(rest) = row.strip_prefix("population ") {
                let [biome, floor, _time, sky, block_light, _darken, expected] = rest
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let sky: u8 = sky.parse().unwrap();
                let block_light: u8 = block_light.parse().unwrap();
                let expected: usize = expected.parse().unwrap();
                let floor_state = glowberry_data::BlockId::from_name(floor)
                    .unwrap()
                    .default_state();
                let mut chunk = Chunk::empty();
                let leaf_y = if sky == 15 {
                    None
                } else {
                    Some(64 + 14 - i32::from(sky))
                };
                let at_y64 = if block_light == 15 {
                    block::LIGHT.with_str("level", "15").unwrap()
                } else {
                    block::AIR
                };
                let at_y66 = if block_light == 8 || block_light == 9 {
                    block::LIGHT
                        .with_str("level", &(block_light + 2).to_string())
                        .unwrap()
                } else {
                    block::AIR
                };
                for x in 0..16 {
                    for z in 0..16 {
                        chunk.set_block(x, 63, z, floor_state);
                        chunk.set_block(x, 64, z, at_y64);
                        chunk.set_block(x, 66, z, at_y66);
                        if let Some(y) = leaf_y {
                            chunk.set_block(x, y, z, block::OAK_LEAVES);
                        }
                    }
                }
                relighter.prelight(&mut chunk);
                assert_eq!(chunk.light().level(Channel::Sky, 6, 64, 3), sky, "{row}");
                assert_eq!(
                    chunk.light().level(Channel::Block, 6, 64, 3),
                    block_light,
                    "{row}"
                );
                let biome = biome_id(biome);
                let entries = populate(42, EXAMPLE, &chunk, &mobs, |_| biome);
                assert_eq!(entries.len(), expected, "{row}");
                cases += 1;
            } else if let Some(rest) = row.strip_prefix("population-striped ") {
                let [dark_sky, dark_block, lit_sky, lit_block, expected] = rest
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let mut chunk = Chunk::empty();
                for x in 0..16 {
                    for z in 0..16 {
                        chunk.set_block(x, 63, z, block::GRASS_BLOCK);
                        chunk.set_block(x, 64 + 14, z, block::OAK_LEAVES);
                    }
                }
                chunk.set_block(7, 66, 2, block::LIGHT.with_str("level", "11").unwrap());
                relighter.prelight(&mut chunk);
                assert_eq!(
                    chunk.light().level(Channel::Sky, 6, 64, 3),
                    dark_sky.parse::<u8>().unwrap(),
                    "{row}"
                );
                assert_eq!(
                    chunk.light().level(Channel::Block, 6, 64, 3),
                    dark_block.parse::<u8>().unwrap(),
                    "{row}"
                );
                assert_eq!(
                    chunk.light().level(Channel::Sky, 7, 64, 2),
                    lit_sky.parse::<u8>().unwrap(),
                    "{row}"
                );
                assert_eq!(
                    chunk.light().level(Channel::Block, 7, 64, 2),
                    lit_block.parse::<u8>().unwrap(),
                    "{row}"
                );
                let plains = biome_id("minecraft:plains");
                let entries = populate(42, EXAMPLE, &chunk, &mobs, |_| plains);
                assert_eq!(entries.len(), expected.parse::<usize>().unwrap(), "{row}");
                striped_cases += 1;
            } else if let Some(rest) = row.strip_prefix("population-half-lit ") {
                let [seed, expected] = rest
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let seed: i64 = seed.parse().unwrap();
                let expected: usize = expected.parse().unwrap();
                let chunk = half_lit_chunk.get_or_insert_with(|| {
                    let mut chunk = Chunk::empty();
                    let light15 = block::LIGHT.with_str("level", "15").unwrap();
                    for x in 0..16 {
                        for z in 0..16 {
                            chunk.set_block(x, 63, z, block::GRASS_BLOCK);
                            chunk.set_block(x, 64 + 14, z, block::OAK_LEAVES);
                            if x >= 11 {
                                chunk.set_block(x, 66, z, light15);
                            }
                        }
                    }
                    relighter.prelight(&mut chunk);
                    assert_eq!(chunk.light().level(Channel::Sky, 6, 64, 3), 0);
                    assert_eq!(chunk.light().level(Channel::Block, 6, 64, 3), 8);
                    assert_eq!(chunk.light().level(Channel::Sky, 7, 64, 3), 0);
                    assert_eq!(chunk.light().level(Channel::Block, 7, 64, 3), 9);
                    chunk
                });
                let plains = biome_id("minecraft:plains");
                let entries = populate(seed, EXAMPLE, chunk, &mobs, |_| plains);
                assert_eq!(entries.len(), expected, "{row}");
                half_lit_cases += 1;
            }
        }
        assert!(cases > 0);
        assert!(striped_cases > 0);
        assert!(half_lit_cases > 0);
    }

    #[test]
    fn population_waits_for_settled_neighbourhood_and_survives_early_unload() {
        let path = std::env::temp_dir().join(format!("glowberry-pop-3x3-{}", Uuid::new_v4()));
        let config = Config {
            world: path.clone(),
            level_type: LevelType::Normal,
            generate_structures: false,
            seed: Some(42),
            worldgen_threads: 1,
            ..Config::default()
        };
        let target = ChunkPos { x: 4, z: -1 };
        {
            let mut world = World::open(&config).unwrap();
            world.chunk(target);
            while world.waiting_chunks() > 0 {
                world.tick();
                thread::sleep(Duration::from_millis(1));
            }
            assert!(
                world.pending_population.contains(&target),
                "isolated chunk should wait for its 3x3 before populating"
            );
            assert!(world.entity_reads().is_empty());
            world.shutdown();
        }
        // Unloading before the 3x3 arrived must save status minecraft:light so
        // reopening and loading its neighbourhood populates it once.
        let mut regions = glowberry_anvil::RegionStorage::new(
            path.join("dimensions/minecraft/overworld/region"),
            glowberry_anvil::Compression::default(),
            4,
        );
        let saved = glowberry_anvil::ChunkData::from_bytes(
            &regions.read(target.x, target.z).unwrap().unwrap(),
        )
        .unwrap();
        assert_eq!(&*saved.status, "minecraft:light");
        drop(regions);

        let mut world = World::open(&config).unwrap();
        let mut order: Vec<_> = super::super::pipeline::around(target, 1).collect();
        order.sort_unstable_by_key(|pos| (pos.z, pos.x));
        // Request target before its southern neighbour (4, 0) arrives.
        order.retain(|&pos| pos != target);
        order.insert(0, target);
        for pos in order {
            world.chunk(pos);
        }
        let mut got = Vec::new();
        while world.waiting_chunks() > 0 {
            world.tick();
            for (pos, read) in world.entity_reads() {
                if pos == target {
                    got.extend(summaries(read.unwrap().entries));
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        assert!(!world.pending_population.contains(&target));
        assert_eq!(got, summaries(world.generated_mobs(target)));
        assert!(
            got.iter()
                .any(|a| a.kind == "minecraft:cow" && a.pos == [72.0, 68.0, -1.0]),
            "settled light at (72, 68, -1) should allow vanilla's cow group: {got:?}"
        );
        world.shutdown();
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn animal_population_real_worldgen_matches_vanilla() {
        let Some(paths) = std::env::var_os("GLOWBERRY_MOB_TRACE") else {
            return;
        };
        let mob_types = MobRegistry::vanilla();
        let mut normal = HashMap::<i64, HashMap<ChunkPos, Vec<Animal<'_>>>>::new();
        let dumps: Vec<_> = std::env::split_paths(&paths)
            .map(|path| std::fs::read_to_string(&path).unwrap())
            .collect();
        for dump in &dumps {
            let mut lines = dump
                .lines()
                .filter(|l| l.starts_with("entity ") || l.starts_with("normal "))
                .peekable();
            while let Some(header) = lines.next() {
                let mut fields = header.split_whitespace();
                if fields.next() != Some("normal") {
                    continue;
                }
                let seed: i64 = fields.next().unwrap().parse().unwrap();
                let pos = ChunkPos {
                    x: fields.next().unwrap().parse().unwrap(),
                    z: fields.next().unwrap().parse().unwrap(),
                };
                let _biome = fields.next().unwrap();
                let expected =
                    std::iter::from_fn(|| lines.next_if(|line| line.starts_with("entity ")))
                        .filter_map(|line| {
                            let mut fields = line.split_whitespace().skip(1);
                            let kind = fields.next().unwrap();
                            EntityTypeId::from_name(kind).and_then(|id| mob_types.get(id))?;
                            let pos =
                                std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
                            let yaw = fields.next().unwrap().parse().unwrap();
                            assert_eq!(fields.next().unwrap().parse::<f32>().unwrap(), 0.0);
                            let variant = fields.next().filter(|value| *value != "-");
                            Some(Animal {
                                kind,
                                pos,
                                yaw,
                                variant,
                                rabbit_age: (kind == "minecraft:rabbit")
                                    .then(|| fields.nth(1).unwrap().parse().unwrap()),
                            })
                        })
                        .collect::<Vec<_>>();
                if fields.next().filter(|field| *field != "-").is_none() {
                    normal.entry(seed).or_default().insert(pos, expected);
                }
            }
        }
        assert!(
            !normal.is_empty(),
            "GLOWBERRY_MOB_TRACE had no non-snapshot normal chunks"
        );
        for (seed, expected) in normal {
            let mut halo: Vec<_> = expected
                .keys()
                .flat_map(|&pos| super::super::pipeline::around(pos, 1))
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect();
            halo.sort_unstable_by_key(|pos| (pos.z, pos.x));

            for (threads, checkerboard, check_vanilla) in [(1, false, true), (2, true, false)] {
                let path = std::env::temp_dir().join(format!(
                    "glowberry-pop-real-{threads}-{checkerboard}-{}",
                    Uuid::new_v4()
                ));
                let mut world = World::open(&Config {
                    world: path.clone(),
                    level_type: LevelType::Normal,
                    generate_structures: false,
                    worldgen_threads: threads,
                    seed: Some(seed),
                    ..Config::default()
                })
                .unwrap();
                let mut actual = HashMap::<ChunkPos, Vec<Animal<'static>>>::new();
                let mut drain = |world: &mut World| {
                    while world.waiting_chunks() > 0 {
                        world.tick();
                        for (pos, read) in world.entity_reads() {
                            actual
                                .entry(pos)
                                .or_default()
                                .extend(summaries(read.unwrap().entries));
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                };
                if checkerboard {
                    // Load even-parity chunks before their cardinal neighbours
                    // so immediate population would see unsettled border light.
                    for parity in [0, 1] {
                        for &pos in &halo {
                            if (pos.x + pos.z).rem_euclid(2) == parity {
                                world.chunk(pos);
                            }
                        }
                        drain(&mut world);
                    }
                } else {
                    for &pos in &halo {
                        world.chunk(pos);
                    }
                    drain(&mut world);
                }
                let mut light_diffs = 0;
                let mut matched = 0;
                let mut total = 0;
                for (&pos, expected) in &expected {
                    assert!(
                        !world.pending_population.contains(&pos),
                        "chunk {pos:?} was not populated after its 3x3 loaded"
                    );
                    let got = actual.get(&pos).map_or(&[][..], Vec::as_slice);
                    let settled = summaries(world.generated_mobs(pos));
                    if got != settled.as_slice() {
                        light_diffs += 1;
                        eprintln!(
                            "unsettled light diff (threads={threads} checkerboard={checkerboard}) {pos:?}\n  during:  {got:?}\n  settled: {settled:?}"
                        );
                    }
                    total += expected.len();
                    matched += expected.iter().filter(|a| got.contains(a)).count();
                }
                eprintln!(
                    "real worldgen seed={seed} threads={threads} checkerboard={checkerboard}: {matched}/{total} vanilla animals, {light_diffs} unsettled-light diffs"
                );
                assert_eq!(
                    light_diffs, 0,
                    "population read unsettled border light (threads={threads}, checkerboard={checkerboard})"
                );
                if check_vanilla {
                    assert_eq!(
                        matched, total,
                        "missed vanilla animals on seed {seed} ({matched}/{total})"
                    );
                }
                world.shutdown();
                std::fs::remove_dir_all(path).unwrap();
            }
        }
    }
}
