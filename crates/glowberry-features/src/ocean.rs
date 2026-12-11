//! Ocean and aquatic features: block columns (kelp), coral trees and claws,
//! underwater magma vents, and blue ice.
//!
//! Matched against `tools/feature-probe` traces for draw order, block reads
//! and final block states.

use glowberry_data::block::{MAGMA_BLOCK, SEAGRASS, WATER};
use serde_json::Value;

use crate::{
    block::{Direction, is_full_occluder},
    decoration::FeatureWorld,
    feature::{InBiome, Placed, Registries},
    predicate::BlockPredicate,
    provider::StateProvider,
    random::FeatureRandom,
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

fn clockwise(dir: Direction) -> Direction {
    match dir {
        Direction::North => Direction::East,
        Direction::East => Direction::South,
        Direction::South => Direction::West,
        Direction::West => Direction::North,
        other => other,
    }
}

fn counterclockwise(dir: Direction) -> Direction {
    match dir {
        Direction::North => Direction::West,
        Direction::West => Direction::South,
        Direction::South => Direction::East,
        Direction::East => Direction::North,
        other => other,
    }
}

/// A column of layered blocks grown in one direction, such as kelp.
#[derive(Debug)]
pub struct BlockColumn {
    direction: Direction,
    allowed_placement: BlockPredicate,
    prioritize_tip: bool,
    layers: Box<[(IntProvider, StateProvider)]>,
}

impl BlockColumn {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let layers = json["layers"]
            .as_array()
            .expect("block_column layers")
            .iter()
            .map(|layer| {
                (
                    IntProvider::parse(&layer["height"]),
                    registries.provider(&layer["provider"]),
                )
            })
            .collect();
        Self {
            direction: Direction::parse(json["direction"].as_str().expect("a direction")),
            allowed_placement: BlockPredicate::parse(&json["allowed_placement"]),
            prioritize_tip: json["prioritize_tip"].as_bool().unwrap_or(false),
            layers,
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        let count = self.layers.len();
        // Most columns have one or two layers; keep heights on the stack.
        let mut stack = [0_i32; 8];
        let mut heap = Vec::new();
        let heights: &mut [i32] = if count <= stack.len() {
            &mut stack[..count]
        } else {
            heap.resize(count, 0);
            &mut heap
        };
        let mut total = 0_i32;
        for (i, (height, _)) in self.layers.iter().enumerate() {
            let h = height.sample(random);
            heights[i] = h;
            total += h;
        }
        if total == 0 {
            return false;
        }
        let step = self.direction.offset();
        let mut probe = origin;
        let mut fit = 0;
        for _ in 0..total {
            probe = add(probe, step);
            if !self.allowed_placement.test(level, probe) {
                break;
            }
            fit += 1;
        }
        let mut cut = total - fit;
        if cut > 0 {
            if self.prioritize_tip {
                for h in heights.iter_mut() {
                    let drop = (*h).min(cut);
                    *h -= drop;
                    cut -= drop;
                    if cut == 0 {
                        break;
                    }
                }
            } else {
                for h in heights.iter_mut().rev() {
                    let drop = (*h).min(cut);
                    *h -= drop;
                    cut -= drop;
                    if cut == 0 {
                        break;
                    }
                }
            }
        }
        let mut pos = origin;
        for (i, &h) in heights.iter().enumerate() {
            for _ in 0..h {
                if let Some(state) = self.layers[i].1.pick(level, random, pos) {
                    level.set_block(pos[0], pos[1], pos[2], state);
                }
                pos = add(pos, step);
            }
        }
        true
    }
}

/// A branching coral tree whose blocks are placed by an inner placed feature.
#[derive(Debug)]
pub struct CoralTree {
    feature: Box<Placed>,
}

impl CoralTree {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        Self {
            feature: Box::new(Placed::parse(&json["feature"], registries)),
        }
    }

    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        origin: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        let mut pos = origin;
        let trunk = random.below(3) + 1;
        for i in 0..trunk {
            if !self.feature.place(level, random, pos, in_biome) {
                return i > 0;
            }
            pos[1] += 1;
        }
        let top = pos;
        let branches = (random.below(3) + 2) as usize;
        let mut dirs = Direction::HORIZONTAL;
        shuffle(&mut dirs, random);
        for &dir in &dirs[..branches] {
            let mut p = add(top, dir.offset());
            let length = random.below(5) + 2;
            let mut in_dir = 0;
            for step in 0..length {
                if !self.feature.place(level, random, p, in_biome) {
                    break;
                }
                p[1] += 1;
                in_dir += 1;
                if step == 0 || (in_dir >= 2 && random.next_f32() < 0.25) {
                    p = add(p, dir.offset());
                    in_dir = 0;
                }
            }
        }
        true
    }
}

