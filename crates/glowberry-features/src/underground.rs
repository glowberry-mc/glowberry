//! Underground features: monster rooms (dungeons), sculk veins and amethyst geodes.
//!
//! Matched against `tools/feature-probe` traces for draw order, block reads
//! and final block states.

use std::sync::OnceLock;

use glowberry_data::{
    BlockState,
    block::{
        AIR, CAVE_AIR, CHEST, COBBLESTONE, MOSSY_COBBLESTONE, SCULK, SCULK_CATALYST, SCULK_VEIN,
        SPAWNER, WATER,
    },
    property::WATERLOGGED,
};
use glowberry_nbt::{Compound, Tag};
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    decoration::FeatureWorld,
    feature::Registries,
    provider::StateProvider,
    random::{CarverRandom, FeatureRandom},
    sculk::{is_air_or_source_water, sculk_vein_with_face},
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
        level: &mut impl FeatureWorld,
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
                    } else if !block::is_solid(level.block(x, y - 1, z)) {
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
        level: &mut impl FeatureWorld,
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
        level: &mut impl FeatureWorld,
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
            if !block::supports_on(support, dir.opposite()) {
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

fn can_host_vein(state: BlockState) -> bool {
    state.data().is_air() || state == WATER || state.block() == SCULK_VEIN.block()
}

fn can_attach_vein(level: &impl FeatureWorld, pos: [i32; 3], face: Direction) -> bool {
    let support_pos = add(pos, face.offset());
    let support = level.block(support_pos[0], support_pos[1], support_pos[2]);
    // Spreading can leave the initial rock palette, but still skips
    // sculk and catalysts. Another direction may wrap around the corner.
    support.block() != SCULK.block()
        && support.block() != SCULK_CATALYST.block()
        && block::supports_on(support, face.opposite())
}

fn try_place_vein_face(level: &mut impl FeatureWorld, pos: [i32; 3], face: Direction) -> bool {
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
    level: &mut impl FeatureWorld,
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

// ---------------------------------------------------------------------- Geode

/// An amethyst geode: layered shells of smooth basalt, calcite and amethyst
/// around a hollow core, with an optional crack and amethyst buds/clusters.
#[derive(Debug)]
pub struct Geode {
    filling: StateProvider,
    inner_layer: StateProvider,
    alternate_inner_layer: StateProvider,
    middle_layer: StateProvider,
    outer_layer: StateProvider,
    inner_placements: Box<[BlockState]>,
    cannot_replace: Blocks,
    invalid_blocks: Blocks,
    filling_size: f64,
    inner_size: f64,
    middle_size: f64,
    outer_size: f64,
    generate_crack_chance: f64,
    base_crack_size: f64,
    crack_point_offset: i32,
    use_potential_placements_chance: f64,
    use_alternate_layer0_chance: f64,
    placements_require_layer0_alternate: bool,
    outer_wall_distance: IntProvider,
    distribution_points: IntProvider,
    point_offset: IntProvider,
    min_gen_offset: i32,
    max_gen_offset: i32,
    noise_multiplier: f64,
    invalid_blocks_threshold: i32,
}

impl Geode {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let blocks = &json["blocks"];
        let layers = json.get("layers");
        let crack = json.get("crack");
        let f64_or = |obj: Option<&Value>, key: &str, default: f64| {
            obj.and_then(|o| o.get(key))
                .and_then(Value::as_f64)
                .unwrap_or(default)
        };
        let i32_or = |obj: Option<&Value>, key: &str, default: i32| {
            obj.and_then(|o| o.get(key))
                .and_then(Value::as_i64)
                .map_or(default, |v| v as i32)
        };
        Self {
            filling: registries.provider(&blocks["filling_provider"]),
            inner_layer: registries.provider(&blocks["inner_layer_provider"]),
            alternate_inner_layer: registries.provider(&blocks["alternate_inner_layer_provider"]),
            middle_layer: registries.provider(&blocks["middle_layer_provider"]),
            outer_layer: registries.provider(&blocks["outer_layer_provider"]),
            inner_placements: blocks["inner_placements"]
                .as_array()
                .expect("geode inner_placements")
                .iter()
                .map(block::state)
                .collect(),
            cannot_replace: Blocks::parse(&blocks["cannot_replace"]),
            invalid_blocks: Blocks::parse(&blocks["invalid_blocks"]),
            filling_size: f64_or(layers, "filling", 1.7),
            inner_size: f64_or(layers, "inner_layer", 2.2),
            middle_size: f64_or(layers, "middle_layer", 3.2),
            outer_size: f64_or(layers, "outer_layer", 4.2),
            generate_crack_chance: f64_or(crack, "generate_crack_chance", 1.0),
            base_crack_size: f64_or(crack, "base_crack_size", 2.0),
            crack_point_offset: i32_or(crack, "crack_point_offset", 2),
            use_potential_placements_chance: json
                .get("use_potential_placements_chance")
                .and_then(Value::as_f64)
                .unwrap_or(0.35),
            use_alternate_layer0_chance: json
                .get("use_alternate_layer0_chance")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            placements_require_layer0_alternate: json
                .get("placements_require_layer0_alternate")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            outer_wall_distance: json
                .get("outer_wall_distance")
                .map(IntProvider::parse)
                .unwrap_or(IntProvider::Uniform(4, 5)),
            distribution_points: json
                .get("distribution_points")
                .map(IntProvider::parse)
                .unwrap_or(IntProvider::Uniform(3, 4)),
            point_offset: json
                .get("point_offset")
                .map(IntProvider::parse)
                .unwrap_or(IntProvider::Uniform(1, 2)),
            min_gen_offset: json
                .get("min_gen_offset")
                .and_then(Value::as_i64)
                .unwrap_or(-16) as i32,
            max_gen_offset: json
                .get("max_gen_offset")
                .and_then(Value::as_i64)
                .unwrap_or(16) as i32,
            noise_multiplier: json
                .get("noise_multiplier")
                .and_then(Value::as_f64)
                .unwrap_or(0.05),
            invalid_blocks_threshold: json
                .get("invalid_blocks_threshold")
                .and_then(Value::as_i64)
                .expect("invalid_blocks_threshold") as i32,
        }
    }

    pub fn place<const PRUNE: bool>(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        let centre_count = self.distribution_points.sample(random);
        let fissure_jitter = random.next_f64();
        let has_fissure = f64::from(random.next_f32()) < self.generate_crack_chance;

        // Layer radii scale upward with the ratio of focal points to the
        // configured maximum wall distance, keeping larger geodes proportional.
        let radius_boost = f64::from(centre_count) / f64::from(self.outer_wall_distance.max());
        let cavity_limit = inv_sqrt(self.filling_size);
        let inner_limit = inv_sqrt(self.inner_size + radius_boost);
        let middle_limit = inv_sqrt(self.middle_size + radius_boost);
        let outer_limit = inv_sqrt(self.outer_size + radius_boost);
        let fissure_boost = if centre_count >= 4 { radius_boost } else { 0.0 };
        let fissure_limit = inv_sqrt(self.base_crack_size + fissure_jitter / 2.0 + fissure_boost);

        let mut centres = Vec::with_capacity(centre_count.max(0) as usize);
        let mut rejected_centres = 0;
        for _ in 0..centre_count {
            let pt = [
                origin[0] + self.outer_wall_distance.sample(random),
                origin[1] + self.outer_wall_distance.sample(random),
                origin[2] + self.outer_wall_distance.sample(random),
            ];
            let current = level.block(pt[0], pt[1], pt[2]);
            if current.data().is_air() || self.invalid_blocks.contains(current) {
                rejected_centres += 1;
                if rejected_centres > self.invalid_blocks_threshold {
                    return false;
                }
            }
            let spread = self.point_offset.sample(random);
            centres.push((pt, spread));
        }

        let fissure_points = has_fissure.then(|| {
            let span = centre_count * 2 + 1;
            let (fx, fz) = match random.below(4) {
                0 => (span, 0),
                1 => (0, span),
                2 => (span, span),
                _ => (0, 0),
            };
            [
                [origin[0] + fx, origin[1] + 1, origin[2] + fz],
                [origin[0] + fx, origin[1] + 5, origin[2] + fz],
                [origin[0] + fx, origin[1] + 7, origin[2] + fz],
            ]
        });

        let noise = GeodeNoise::new(level.seed());
        let mut crystal_hosts = Vec::new();
        let lo = self.min_gen_offset.min(self.max_gen_offset);
        let hi = self.min_gen_offset.max(self.max_gen_offset);
        // Each 3D Perlin `Gradient3::sample` is bounded by ~1.037 (< 1.05), so
        // `GeodeNoise::sample` is bounded by `2.0 * 1.05 * (5/6) = 1.75`.
        // Skip the two-pass check when even the farthest corner of `[lo..=hi]^3`
        // could reach `outer_limit` under that bound.
        let max_bump_total = 1.75 * self.noise_multiplier.abs() * (centres.len() as f64) + 1.0e-9;
        let can_prune = PRUNE && centres.len() <= 8 && {
            let min_corner_field: f64 = centres
                .iter()
                .map(|&(centre, spread)| {
                    let mut d2 = f64::from(spread);
                    for axis in 0..3 {
                        let a = f64::from(origin[axis] + lo - centre[axis]).abs();
                        let b = f64::from(origin[axis] + hi - centre[axis]).abs();
                        let m = a.max(b);
                        d2 += m * m;
                    }
                    inv_sqrt(d2)
                })
                .sum();
            min_corner_field + max_bump_total < outer_limit
        };
        let mut terms = [0.0f64; 8];
        let mut dy_dz_sq = [0.0f64; 8];
        let use_stack = PRUNE && centres.len() <= 8;

        for dz in lo..=hi {
            let wz = origin[2] + dz;
            for dy in lo..=hi {
                let wy = origin[1] + dy;
                let mut noise_row = noise.row(wy, wz);
                if use_stack {
                    for (slot, &(centre, spread)) in dy_dz_sq.iter_mut().zip(&centres) {
                        let dy_c = f64::from(wy - centre[1]);
                        let dz_c = f64::from(wz - centre[2]);
                        *slot = dy_c * dy_c + dz_c * dz_c + f64::from(spread);
                    }
                }
                for dx in lo..=hi {
                    let wx = origin[0] + dx;
                    let pos = [wx, wy, wz];
                    let (bump, shell_field) = if can_prune {
                        let mut base_field = 0.0;
                        for (i, &(centre, _)) in centres.iter().enumerate() {
                            let dx_c = f64::from(wx - centre[0]);
                            let term = inv_sqrt(dx_c * dx_c + dy_dz_sq[i]);
                            terms[i] = term;
                            base_field += term;
                        }
                        if base_field + max_bump_total < outer_limit {
                            continue;
                        }
                        let bump = noise_row.sample_x(wx) * self.noise_multiplier;
                        let mut shell_field = 0.0;
                        for &term in &terms[..centres.len()] {
                            shell_field += term + bump;
                        }
                        (bump, shell_field)
                    } else if use_stack {
                        let bump = noise_row.sample_x(wx) * self.noise_multiplier;
                        let mut shell_field = 0.0;
                        for (i, &(centre, _)) in centres.iter().enumerate() {
                            let dx_c = f64::from(wx - centre[0]);
                            shell_field += inv_sqrt(dx_c * dx_c + dy_dz_sq[i]) + bump;
                        }
                        (bump, shell_field)
                    } else {
                        let bump = noise_row.sample_x(wx) * self.noise_multiplier;
                        let mut shell_field = 0.0;
                        for &(centre, spread) in &centres {
                            shell_field +=
                                inv_sqrt(dist_sq(pos, centre) + f64::from(spread)) + bump;
                        }
                        (bump, shell_field)
                    };
                    if shell_field < outer_limit {
                        continue;
                    }

                    let mut fissure_field = 0.0;
                    if let Some(ref fpts) = fissure_points {
                        let offset = f64::from(self.crack_point_offset);
                        for &fp in fpts {
                            fissure_field += inv_sqrt(dist_sq(pos, fp) + offset) + bump;
                        }
                    }

                    if has_fissure && fissure_field >= fissure_limit && shell_field < cavity_limit {
                        self.write_replaceable(level, pos, AIR);
                        for dir in Direction::ALL {
                            let nb = add(pos, dir.offset());
                            let fluid = level.block(nb[0], nb[1], nb[2]).data().fluid;
                            if !fluid.is_empty() {
                                level.schedule_fluid_tick(nb[0], nb[1], nb[2], fluid.kind());
                            }
                        }
                    } else if shell_field >= cavity_limit {
                        if let Some(state) = self.filling.pick(level, random, pos) {
                            self.write_replaceable(level, pos, state);
                        }
                    } else if shell_field >= inner_limit {
                        let use_alt =
                            f64::from(random.next_f32()) < self.use_alternate_layer0_chance;
                        let chosen = if use_alt {
                            self.alternate_inner_layer.pick(level, random, pos)
                        } else {
                            self.inner_layer.pick(level, random, pos)
                        };
                        if let Some(state) = chosen {
                            self.write_replaceable(level, pos, state);
                        }
                        if (!self.placements_require_layer0_alternate || use_alt)
                            && f64::from(random.next_f32()) < self.use_potential_placements_chance
                        {
                            crystal_hosts.push(pos);
                        }
                    } else if shell_field >= middle_limit {
                        if let Some(state) = self.middle_layer.pick(level, random, pos) {
                            self.write_replaceable(level, pos, state);
                        }
                    } else if let Some(state) = self.outer_layer.pick(level, random, pos) {
                        self.write_replaceable(level, pos, state);
                    }
                }
            }
        }

        if !self.inner_placements.is_empty() {
            for host in crystal_hosts {
                let template = self.inner_placements
                    [random.below(self.inner_placements.len() as i32) as usize];
                for dir in Direction::ALL {
                    let target = add(host, dir.offset());
                    let existing = level.block(target[0], target[1], target[2]);
                    // Falling water is full enough for a bud, but only a source waterlogs it.
                    let full_water =
                        existing.block() == WATER.block() && existing.data().fluid.amount() == 8;
                    if !existing.data().is_air() && !full_water {
                        continue;
                    }
                    let mut crystal = template.with_str("facing", dir.name()).unwrap_or(template);
                    crystal = crystal
                        .with(WATERLOGGED, existing == WATER)
                        .unwrap_or(crystal);
                    self.write_replaceable(level, target, crystal);
                    break;
                }
            }
        }

        true
    }

    fn write_replaceable(
        &self,
        level: &mut impl FeatureWorld,
        [x, y, z]: [i32; 3],
        state: BlockState,
    ) {
        if !self.cannot_replace.contains(level.block(x, y, z)) {
            level.set_block(x, y, z, state);
        }
    }
}

fn dist_sq(a: [i32; 3], b: [i32; 3]) -> f64 {
    let dx = f64::from(a[0] - b[0]);
    let dy = f64::from(a[1] - b[1]);
    let dz = f64::from(a[2] - b[2]);
    dx * dx + dy * dy + dz * dz
}

fn inv_sqrt(v: f64) -> f64 {
    1.0 / v.sqrt()
}

/// Paired 3D gradient noise at a single octave (-4), built from a legacy LCG random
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

    const FREQ: f64 = 1.0 / 16.0;
    const STRETCH: f64 = 1.018_126_888_217_522_7;
    const VALUE_FACTOR: f32 = (5.0_f64 / 6.0_f64) as f32;

    fn row(&self, y: i32, z: i32) -> GeodeNoiseRow<'_> {
        let (fy, fz) = (f64::from(y), f64::from(z));
        GeodeNoiseRow {
            first: self.first.row(wrap(fy * Self::FREQ), wrap(fz * Self::FREQ)),
            second: self.second.row(
                wrap(fy * Self::STRETCH * Self::FREQ),
                wrap(fz * Self::STRETCH * Self::FREQ),
            ),
        }
    }

    #[cfg(test)]
    fn sample(&self, x: i32, y: i32, z: i32) -> f64 {
        let (fx, fy, fz) = (f64::from(x), f64::from(y), f64::from(z));
        let a = self.first.sample(
            wrap(fx * Self::FREQ),
            wrap(fy * Self::FREQ),
            wrap(fz * Self::FREQ),
        );
        let b = self.second.sample(
            wrap(fx * Self::STRETCH * Self::FREQ),
            wrap(fy * Self::STRETCH * Self::FREQ),
            wrap(fz * Self::STRETCH * Self::FREQ),
        );
        f64::from((a + b) * Self::VALUE_FACTOR)
    }
}

