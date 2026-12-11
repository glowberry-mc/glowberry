use glowberry_data::{
    BlockState,
    block::{LAVA, WATER},
    tags,
};
use serde_json::Value;

use crate::{
    block::{Blocks, Direction, is_water, state},
    decoration::{FeatureWorld, Heightmap},
    random::FeatureRandom,
    value::{FloatProvider, IntProvider},
};

use super::{add, get, in_world, integer, number, set};

#[derive(Debug)]
struct Stone {
    base: BlockState,
    pointed: BlockState,
    replaceable: Blocks,
}

impl Stone {
    fn parse(json: &Value) -> Self {
        Self {
            base: state(&json["base_block"]),
            pointed: state(&json["pointed_block"]),
            replaceable: Blocks::parse(&json["replaceable_blocks"]),
        }
    }

    fn base_at(&self, level: &mut impl FeatureWorld, pos: [i32; 3]) -> bool {
        if self.replaceable.contains(get(level, pos)) {
            set(level, pos, self.base);
            return true;
        }
        false
    }

    fn can_anchor(&self, level: &impl FeatureWorld, pos: [i32; 3]) -> bool {
        let anchor = get(level, pos);
        anchor.block() == self.base.block() || self.replaceable.contains(anchor)
    }

    fn spike(
        &self,
        level: &mut impl FeatureWorld,
        anchor: [i32; 3],
        direction: Direction,
        length: i32,
        merge: bool,
        attach: bool,
    ) {
        if !self.can_anchor(level, anchor) {
            return;
        }
        let step = direction.offset();
        let mut pos = anchor;
        for i in 0..length {
            pos = add(pos, step);
            let thickness = match length - i {
                1 if merge => "tip_merge",
                1 => "tip",
                2 => "frustum",
                _ if i == 0 => "base",
                _ => "middle",
            };
            let water = if is_water(get(level, pos)) {
                "true"
            } else {
                "false"
            };
            let state = self
                .pointed
                .with_str("vertical_direction", direction.name())
                .and_then(|state| state.with_str("thickness", thickness))
                .and_then(|state| state.with_str("waterlogged", water))
                .unwrap();
            // Icicles mark the block touching their anchor.
            let state = if attach {
                state
                    .with_str("attached", if i == 0 { "true" } else { "false" })
                    .unwrap()
            } else {
                state
            };
            set(level, pos, state);
        }
    }
}

#[derive(Debug)]
pub struct Point {
    stone: Stone,
    taller: f32,
    surround: [f32; 3],
}