/// A coral claw with two or three arms curving in one horizontal direction.
#[derive(Debug)]
pub struct CoralClaw {
    feature: Box<Placed>,
}

impl CoralClaw {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        Self {
            feature: Box::new(Placed::parse(&json["feature"], registries)),
        }
    }

    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        origin: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        if !self.feature.place(level, random, origin, in_biome) {
            return false;
        }
        let main_dir = Direction::HORIZONTAL[random.below(4) as usize];
        let branches = (random.below(2) + 2) as usize;
        let mut dirs = [main_dir, clockwise(main_dir), counterclockwise(main_dir)];
        shuffle(&mut dirs, random);
        for &dir in &dirs[..branches] {
            let mut p = add(origin, dir.offset());
            let first_len = random.below(2) + 1;
            let (step_dir, second_len) = if dir == main_dir {
                (main_dir, random.below(3) + 2)
            } else {
                p[1] += 1;
                let d = if random.below(2) == 0 {
                    dir
                } else {
                    Direction::Up
                };
                (d, random.below(3) + 3)
            };
            for _ in 0..first_len {
                if !self.feature.place(level, random, p, in_biome) {
                    break;
                }
                p = add(p, step_dir.offset());
            }
            p = add(p, step_dir.opposite().offset());
            p[1] += 1;
            for _ in 0..second_len {
                p = add(p, main_dir.offset());
                if !self.feature.place(level, random, p, in_biome) {
                    break;
                }
                if random.next_f32() < 0.25 {
                    p[1] += 1;
                }
            }
        }
        true
    }
}

/// Magma blocks placed into solid rock beneath flooded caves and ravines.
#[derive(Debug)]
pub struct UnderwaterMagma {
    floor_search_range: i32,
    placement_radius: i32,
    probability: f32,
}

impl UnderwaterMagma {
    pub fn parse(json: &Value) -> Self {
        Self {
            floor_search_range: json["floor_search_range"]
                .as_i64()
                .expect("floor_search_range") as i32,
            placement_radius: json["placement_radius_around_floor"]
                .as_i64()
                .expect("placement_radius_around_floor") as i32,
            probability: json["placement_probability_per_valid_position"]
                .as_f64()
                .expect("placement_probability_per_valid_position") as f32,
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [ox, oy, oz]: [i32; 3],
    ) -> bool {
        let Some(floor_y) = self.find_floor(level, [ox, oy, oz]) else {
            return false;
        };
        let r = self.placement_radius;
        let mut placed = false;
        for z in (oz - r)..=(oz + r) {
            for y in (floor_y - r)..=(floor_y + r) {
                for x in (ox - r)..=(ox + r) {
                    if random.next_f32() < self.probability && valid_magma_pos(level, [x, y, z]) {
                        level.set_block(x, y, z, MAGMA_BLOCK);
                        if level.block(x, y + 1, z) == SEAGRASS {
                            // A neighbouring chunk may already have planted this column.
                            level.mark_post_processing(x, y + 1, z);
                        }
                        placed = true;
                    }
                }
            }
        }
        placed
    }

    fn find_floor(&self, level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> Option<i32> {
        if level.block(x, y, z).block() != WATER.block() {
            return None;
        }
        for d in 1..self.floor_search_range {
            let cy = y - d;
            if level.block(x, cy, z).block() != WATER.block() {
                return Some(cy);
            }
        }
        None
    }
}

/// The magma needs a full, occluding block underneath and on every side.
fn valid_magma_pos(level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
    let state = level.block(x, y, z);
    if state.block() == WATER.block() || state.data().is_air() {
        return false;
    }
    for dir in [
        Direction::Down,
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ] {
        let [dx, dy, dz] = dir.offset();
        if !is_full_occluder(level.block(x + dx, y + dy, z + dz)) {
            return false;
        }
    }
    true
}
