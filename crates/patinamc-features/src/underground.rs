//! Underground features: monster rooms (dungeons), sculk veins, sculk
//! patches, and amethyst geodes.
//!
//! Matched against `tools/feature-probe` traces for draw order, block reads
//! and final block states.

use std::sync::OnceLock;

use patinamc_data::{
    BlockState,
    block::{
        AIR, CAVE_AIR, CHEST, COBBLESTONE, MOSSY_COBBLESTONE, SCULK, SCULK_CATALYST, SCULK_SENSOR,
        SCULK_SHRIEKER, SCULK_VEIN, SPAWNER, WATER,
    },
};
use patinamc_nbt::{Compound, Tag};
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    feature::Registries,
    provider::StateProvider,
    random::{CarverRandom, FeatureRandom},
    value::IntProvider,
};

fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn shuffle<T>(items: &mut [T], random: &mut FeatureRandom) {
    for i in (1..items.len()).rev() {
        let j = random.below(i as i32 + 1) as usize;
        items.swap(i, j);
    }
}

/// Direction order used by multiface spreading and sculk cursors.
const SPREAD_DIRS: [Direction; 6] = [
    Direction::Up,
    Direction::Down,
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

fn cannot_replace_tag() -> &'static Blocks {
    static TAG: OnceLock<Blocks> = OnceLock::new();
    TAG.get_or_init(|| Blocks::tag("minecraft:features_cannot_replace"))
}

// ---------------------------------------------------------------- MonsterRoom

/// A cobblestone dungeon chamber with a mob spawner and up to two chests.
#[derive(Debug)]
pub struct MonsterRoom;

impl MonsterRoom {
    pub fn place(
        &self,
        random: &mut FeatureRandom,
        [ox, oy, oz]: [i32; 3],
    ) -> bool {
        let hx = random.below(2) + 2;
        let hz = random.below(2) + 2;
        let x0 = -hx - 1;
        let x1 = hx + 1;
        let z0 = -hz - 1;
        let z1 = hz + 1;

        let mut openings = 0;
        for dx in x0..=x1 {
            for dy in -1..=4 {
                for dz in z0..=z1 {
                    let [x, y, z] = [ox + dx, oy + dy, oz + dz];
                    let solid = block::is_solid(level.block(x, y, z));
                    if (dy == -1 || dy == 4) && !solid {
                        return false;
                    }
                    if (dx == x0 || dx == x1 || dz == z0 || dz == z1)
                        && dy == 0
                        && level.block(x, y, z).data().is_air()
                        && level.block(x, y + 1, z).data().is_air()
                    {
                        openings += 1;
                    }
                }
            }
        }
        if !(1..=5).contains(&openings) {
            return false;
        }

        let cannot_replace = cannot_replace_tag();
        for dx in x0..=x1 {
            for dy in (-1..=3).rev() {
                for dz in z0..=z1 {
                    let [x, y, z] = [ox + dx, oy + dy, oz + dz];
                    let cur = level.block(x, y, z);
                    if dx != x0 && dy != -1 && dz != z0 && dx != x1 && dz != z1 {
                        if cur.block() != CHEST.block() && !cannot_replace.contains(cur) {
                            level.set_block(x, y, z, CAVE_AIR);
                        }
                    } else if y >= oy && !block::is_solid(level.block(x, y - 1, z)) {
                        if !cannot_replace.contains(cur) {
                            level.set_block(x, y, z, CAVE_AIR);
                        }
                    } else if block::is_solid(cur) && cur.block() != CHEST.block() {
                        if dy == -1 && random.below(4) != 0 {
                            if !cannot_replace.contains(cur) {
                                level.set_block(x, y, z, MOSSY_COBBLESTONE);
                            }
                        } else if !cannot_replace.contains(cur) {
                            level.set_block(x, y, z, COBBLESTONE);
                        }
                    }
                }
            }
        }

        // Up to two chests placed against a single solid wall inside the room.
        for _ in 0..2 {
            for _ in 0..3 {
                let cx = ox + random.below(hx * 2 + 1) - hx;
                let cz = oz + random.below(hz * 2 + 1) - hz;
                if !level.block(cx, oy, cz).data().is_air() {
                    continue;
                }
                let mut wall = None;
                let mut walls = 0;
                for dir in Direction::HORIZONTAL {
                    let [nx, _, nz] = dir.offset();
                    let neighbour = level.block(cx + nx, oy, cz + nz);
                    if block::is_solid(neighbour) {
                        walls += 1;
                        wall = Some((dir, neighbour));
                    }
                }
                if walls == 1
                    && let Some((dir, neighbour)) = wall
                {
                    let chest = if neighbour.block() == CHEST.block() {
                        CHEST
                    } else {
                        CHEST
                            .with_str("facing", dir.opposite().name())
                            .expect("chest has facing")
                    };
                    if !cannot_replace.contains(level.block(cx, oy, cz)) {
                        level.set_block(cx, oy, cz, chest);
                        let seed = random.next_i64();
                        let mut data =
                            Compound::new().with("LootTable", "minecraft:chests/simple_dungeon");
                        if seed != 0 {
                            data.insert("LootTableSeed", seed);
                        }
                        level.set_block_entity([cx, oy, cz], "minecraft:chest", data);
                    }
                    break;
                }
            }
        }

        if !cannot_replace.contains(level.block(ox, oy, oz)) {
            level.set_block(ox, oy, oz, SPAWNER);
            let mob = [
                "minecraft:skeleton",
                "minecraft:zombie",
                "minecraft:zombie",
                "minecraft:spider",
            ][random.below(4) as usize];
            level.set_block_entity(
                [ox, oy, oz],
                "minecraft:mob_spawner",
                Compound::new()
                    .with("Delay", 20i16)
                    .with("MinSpawnDelay", 200i16)
                    .with("MaxSpawnDelay", 800i16)
                    .with("SpawnCount", 4i16)
                    .with("MaxNearbyEntities", 6i16)
                    .with("RequiredPlayerRange", 16i16)
                    .with("SpawnRange", 4i16)
                    .with("SpawnPotentials", Tag::list(Vec::new()))
                    .with(
                        "SpawnData",
                        Compound::new().with("entity", Compound::new().with("id", mob)),
                    ),
            );
        }
        true
    }
}