impl Point {
    pub fn parse(json: &Value) -> Self {
        let chance = |field: &str, default| json[field].as_f64().map_or(default, |v| v as f32);
        Self {
            stone: Stone::parse(json),
            taller: chance("chance_of_taller_speleothem", 0.2),
            surround: [
                chance("chance_of_directional_spread", 0.7),
                chance("chance_of_spread_radius2", 0.5),
                chance("chance_of_spread_radius3", 0.5),
            ],
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
    ) -> bool {
        let below = add(pos, Direction::Down.offset());
        let above = add(pos, Direction::Up.offset());
        let direction = match (
            self.stone.can_anchor(level, below),
            self.stone.can_anchor(level, above),
        ) {
            (true, false) => Direction::Up,
            (false, true) => Direction::Down,
            (true, true) if random.next_bool() => Direction::Down,
            (true, true) => Direction::Up,
            _ => return false,
        };
        let anchor = add(pos, direction.opposite().offset());
        self.stone.base_at(level, anchor);
        for side in Direction::HORIZONTAL {
            if random.next_f32() >= self.surround[0] {
                continue;
            }
            let mut next = add(anchor, side.offset());
            self.stone.base_at(level, next);
            for chance in &self.surround[1..] {
                if random.next_f32() >= *chance {
                    break;
                }
                next = add(next, Direction::ALL[random.below(6) as usize].offset());
                self.stone.base_at(level, next);
            }
        }
        let length = if random.next_f32() < self.taller
            && hollow(get(level, add(pos, direction.offset())))
        {
            2
        } else {
            1
        };
        self.stone
            .spike(level, anchor, direction, length, false, false);
        true
    }
}

#[derive(Debug)]
pub struct Cluster {
    stone: Stone,
    reach: i32,
    height: IntProvider,
    layer: IntProvider,
    radius: IntProvider,
    wetness: FloatProvider,
    density: FloatProvider,
    height_deviation: i32,
    height_bias_distance: i32,
    edge_distance: i32,
    edge_chance: f32,
    height_difference: i32,
    ceiling_only: bool,
    attach: bool,
    /// Whether a column may start in water. Icicles only start in air.
    water: bool,
}

#[derive(Clone, Copy)]
struct ClusterSample {
    height: i32,
    wetness: f32,
    density: f32,
}

impl Cluster {
    pub fn parse(json: &Value) -> Self {
        let options = &json["placement_options"];
        Self {
            stone: Stone::parse(json),
            reach: integer(json, "floor_to_ceiling_search_range"),
            height: IntProvider::parse(&json["height"]),
            layer: IntProvider::parse(&json["speleothem_block_layer_thickness"]),
            radius: IntProvider::parse(&json["radius"]),
            wetness: FloatProvider::parse(&json["wetness"]),
            density: FloatProvider::parse(&json["density"]),
            height_deviation: integer(json, "height_deviation"),
            height_bias_distance: integer(json, "max_distance_from_center_affecting_height_bias"),
            edge_distance: integer(
                json,
                "max_distance_from_edge_affecting_chance_of_speleothem",
            ),
            edge_chance: number(json, "chance_of_speleothem_at_max_distance_from_center"),
            height_difference: integer(json, "max_stalagmite_stalactite_height_diff"),
            ceiling_only: match options["placement_mode"].as_str() {
                None => false,
                Some("ceiling_only") => true,
                Some(other) => panic!("unknown speleothem placement mode {other}"),
            },
            water: options["allow_water_placement"].as_bool().unwrap_or(true),
            attach: match options["base_block_transformer"].as_str() {
                None => false,
                Some("set_attached") => true,
                Some(other) => panic!("unknown speleothem base transformer {other}"),
            },
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
    ) -> bool {
        // The origin may be water even where the columns may not.
        if !hollow(get(level, pos)) {
            return false;
        }
        let sample = ClusterSample {
            height: self.height.sample(random),
            wetness: self.wetness.sample(random),
            density: self.density.sample(random),
        };
        let rx = self.radius.sample(random);
        let rz = self.radius.sample(random);
        for dx in -rx..=rx {
            for dz in -rz..=rz {
                let edge = (rx - dx.abs()).min(rz - dz.abs());
                let interior = (edge as f32 / self.edge_distance as f32).min(1.0);
                let chance = self.edge_chance + (1.0 - self.edge_chance) * interior;
                let bias = (1.0 - (dx.abs() + dz.abs()) as f32 / self.height_bias_distance as f32)
                    .max(0.0);
                self.column(level, random, add(pos, [dx, 0, dz]), sample, chance, bias);
            }
        }
        true
    }

    fn column(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
        ClusterSample {
            height,
            density,
            wetness,
        }: ClusterSample,
        chance: f32,
        bias: f32,
    ) {
        if !self.open(get(level, pos)) {
            return;
        }
        let ceiling = self.anchor(level, pos, Direction::Up);
        let mut floor = self.anchor(level, pos, Direction::Down);
        // A ceiling-only cluster gives up on a column without a ceiling
        // before drawing anything for it.
        if ceiling.is_none() && (floor.is_none() || self.ceiling_only) {
            return;
        }
        if random.next_f32() < wetness
            && let Some(at) = floor
            && self.can_pool(level, at)
        {
            set(level, at, WATER);
            floor = Some(add(at, [0, -1, 0]));
        }
        let (gap, max) = match (ceiling, floor) {
            // Size each spike using the distance between its anchors, then
            // shorten the pair if it occupies more blocks than fit between them.
            // Nothing grows up to meet a ceiling-only spike, so the open
            // gap bounds it.
            (Some(top), Some(bottom)) if self.ceiling_only => {
                let gap = top[1] - bottom[1] - 1;
                (gap, height.min(gap))
            }
            (Some(top), Some(bottom)) => {
                let distance = top[1] - bottom[1];
                (distance - 1, height.min(distance))
            }
            _ => (height, height),
        };
        let bias = bias * (max as f32 / 2.0);
        let mut upper = 0;
        if random.next_f64() < f64::from(chance)
            && let Some(at) = ceiling
            && get(level, at).block() != LAVA.block()
        {
            self.layer(level, random, at, Direction::Up);
            upper = self.height(random, max, density, bias);
        }
        let mut lower = 0;
        // A ceiling-only cluster still draws the floor's chance.
        if random.next_f64() < f64::from(chance)
            && !self.ceiling_only
            && let Some(at) = floor
            && get(level, at).block() != LAVA.block()
        {
            self.layer(level, random, at, Direction::Down);
            lower = if ceiling.is_some() {
                (upper + random.between(-self.height_difference, self.height_difference)).max(0)
            } else {
                self.height(random, max, density, bias)
            };
        }
        if self.ceiling_only
            && let Some(at) = ceiling
        {
            // The spike stops short of anything in its way, water included.
            upper = (1..=upper)
                .find(|&i| !self.open(get(level, add(at, [0, -i, 0]))))
                .map_or(upper, |i| i - 1);
        } else if upper + lower > gap && ceiling.is_some() && floor.is_some() {
            let smaller = (gap - upper).max(0);
            let bigger = lower.min(gap);
            lower = random.between(smaller, bigger);
            upper = gap - lower;
        }
        let merged = random.next_bool() && upper > 0 && lower > 0 && upper + lower == gap;
        if let Some(at) = ceiling {
            self.stone
                .spike(level, at, Direction::Down, upper, merged, self.attach);
        }
        if let Some(at) = floor {
            self.stone
                .spike(level, at, Direction::Up, lower, merged, self.attach);
        }
    }

    /// The first block in `direction` that isn't open, unless that is water
    /// a cluster can't grow in.
    fn anchor(
        &self,
        level: &impl FeatureWorld,
        pos: [i32; 3],
        direction: Direction,
    ) -> Option<[i32; 3]> {
        let at = scan_until(level, pos, direction, self.reach, |state| self.open(state))?;
        (!hollow(get(level, at))).then_some(at)
    }

    fn open(&self, state: BlockState) -> bool {
        if self.water {
            hollow(state)
        } else {
            state.data().is_air()
        }
    }

    fn height(&self, random: &mut FeatureRandom, max: i32, density: f32, bias: f32) -> i32 {
        if random.next_f32() > density {
            return 0;
        }
        (bias + random.next_gaussian() as f32 * self.height_deviation as f32).clamp(0.0, max as f32)
            as i32
    }

    fn layer(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        mut pos: [i32; 3],
        direction: Direction,
    ) {
        for _ in 0..self.layer.sample(random) {
            if !self.stone.base_at(level, pos) {
                break;
            }
            pos = add(pos, direction.offset());
        }
    }

    fn can_pool(&self, level: &impl FeatureWorld, pos: [i32; 3]) -> bool {
        let floor = get(level, pos).block();
        let fill = |at| {
            let state = get(level, at);
            state.block() != self.stone.base.block()
                && (is_water(state) || self.stone.replaceable.contains(state))
        };
        // The floor can be an ore or lava. The enclosing blocks need the configured rock or water.
        floor != self.stone.base.block()
            && floor != self.stone.pointed.block()
            && !is_water(get(level, add(pos, [0, 1, 0])))
            && Direction::HORIZONTAL
                .into_iter()
                .chain([Direction::Down])
                .all(|direction| fill(add(pos, direction.offset())))
    }
}

fn hollow(block: BlockState) -> bool {
    block.data().is_air() || block.block() == WATER.block()
}

fn scan(
    level: &impl FeatureWorld,
    pos: [i32; 3],
    direction: Direction,
    reach: i32,
) -> Option<[i32; 3]> {
    scan_until(level, pos, direction, reach, hollow)
}

/// The first position within `reach` that isn't `open`.
fn scan_until(
    level: &impl FeatureWorld,
    mut pos: [i32; 3],
    direction: Direction,
    reach: i32,
    open: impl Fn(BlockState) -> bool,
) -> Option<[i32; 3]> {
    for _ in 0..reach {
        let state = get(level, pos);
        if !open(state) {
            return Some(pos);
        }
        pos = add(pos, direction.offset());
    }
    None
}

#[derive(Debug)]
pub struct Large {
    base: BlockState,
    radius: IntProvider,
    upper_bluntness: FloatProvider,
    lower_bluntness: FloatProvider,
    scale: FloatProvider,
    wind: FloatProvider,
    radius_ratio: f32,
    wind_radius: i32,
    wind_bluntness: f32,
    replaceable: Blocks,
    reach: i32,
}

impl Large {
    pub fn parse(json: &Value) -> Self {
        Self {
            base: state(&json["base_block"]),
            radius: IntProvider::parse(&json["column_radius"]),
            upper_bluntness: FloatProvider::parse(&json["stalactite_bluntness"]),
            lower_bluntness: FloatProvider::parse(&json["stalagmite_bluntness"]),
            scale: FloatProvider::parse(&json["height_scale"]),
            wind: FloatProvider::parse(&json["wind_speed"]),
            radius_ratio: number(json, "max_column_radius_to_cave_height_ratio"),
            wind_radius: integer(json, "min_radius_for_wind"),
            wind_bluntness: number(json, "min_bluntness_for_wind"),
            replaceable: Blocks::parse(&json["replaceable_blocks"]),
            reach: json["floor_to_ceiling_search_range"].as_i64().unwrap_or(30) as i32,
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
    ) -> bool {
        if !hollow(get(level, pos)) {
            return false;
        }
        let (Some(top), Some(bottom)) = (
            scan(level, pos, Direction::Up, self.reach),
            scan(level, pos, Direction::Down, self.reach),
        ) else {
            return false;
        };
        // Lava doesn't stop it here: the formation on that side finds the
        // lava when it looks for a foundation and gives up alone.
        if [top, bottom].into_iter().any(|at| {
            let state = get(level, at);
            !self.replaceable.contains(state)
                && state.block() != self.base.block()
                && state.block() != LAVA.block()
        }) {
            return false;
        }
        let gap = top[1] - bottom[1] - 1;
        if gap < 4 {
            return false;
        }
        let min = self.radius.min();
        let max = ((gap as f32 * self.radius_ratio) as i32).clamp(min, self.radius.max());
        let radius = random.between(min, max);
        let upper = Formation {
            anchor: add(top, [0, -1, 0]),
            radius,
            bluntness: self.upper_bluntness.sample(random),
            scale: self.scale.sample(random),
            growth: -1,
        };
        let lower = Formation {
            anchor: add(bottom, [0, 1, 0]),
            radius,
            bluntness: self.lower_bluntness.sample(random),
            scale: self.scale.sample(random),
            growth: 1,
        };
        let mut wind = Wind {
            y: pos[1],
            dx: 0.0,
            dz: 0.0,
            limit: f64::from(16 - radius),
        };
        if radius >= self.wind_radius
            && upper.bluntness >= self.wind_bluntness
            && lower.bluntness >= self.wind_bluntness
        {
            let speed = self.wind.sample(random);
            let angle = f64::from(random.next_f32() * std::f32::consts::PI);
            wind.dx = -f64::from(speed * crate::trig::cos(angle));
            wind.dz = -f64::from(speed * crate::trig::sin(angle));
        }
        let upper = upper.anchor_in(level, wind);
        let lower = lower.anchor_in(level, wind);
        for formation in [upper, lower].into_iter().flatten() {
            formation.place(level, random, wind, self);
        }
        true
    }
}

/// The lean of a large speleothem, growing with the distance from the
/// origin's height. Each axis's lean stops at 16 blocks less the drawn
/// radius, measured on tall caves, so a wide formation hardly leans at all.
#[derive(Clone, Copy)]
struct Wind {
    y: i32,
    dx: f64,
    dz: f64,
    limit: f64,
}

impl Wind {
    fn at(self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        let distance = f64::from(y - self.y);
        let lean = |speed: f64| (speed * distance).clamp(-self.limit, self.limit).floor() as i32;
        [x + lean(self.dx), y, z + lean(self.dz)]
    }
}

#[derive(Clone, Copy)]
struct Formation {
    anchor: [i32; 3],
    radius: i32,
    bluntness: f32,
    scale: f32,
    growth: i32,
}

impl Formation {
    fn height(self, distance: f64) -> i32 {
        // Radial profile measured on flat caves with fixed radius, scale
        // and bluntness. Bluntness flattens the innermost part of the cone.
        const RADIAL_SCALE: f64 = 0.384;
        let radius = f64::from(self.radius);
        let t = distance.max(f64::from(self.bluntness)) / radius * RADIAL_SCALE;
        let curve = 0.75 * t.powf(4.0 / 3.0) - t.powf(2.0 / 3.0) - t.ln() / 3.0;
        (curve * f64::from(self.scale) / RADIAL_SCALE * radius) as i32
    }