/// Row-hoisted [`GeodeNoise`] evaluator for fixed `(y, z)` and varying `x`.
struct GeodeNoiseRow<'a> {
    first: Gradient3Row<'a>,
    second: Gradient3Row<'a>,
}

impl GeodeNoiseRow<'_> {
    #[inline]
    fn sample_x(&mut self, x: i32) -> f64 {
        let fx = f64::from(x);
        let a = self.first.sample_x(wrap(fx * GeodeNoise::FREQ));
        let b = self
            .second
            .sample_x(wrap(fx * GeodeNoise::STRETCH * GeodeNoise::FREQ));
        f64::from((a + b) * GeodeNoise::VALUE_FACTOR)
    }
}

#[inline]
fn wrap(v: f64) -> f64 {
    const PERIOD: f64 = 33_554_432.0;
    const HALF: f64 = PERIOD * 0.5;
    if (-HALF..HALF).contains(&v) {
        return v;
    }
    v - (v / PERIOD + 0.5).floor() * PERIOD
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

struct Gradient3 {
    offset: [f64; 3],
    perm: [u8; 256],
}

/// Row-hoisted [`Gradient3`] evaluator caching `y`/`z` hashes, fades and
/// per-cell `(gx, gy*dy, gz*dz)` across consecutive `x` inside each 16-block cell.
struct Gradient3Row<'a> {
    grad: &'a Gradient3,
    iy: i32,
    iz: i32,
    ty: f32,
    tz: f32,
    v: f32,
    w: f32,
    cell_ix: i32,
    gx: [f32; 8],
    gy_dy: [f32; 8],
    gz_dz: [f32; 8],
}