// ------------------------------------------------------------------ SculkVein

/// Sculk vein multiface growth, kept private to this module so general
/// `multiface_growth` (such as glow lichen) stays in its own module.
#[derive(Debug)]
pub struct SculkVein {
    search_range: i32,
    chance_of_spreading: f32,
    can_be_placed_on: Blocks,
    valid_dirs: Box<[Direction]>,
}

impl SculkVein {
    pub fn parse(json: &Value) -> Self {
        let on_floor = json["can_place_on_floor"].as_bool().unwrap_or(false);
        let on_ceiling = json["can_place_on_ceiling"].as_bool().unwrap_or(false);
        let on_wall = json["can_place_on_wall"].as_bool().unwrap_or(false);
        let valid_dirs: Vec<Direction> = SPREAD_DIRS
            .into_iter()
            .filter(|d| match d {
                Direction::Up => on_ceiling,
                Direction::Down => on_floor,
                _ => on_wall,
            })
            .collect();
        Self {
            search_range: json["search_range"].as_i64().unwrap_or(10) as i32,
            chance_of_spreading: json["chance_of_spreading"].as_f64().unwrap_or(0.5) as f32,
            can_be_placed_on: Blocks::parse(&json["can_be_placed_on"]),
            valid_dirs: valid_dirs.into_boxed_slice(),
        }
    }

    pub fn place(
        &self,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        if !is_air_or_source_water(level.block(origin[0], origin[1], origin[2])) {
            return false;
        }
        let mut dirs = [Direction::Up; 6];
        let len = self.valid_dirs.len();
        dirs[..len].copy_from_slice(&self.valid_dirs);
        shuffle(&mut dirs[..len], random);

        if self.grow_at(level, random, origin, &dirs[..len]) {
            return true;
        }
        if self.search_range <= 0 {
            return false;
        }
        // Vanilla checks `origin + search_dir` repeatedly without stepping
        // further; checking it once matches the draws and placed blocks.
        for &search_dir in &dirs[..len] {
            let mut sub = [Direction::Up; 6];
            let mut sub_len = 0;
            for &d in &self.valid_dirs {
                if d != search_dir.opposite() {
                    sub[sub_len] = d;
                    sub_len += 1;
                }
            }
            shuffle(&mut sub[..sub_len], random);
            let target = add(origin, search_dir.offset());
            if self.grow_at(level, random, target, &sub[..sub_len]) {
                return true;
            }
        }
        false
    }