    fn anchor_in(mut self, level: &impl FeatureWorld, wind: Wind) -> Option<Self> {
        while self.radius >= 1 {
            let reach = self.height(0.0).min(10);
            for distance in 0..reach {
                let candidate = add(self.anchor, [0, -self.growth * distance, 0]);
                if get(level, candidate).block() == LAVA.block() {
                    return None;
                }
                let centre = wind.at(candidate);
                let support = |pos| {
                    let state = get(level, pos);
                    !hollow(state) && state.block() != LAVA.block()
                };
                if !support(centre) {
                    continue;
                }
                let radius = f64::from(self.radius);
                let mut angle = 0.0;
                let mut supported = true;
                while angle < std::f64::consts::TAU {
                    let dx = (radius * f64::from(crate::trig::cos(angle))) as i32;
                    let dz = (radius * f64::from(crate::trig::sin(angle))) as i32;
                    if !support(add(centre, [dx, 0, dz])) {
                        supported = false;
                        break;
                    }
                    angle += 6.0 / radius;
                }
                if supported {
                    self.anchor = candidate;
                    return Some(self);
                }
            }
            self.radius /= 2;
        }
        None
    }

    fn place(
        self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        wind: Wind,
        config: &Large,
    ) {
        let radius = self.radius;
        // Distances repeat across each disk. Cache the profile by squared
        // distance for the vanilla radii, avoiding power and log per column.
        let mut profile = [-1; 16 * 16];
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let square = dx * dx + dz * dz;
                if square > radius * radius {
                    continue;
                }
                let height = || self.height(f64::from(square).sqrt()).max(0);
                let length = if let Some(cached) = profile.get_mut(square as usize) {
                    if *cached < 0 {
                        *cached = height();
                    }
                    *cached
                } else {
                    height()
                };
                if length == 0 {
                    continue;
                }
                let length = if random.next_f32() < 0.2 {
                    (length as f32 * (0.8 + 0.2 * random.next_f32())) as i32
                } else {
                    length
                };
                let start = add(self.anchor, [dx, 0, dz]);
                let ceiling = if self.growth > 0 {
                    level.height(Heightmap::WorldSurfaceWg, start[0], start[2])
                } else {
                    i32::MAX
                };
                let mut entered_cave = false;
                for dy in 0..length {
                    let at = wind.at(add(start, [0, self.growth * dy, 0]));
                    if !in_world(level, at[1]) || at[1] >= ceiling {
                        break;
                    }
                    let block = get(level, at);
                    if hollow(block) || block.block() == LAVA.block() {
                        set(level, at, config.base);
                        entered_cave = true;
                    } else if entered_cave && base_stone(block) {
                        break;
                    }
                }
            }
        }
    }
}

/// Whether `state` is overworld base stone, which ends a large speleothem's
/// column once it is in the cave. Measured on dripstone and icicles alike:
/// their own replaceable blocks don't change it, and anything else solid is
/// passed through.
fn base_stone(state: BlockState) -> bool {
    tags::block::BASE_STONE_OVERWORLD.contains(state.block().0)
}
