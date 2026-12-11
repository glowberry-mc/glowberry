//! Crevasses: a winding trench cut into a floor, filled with water to a
//! common level and sealed with a skin of ice.
//!
//! Worked out from `tools/feature-probe place` traces of the 26.4 ice caves'
//! `ice_crevasse` and of the same feature with its settings changed, never
//! from vanilla's source. `places/crevasse.txt` replays the experiments.
//!
//! - The carve depth, the heading and the fill depth are drawn first. The
//!   trench then walks half its length away from the origin and half the
//!   other way, a block a step, each half starting afresh. Every step draws a
//!   gaussian and a float; after moving, the turn rate halves and gains their
//!   product times `turn_factor` times `twistiness`. Headings use exact sine
//!   and cosine, not the table carvers steer by.
//! - Each step finds the floor under its column within half the search range
//!   of the floor it last found: a carvable block with air above. It then
//!   stamps a disc of columns, narrowing and shallowing towards the end of
//!   the half by `tapering`. A column takes the floor near the step's and
//!   is cut down to the step's depth or the first block that isn't
//!   carvable. A column without a floor is tried again by later steps.
//! - A column whose floor is more than a block off a neighbour's is
//!   dropped, and so is everything no longer joined to the origin's column.
//!   Fewer than `min_footprint` columns left and nothing is placed.
//! - The water stands `fill_depth` under the origin, and always below the
//!   lowest floor. Columns are written in x then z order, top down. Above
//!   the water a column stops at the first position beside a fluid, and is
//!   left alone if that is its floor.
//! - Beside each cut position, anything that is neither a barrier nor the
//!   same block the position becomes (air above the water, the fill block
//!   below it, in any state) is replaced by the column's own floor block.
//!   Under the deepest water the block below is sealed the same way. The
//!   floor itself becomes the surface block.

use glowberry_data::BlockState;
use serde_json::Value;

use crate::{
    block, decoration::FeatureWorld, predicate::BlockPredicate, random::FeatureRandom,
    value::IntProvider,
};

/// The four sides a column checks, north, east, south, west.
const SIDES: [[i32; 2]; 4] = [[0, -1], [1, 0], [0, 1], [-1, 0]];

#[derive(Debug)]
pub struct Crevasse {
    barrier: BlockPredicate,
    carvable: BlockPredicate,
    carve_depth: IntProvider,
    fill_depth: IntProvider,
    cursor_range: i32,
    column_range: i32,
    fill: BlockState,
    surface: BlockState,
    length: i32,
    width: i32,
    min_footprint: usize,
    tapering: f32,
    turn: f64,
}

/// One column of the trench.
struct Column {
    x: i32,
    z: i32,
    floor: i32,
    /// The lowest block cut.
    bottom: i32,
    /// What the floor was, which seals the sides of the cut.
    block: BlockState,
}