    fn grow_at(
        &self,
        random: &mut FeatureRandom,
        pos: [i32; 3],
        dirs: &[Direction],
    ) -> bool {
        let cur = level.block(pos[0], pos[1], pos[2]);
        if !can_host_vein(cur) {
            return false;
        }
        for &dir in dirs {
            let support_pos = add(pos, dir.offset());
            let support = level.block(support_pos[0], support_pos[1], support_pos[2]);
            if !self.can_be_placed_on.contains(support) {
                continue;
            }
            let Some(vein) = sculk_vein_with_face(cur, dir) else {
                return false;
            };
                return false;
            }
            level.set_block(pos[0], pos[1], pos[2], vein);
            level.mark_post_processing(pos[0], pos[1], pos[2]);
            if random.next_f32() < self.chance_of_spreading {
                spread_sculk_vein_once(level, random, pos, dir);
            }
            return true;
        }
        false
    }
}

fn is_air_or_source_water(state: BlockState) -> bool {
    state.data().is_air() || state == WATER
}

fn can_host_vein(state: BlockState) -> bool {
    state.data().is_air() || state == WATER || state.block() == SCULK_VEIN.block()
}

fn sculk_vein_with_face(existing: BlockState, face: Direction) -> Option<BlockState> {
    if existing.block() == SCULK_VEIN.block() {
        if existing.get_str(face.name()) == Some("true") {
            return None;
        }
        existing.with_str(face.name(), "true")
    } else if existing == WATER
        || (existing.data().fluid.is_empty() && existing.data().is_replaceable())
    {
        let waterlogged = if existing == WATER { "true" } else { "false" };
        SCULK_VEIN
            .with_str(face.name(), "true")?
            .with_str("waterlogged", waterlogged)
    } else {
        None
    }
}

    let support_pos = add(pos, face.offset());
    let support = level.block(support_pos[0], support_pos[1], support_pos[2]);
}

    let cur = level.block(pos[0], pos[1], pos[2]);
    if !can_host_vein(cur) || !can_attach_vein(level, pos, face) {
        return false;
    }
    let Some(next) = sculk_vein_with_face(cur, face) else {
        return false;
    };
    level.set_block(pos[0], pos[1], pos[2], next);
    level.mark_post_processing(pos[0], pos[1], pos[2]);
    true
}

/// Spreads one face of a sculk vein to an adjacent face: same block, same
/// plane, or wrapped around a corner.
fn spread_sculk_vein_once(
    random: &mut FeatureRandom,
    pos: [i32; 3],
    attached: Direction,
) -> bool {
    let mut dirs = Direction::ALL;
    shuffle(&mut dirs, random);
    for dir in dirs {
        if dir == attached || dir == attached.opposite() {
            continue;
        }
        // Same block, perpendicular face.
        if try_place_vein_face(level, pos, dir) {
            return true;
        }
        // Same plane, moved one block in `dir`.
        let along = add(pos, dir.offset());
        if try_place_vein_face(level, along, attached) {
            return true;
        }
        // Wrapped around the corner onto the side of the supporting block.
        let corner = add(along, attached.offset());
        if try_place_vein_face(level, corner, dir.opposite()) {
            return true;
        }
    }
    false
}

/// Single-octave 3D normal noise at octave -4, built from a legacy LCG random
/// seeded with the world seed, matching vanilla's geode deformation noise.
struct GeodeNoise {
    first: Gradient3,
    second: Gradient3,
}

impl GeodeNoise {
    fn new(seed: i64) -> Self {
        let mut rng = CarverRandom::new(seed);
        let first_seed = rng.next_i64();
        let second_seed = rng.next_i64();
        // Java `String.hashCode("octave_-4")`.
        let octave_hash = "octave_-4"
            .bytes()
            .fold(0_i32, |h, b| h.wrapping_mul(31).wrapping_add(i32::from(b)));
        let first = Gradient3::new(&mut CarverRandom::new(first_seed ^ i64::from(octave_hash)));
        let second = Gradient3::new(&mut CarverRandom::new(second_seed ^ i64::from(octave_hash)));
        Self { first, second }
    }

