//! One-off creature population, after the chunk's features and light.

use patinamc_data::{Aabb, EntityTypeId, spawns, tag};
use patinamc_features::random::{CarverRandom, FeatureRandom};
use patinamc_protocol::packets::block::BlockPos;
use uuid::Uuid;

use super::chunk::{Chunk, ChunkPos, HEIGHT, MIN_Y};
use crate::entity::{
    mob::{Mob, MobRegistry},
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
            let uuid = Uuid::new_v4().as_u128();
            let random = individual.get_or_insert_with(|| FeatureRandom::new(uuid as i64));
            let mut mob = Mob::new(ty, uuid, at);
            mob.yaw = yaw;
            mob.head_yaw = yaw;
            mob.set_generated(biome(at.map(|axis| axis.floor() as i32)), ordinal, random);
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
    if chance >= spawns::MAX_CREATURE_PROBABILITY {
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
    floor: &'static str,
    motion_blocking: bool,
}

enum Attempt {
    /// Basic ground placement failed, so the next attempt moves.
    Step,
    /// The species rejected the ground or its box struck a block.
    Stop,
    Place([f64; 3]),
}

impl Placement {
    fn ground(width: f32, height: f32, floor: &'static str) -> Self {
        Self {
            width,
            height,
            floor,
            motion_blocking: false,
        }
    }

    fn for_type(mobs: &MobRegistry, entity: EntityTypeId) -> Self {
        const ANIMALS: &str = "minecraft:animals_spawnable_on";
        match entity.name() {
            "minecraft:armadillo" => Self::ground(0.7, 0.65, "minecraft:armadillo_spawnable_on"),
            "minecraft:camel" => Self::ground(1.7, 2.375, "minecraft:camels_spawnable_on"),
            "minecraft:donkey" => Self::ground(1.396_484_4, 1.5, ANIMALS),
            "minecraft:fox" => Self::ground(0.6, 0.7, "minecraft:foxes_spawnable_on"),
            "minecraft:frog" => Self::ground(0.5, 0.5, "minecraft:frogs_spawnable_on"),
            "minecraft:goat" => Self::ground(0.9, 1.3, "minecraft:goats_spawnable_on"),
            "minecraft:horse" => Self::ground(1.396_484_4, 1.6, ANIMALS),
            "minecraft:llama" => Self::ground(0.9, 1.87, ANIMALS),
            "minecraft:mooshroom" => Self::ground(0.9, 1.4, "minecraft:mooshrooms_spawnable_on"),
            "minecraft:panda" => Self::ground(1.3, 1.25, ANIMALS),
            "minecraft:parrot" => Self {
                motion_blocking: true,
                ..Self::ground(0.5, 0.9, "minecraft:parrots_spawnable_on")
            },
            "minecraft:polar_bear" => {
                Self::ground(1.4, 1.4, "minecraft:polar_bears_spawnable_on_alternate")
            }
            "minecraft:rabbit" => Self::ground(0.49, 0.6, "minecraft:rabbits_spawnable_on"),
            "minecraft:turtle" => Self::ground(1.2, 0.4, "minecraft:sand"),
            "minecraft:wolf" => Self::ground(0.6, 0.85, "minecraft:wolves_spawnable_on"),
            _ => {
                let (width, height) = mobs.get(entity).map_or((0.9, 1.0), |mob| mob.dimensions());
                Self::ground(width, height, ANIMALS)
            }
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
        let block = |name| {
            tag("minecraft:block", name)
                .is_some_and(|ids| ids.binary_search(&u32::from(below.block().0)).is_ok())
        };
        let ground = if self.floor == "minecraft:polar_bears_spawnable_on_alternate" {
            block("minecraft:animals_spawnable_on")
                || (block(self.floor)
                    && tag(
                        "minecraft:worldgen/biome",
                        "minecraft:polar_bears_spawn_on_alternate_blocks",
                    )
                    .is_some_and(|ids| ids.binary_search(&u32::from(biome)).is_ok()))
        } else {
            block(self.floor)
        };
        for dy in 0..=1 {
            let state = chunk.block(x as usize, y + dy, z as usize);
            let data = state.data();
            if !data.fluid.is_empty()
                || physics::is_full_block(state)
                || [
                    "minecraft:prevent_mob_spawning_inside",
                    "minecraft:invalid_spawn_inside",
                ]
                .iter()
                .any(|name| {
                    tag("minecraft:block", name)
                        .is_some_and(|ids| ids.binary_search(&u32::from(state.block().0)).is_ok())
                })
            {
                return Attempt::Step;
            }
        }
        if !ground || (self.floor == "minecraft:sand" && y >= 67) {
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
    fn block(&self, pos: BlockPos) -> patinamc_data::BlockState {
        if (0..16).contains(&pos.x) && (0..16).contains(&pos.z) {
            self.0.block(pos.x as usize, pos.y, pos.z as usize)
        } else {
            patinamc_data::BlockState::AIR
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, thread, time::Duration};

    use patinamc_data::{SyncedRegistry, block};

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

    fn flat(stripes: bool) -> Chunk {
        let mut chunk = Chunk::empty();
        for x in 0..16 {
            for z in 0..16 {
                let state = if stripes && x % 2 == 0 {
                    block::STONE
                } else {
                    block::GRASS_BLOCK
                };
                chunk.set_block(x, 63, z, state);
            }
        }
        chunk
    }

    #[derive(Debug, PartialEq)]
    struct Animal<'a> {
        kind: &'a str,
        pos: [f64; 3],
        yaw: f32,
        variant: Option<&'a str>,
    }

    #[test]
    fn plains_herds_keep_vanilla_order_across_retries_and_unregistered_spawns() {
        let mobs = MobRegistry::vanilla();
        let biome = biome_id("minecraft:plains");
        for (seed, stripes, kind, expected) in [
            (
                42,
                false,
                "minecraft:pig",
                [
                    ([22.0, 64.0, -45.0], 302.66537),
                    ([23.0, 64.0, -46.0], 139.73438),
                    ([21.0, 64.0, -45.0], 181.94142),
                    ([22.0, 64.0, -47.0], 168.87027),
                ],
            ),
            // This seed places a donkey between two groups of chickens.
            (
                765,
                true,
                "minecraft:chicken",
                [
                    ([29.0, 64.0, -44.0], 242.71994),
                    ([29.0, 64.0, -45.0], 64.84672),
                    ([31.0, 64.0, -44.0], 257.0854),
                    ([29.0, 64.0, -44.0], 37.867405),
                ],
            ),
        ] {
            let entries = populate(seed, EXAMPLE, &flat(stripes), &mobs, |_| biome);
            let actual = summaries(entries);
            assert_eq!(
                actual
                    .into_iter()
                    .map(|animal| (animal.kind, animal.pos, animal.yaw))
                    .collect::<Vec<_>>(),
                expected.map(|(pos, yaw)| (kind, pos, yaw)),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn original_animals_survive_an_offline_pregen_and_reload() {
        let path =
            std::env::temp_dir().join(format!("patinamc-population-save-{}", Uuid::new_v4()));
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
        let Some(paths) = std::env::var_os("PATINAMC_MOB_TRACE") else {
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
                    synthetic.push((seed, pos, biome, fields.next() == Some("striped"), expected));
                }
            }
        }
        for (seed, pos, biome, stripes, expected) in synthetic {
            let biome = biome_id(&format!(
                "minecraft:{}",
                biome.trim_start_matches("minecraft:")
            ));
            let chunk = flat(stripes);
            let entries = populate(seed, pos, &chunk, &mob_types, |_| biome);
            let actual = summaries(entries);
            check(&format!("flat {seed} {pos:?}"), &expected, &actual);
        }
        let mut generators = HashMap::new();
        for (seed, pos, biome, snapshot, expected) in snapshots {
            let data =
                patinamc_anvil::ChunkData::from_bytes(&std::fs::read(&snapshot).unwrap()).unwrap();
            let chunk =
                super::super::storage::load(data, patinamc_light::Height::OVERWORLD).unwrap();
            let generator = generators
                .entry(seed)
                .or_insert_with(|| patinamc_terrain::Generator::new(seed));
            let corner = [pos.x * 16, TOP, pos.z * 16];
            let entries = populate(seed, pos, &chunk, &mob_types, |at| {
                if at == corner {
                    return biome_id(biome);
                }
                let [x, y, z] = generator.biome_cell(at[0], at[1], at[2]);
                let y = y.clamp(MIN_Y >> 2, TOP >> 2);
                if x >> 2 == pos.x && z >> 2 == pos.z {
                    chunk.biome(
                        (x & 3) as usize,
                        (y - (MIN_Y >> 2)) as usize,
                        (z & 3) as usize,
                    )
                } else {
                    generator.biome_at_quart(x, y, z)
                }
            });
            check(
                &format!("vanilla terrain {seed} {pos:?}"),
                &expected,
                &summaries(entries),
            );
        }
        for (seed, expected) in normal {
            let path = std::env::temp_dir().join(format!("patinamc-population-{}", Uuid::new_v4()));
            let mut world = World::open(&Config {
                world: path.clone(),
                level_type: LevelType::Normal,
                worldgen_threads: 2,
                seed: Some(seed),
                ..Config::default()
            })
            .unwrap();
            let mut positions: Vec<_> = expected.keys().copied().collect();
            positions.sort_unstable_by_key(|pos| (pos.z, pos.x));
            for pos in positions {
                world.chunk(pos);
            }
            let mut actual = HashMap::new();
            while world.waiting_chunks() > 0 {
                world.tick();
                for (pos, read) in world.entity_reads() {
                    actual.insert(pos, summaries(read.unwrap().entries));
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
                })
            })
            .collect()
    }
}