impl Gradient3Row<'_> {
    #[inline]
    fn sample_x(&mut self, x: f64) -> f32 {
        let x = x + self.grad.offset[0];
        let fx = x.floor();
        let ix = fx as i32;
        let tx = (x - fx) as f32;
        if ix != self.cell_ix {
            self.load_cell(ix);
        }
        let tx1 = tx - 1.0;
        let d000 = self.gx[0] * tx + self.gy_dy[0] + self.gz_dz[0];
        let d100 = self.gx[1] * tx1 + self.gy_dy[1] + self.gz_dz[1];
        let d010 = self.gx[2] * tx + self.gy_dy[2] + self.gz_dz[2];
        let d110 = self.gx[3] * tx1 + self.gy_dy[3] + self.gz_dz[3];
        let d001 = self.gx[4] * tx + self.gy_dy[4] + self.gz_dz[4];
        let d101 = self.gx[5] * tx1 + self.gy_dy[5] + self.gz_dz[5];
        let d011 = self.gx[6] * tx + self.gy_dy[6] + self.gz_dz[6];
        let d111 = self.gx[7] * tx1 + self.gy_dy[7] + self.gz_dz[7];
        let u = fade(tx);
        lerp(
            self.w,
            lerp(self.v, lerp(u, d000, d100), lerp(u, d010, d110)),
            lerp(self.v, lerp(u, d001, d101), lerp(u, d011, d111)),
        )
    }

    #[cold]
    fn load_cell(&mut self, ix: i32) {
        self.cell_ix = ix;
        let a = self.grad.hash(ix);
        let b = self.grad.hash(ix + 1);
        let aa = self.grad.hash(a + self.iy);
        let ab = self.grad.hash(a + self.iy + 1);
        let ba = self.grad.hash(b + self.iy);
        let bb = self.grad.hash(b + self.iy + 1);
        let hashes = [
            self.grad.hash(aa + self.iz),
            self.grad.hash(ba + self.iz),
            self.grad.hash(ab + self.iz),
            self.grad.hash(bb + self.iz),
            self.grad.hash(aa + self.iz + 1),
            self.grad.hash(ba + self.iz + 1),
            self.grad.hash(ab + self.iz + 1),
            self.grad.hash(bb + self.iz + 1),
        ];
        let ty = self.ty;
        let ty1 = ty - 1.0;
        let tz = self.tz;
        let tz1 = tz - 1.0;
        let dys = [ty, ty, ty1, ty1, ty, ty, ty1, ty1];
        let dzs = [tz, tz, tz, tz, tz1, tz1, tz1, tz1];
        for i in 0..8 {
            let [gx, gy, gz] = GRADIENTS_3D[(hashes[i] & 15) as usize];
            self.gx[i] = f32::from(gx);
            self.gy_dy[i] = f32::from(gy) * dys[i];
            self.gz_dz[i] = f32::from(gz) * dzs[i];
        }
    }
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

    fn row(&self, y: f64, z: f64) -> Gradient3Row<'_> {
        let (y, z) = (y + self.offset[1], z + self.offset[2]);
        let (fy, fz) = (y.floor(), z.floor());
        let (iy, iz) = (fy as i32, fz as i32);
        let (ty, tz) = ((y - fy) as f32, (z - fz) as f32);
        Gradient3Row {
            grad: self,
            iy,
            iz,
            ty,
            tz,
            v: fade(ty),
            w: fade(tz),
            cell_ix: i32::MIN,
            gx: [0.0; 8],
            gy_dy: [0.0; 8],
            gz_dz: [0.0; 8],
        }
    }

    #[cfg(test)]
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

        let (u, v, w) = (fade(tx), fade(ty), fade(tz));
        lerp(
            w,
            lerp(v, lerp(u, d000, d100), lerp(u, d010, d110)),
            lerp(v, lerp(u, d001, d101), lerp(u, d011, d111)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geode_noise_row_matches_point_sample_bit_for_bit() {
        let noise = GeodeNoise::new(42);
        for &origin in &[
            [0, 0, 0],
            [-5000, -40, 12345],
            [536_870_900, 10, -536_870_900],
        ] {
            for dz in -16..=16 {
                for dy in (-16..=16).step_by(5) {
                    let mut row = noise.row(origin[1] + dy, origin[2] + dz);
                    for dx in -16..=16 {
                        let got = row.sample_x(origin[0] + dx);
                        let expected = noise.sample(origin[0] + dx, origin[1] + dy, origin[2] + dz);
                        assert_eq!(got.to_bits(), expected.to_bits());
                        assert!(got.abs() <= 1.75, "geode noise exceeded bound: {got}");
                    }
                }
            }
        }
    }
}