    fn sample(&self, x: i32, y: i32, z: i32) -> f64 {
        const FREQ: f64 = 1.0 / 16.0;
        const STRETCH: f64 = 1.018_126_888_217_522_7;
        const VALUE_FACTOR: f32 = (5.0_f64 / 6.0_f64) as f32;
        let (fx, fy, fz) = (f64::from(x), f64::from(y), f64::from(z));
        let a = self
            .first
            .sample(wrap(fx * FREQ), wrap(fy * FREQ), wrap(fz * FREQ));
        let b = self.second.sample(
            wrap(fx * STRETCH * FREQ),
            wrap(fy * STRETCH * FREQ),
            wrap(fz * STRETCH * FREQ),
        );
        f64::from((a + b) * VALUE_FACTOR)
    }
}

fn wrap(v: f64) -> f64 {
    const PERIOD: f64 = 33_554_432.0;
    v - (v / PERIOD + 0.5).floor() * PERIOD
}

struct Gradient3 {
    offset: [f64; 3],
    perm: [u8; 256],
}

const GRADIENTS_3D: [[i8; 3]; 16] = [
    [1, 1, 0],
    [-1, 1, 0],
    [1, -1, 0],
    [-1, -1, 0],
    [1, 0, 1],
    [-1, 0, 1],
    [1, 0, -1],
    [-1, 0, -1],
    [0, 1, 1],
    [0, -1, 1],
    [0, 1, -1],
    [0, -1, -1],
    [1, 1, 0],
    [0, -1, 1],
    [-1, 1, 0],
    [0, -1, -1],
];

impl Gradient3 {
    fn new(rng: &mut CarverRandom) -> Self {
        let offset = [
            rng.next_f64() * 256.0,
            rng.next_f64() * 256.0,
            rng.next_f64() * 256.0,
        ];
        let mut perm: [u8; 256] = std::array::from_fn(|i| i as u8);
        for i in 0..256 {
            let j = i + rng.below(256 - i as i32) as usize;
            perm.swap(i, j);
        }
        Self { offset, perm }
    }

    #[inline]
    fn hash(&self, i: i32) -> i32 {
        i32::from(self.perm[(i & 255) as usize])
    }

    fn sample(&self, x: f64, y: f64, z: f64) -> f32 {
        let (x, y, z) = (x + self.offset[0], y + self.offset[1], z + self.offset[2]);
        let (fx, fy, fz) = (x.floor(), y.floor(), z.floor());
        let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
        let (tx, ty, tz) = ((x - fx) as f32, (y - fy) as f32, (z - fz) as f32);

        let a = self.hash(ix);
        let b = self.hash(ix + 1);
        let aa = self.hash(a + iy);
        let ab = self.hash(a + iy + 1);
        let ba = self.hash(b + iy);
        let bb = self.hash(b + iy + 1);

        let dot = |h: i32, dx: f32, dy: f32, dz: f32| {
            let [gx, gy, gz] = GRADIENTS_3D[(h & 15) as usize];
            f32::from(gx) * dx + f32::from(gy) * dy + f32::from(gz) * dz
        };
        let d000 = dot(self.hash(aa + iz), tx, ty, tz);
        let d100 = dot(self.hash(ba + iz), tx - 1.0, ty, tz);
        let d010 = dot(self.hash(ab + iz), tx, ty - 1.0, tz);
        let d110 = dot(self.hash(bb + iz), tx - 1.0, ty - 1.0, tz);
        let d001 = dot(self.hash(aa + iz + 1), tx, ty, tz - 1.0);
        let d101 = dot(self.hash(ba + iz + 1), tx - 1.0, ty, tz - 1.0);
        let d011 = dot(self.hash(ab + iz + 1), tx, ty - 1.0, tz - 1.0);
        let d111 = dot(self.hash(bb + iz + 1), tx - 1.0, ty - 1.0, tz - 1.0);

        let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        let lerp = |t: f32, a: f32, b: f32| a + t * (b - a);
        let (u, v, w) = (fade(tx), fade(ty), fade(tz));
        lerp(
            w,
            lerp(v, lerp(u, d000, d100), lerp(u, d010, d110)),
            lerp(v, lerp(u, d001, d101), lerp(u, d011, d111)),
        )
    }
}