impl Crevasse {
    pub fn parse(json: &Value) -> Self {
        let int = |key: &str| json[key].as_i64().unwrap_or_else(|| panic!("no {key}")) as i32;
        let float = |key: &str| json[key].as_f64().unwrap_or_else(|| panic!("no {key}"));
        Self {
            barrier: BlockPredicate::parse(&json["acceptable_barrier"]),
            carvable: BlockPredicate::parse(&json["carvable_blocks"]),
            carve_depth: IntProvider::parse(&json["carve_depth"]),
            fill_depth: IntProvider::parse(&json["fill_depth"]),
            cursor_range: int("cursor_surface_search_range"),
            column_range: int("column_surface_search_range"),
            fill: block::state(&json["fill_block"]),
            surface: block::state(&json["surface_block"]),
            length: int("max_length"),
            width: int("max_width"),
            min_footprint: int("min_footprint") as usize,
            tapering: float("tapering") as f32,
            turn: f64::from(float("turn_factor") as f32) * f64::from(float("twistiness") as f32),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        let depth = self.carve_depth.sample(random);
        let heading = f64::from(random.next_f32()) * std::f64::consts::TAU;
        let fill_depth = self.fill_depth.sample(random);
        let half = self.length / 2;
        let mut columns: Vec<Column> = Vec::new();
        for start in [heading, heading + std::f64::consts::PI] {
            let (mut x, mut z, mut angle, mut rate) = (0.0, 0.0, start, 0.0);
            let mut floor = origin[1];
            for step in 0..half {
                let gaussian = random.next_gaussian();
                let float = f64::from(random.next_f32());
                x += angle.cos();
                z += angle.sin();
                rate = rate * 0.5 + self.turn * gaussian * float;
                angle += rate;
                let cx = origin[0] + x.floor() as i32;
                let cz = origin[2] + z.floor() as i32;
                let Some(found) = self.floor(level, cx, cz, floor, self.cursor_range) else {
                    continue;
                };
                floor = found;
                let taper = 1.0 - self.tapering * step as f32 / half as f32;
                let radius = self.width as f32 / 2.0 * taper;
                let cut = (depth as f32 * taper) as i32;
                let reach = radius.ceil() as i32;
                for dx in -reach..=reach {
                    for dz in -reach..=reach {
                        if (dx * dx + dz * dz) as f32 > radius * radius {
                            continue;
                        }
                        let (x, z) = (cx + dx, cz + dz);
                        if columns.iter().any(|c| c.x == x && c.z == z) {
                            continue;
                        }
                        if let Some(column) = self.column(level, x, z, floor, cut) {
                            columns.push(column);
                        }
                    }
                }
            }
        }

        let kept = keep(&columns, origin);
        if kept.len() < self.min_footprint {
            return false;
        }
        let lowest = kept
            .iter()
            .map(|&i| columns[i].floor)
            .min()
            .unwrap_or(origin[1]);
        let water = (origin[1] - fill_depth).min(lowest - 1);
        let mut kept: Vec<&Column> = kept.into_iter().map(|i| &columns[i]).collect();
        kept.sort_by_key(|c| (c.x, c.z));
        for column in kept {
            self.write(level, column, water);
        }
        true
    }

    /// The highest carvable block with air above, within half `range` of
    /// `near`.
    fn floor(
        &self,
        level: &impl FeatureWorld,
        x: i32,
        z: i32,
        near: i32,
        range: i32,
    ) -> Option<i32> {
        (near - range / 2..=near + range / 2).rev().find(|&y| {
            level.block(x, y + 1, z).data().is_air() && self.carvable.test(level, [x, y, z])
        })
    }

    fn column(
        &self,
        level: &impl FeatureWorld,
        x: i32,
        z: i32,
        near: i32,
        cut: i32,
    ) -> Option<Column> {
        let floor = self.floor(level, x, z, near, self.column_range)?;
        let mut bottom = floor;
        while bottom > floor - cut + 1 && self.carvable.test(level, [x, bottom - 1, z]) {
            bottom -= 1;
        }
        Some(Column {
            x,
            z,
            floor,
            bottom,
            block: level.block(x, floor, z),
        })
    }

    /// Cuts `column`, sealing its sides as it goes.
    fn write(&self, level: &mut impl FeatureWorld, column: &Column, water: i32) {
        let Column {
            x,
            z,
            floor,
            bottom,
            block,
        } = *column;
        let mut whole = true;
        for y in (bottom..=floor).rev() {
            let dry = y > water;
            if dry
                && SIDES
                    .iter()
                    .any(|[dx, dz]| !level.block(x + dx, y, z + dz).data().fluid.is_empty())
            {
                // Beside fluid at the floor itself, the column is left as it was.
                if y == floor {
                    return;
                }
                whole = false;
                break;
            }
            let cut = if dry {
                glowberry_data::block::AIR
            } else {
                self.fill
            };
            for [dx, dz] in SIDES {
                self.seal(level, [x + dx, y, z + dz], cut, block);
            }
            level.set_block(x, y, z, cut);
        }
        if whole && bottom <= water {
            self.seal(level, [x, bottom - 1, z], self.fill, block);
        }
        level.set_block(x, floor, z, self.surface);
    }

    /// Puts `block` at `pos` unless what is there is a barrier or the same
    /// block as `cut`, which the next position is about to become.
    fn seal(
        &self,
        level: &mut impl FeatureWorld,
        pos: [i32; 3],
        cut: BlockState,
        block: BlockState,
    ) {
        let [x, y, z] = pos;
        if !self.barrier.test(level, pos) && level.block(x, y, z).block() != cut.block() {
            level.set_block(x, y, z, block);
        }
    }
}

/// The columns to cut: those within a block of every neighbour's floor that
/// are still joined to the origin's column, by index.
fn keep(columns: &[Column], origin: [i32; 3]) -> Vec<usize> {
    let at = |x: i32, z: i32| columns.iter().position(|c| c.x == x && c.z == z);
    let level = |i: usize| {
        let c = &columns[i];
        SIDES
            .iter()
            .filter_map(|[dx, dz]| at(c.x + dx, c.z + dz))
            .all(|j| (columns[j].floor - c.floor).abs() <= 1)
    };
    let Some(start) = at(origin[0], origin[2]).filter(|&i| level(i)) else {
        return Vec::new();
    };
    let mut kept = vec![start];
    let mut next = 0;
    while let Some(&i) = kept.get(next) {
        next += 1;
        for [dx, dz] in SIDES {
            if let Some(j) = at(columns[i].x + dx, columns[i].z + dz)
                && !kept.contains(&j)
                && level(j)
            {
                kept.push(j);
            }
        }
    }
    kept
}
