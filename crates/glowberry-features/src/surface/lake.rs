use glowberry_data::{BlockState, block::CAVE_AIR};
use serde_json::Value;

use super::mark_above;
use crate::{
    block, decoration::FeatureWorld, feature::Registries, predicate::BlockPredicate,
    provider::StateProvider, random::FeatureRandom,
};

const WIDTH: usize = 16;
const HEIGHT: usize = 8;
const FLUID_HEIGHT: usize = 4;
type Columns = [[u8; WIDTH]; WIDTH];

#[derive(Debug)]
pub struct Lake {
    fluid: StateProvider,
    barrier: StateProvider,
    can_place: BlockPredicate,
    can_carve: BlockPredicate,
    can_line: BlockPredicate,
}

impl Lake {
    pub(super) fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        Self {
            fluid: registries.provider(&json["fluid"]),
            barrier: registries.provider(&json["barrier"]),
            can_place: BlockPredicate::parse(&json["can_place_feature"]),
            can_carve: BlockPredicate::parse(&json["can_replace_with_air_or_fluid"]),
            can_line: BlockPredicate::parse(&json["can_replace_with_barrier"]),
        }
    }

    pub(super) fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        let [x, y, z] = origin;
        if y <= level.bounds().min_y + 4 {
            return false;
        }
        let corner = [
            x - WIDTH as i32 / 2,
            y - FLUID_HEIGHT as i32,
            z - WIDTH as i32 / 2,
        ];
        let cavity = cavity(random);
        let boundary = boundary(&cavity);
        let Some(fluid) = self.fluid.pick(level, random, corner) else {
            return false;
        };
        for (at, y) in cells(&boundary, corner) {
            let surrounding = get(level, at);
            let unsuitable = if y >= FLUID_HEIGHT {
                !surrounding.data().fluid.is_empty()
            } else {
                !block::is_solid(surrounding) && surrounding != fluid
            };
            if unsuitable || !self.can_place.test(level, at) {
                return false;
            }
        }

        for (at, y) in cells(&cavity, corner) {
            if self.can_carve.test(level, at) {
                let [x, yy, z] = at;
                let state = if y < FLUID_HEIGHT { fluid } else { CAVE_AIR };
                level.set_block(x, yy, z, state);
                if y >= FLUID_HEIGHT {
                    level.schedule_block_tick(x, yy, z, state.block());
                    mark_above(level, at);
                }
            }
        }

        if let Some(barrier) = self.barrier.pick(level, random, corner)
            && !barrier.data().is_air()
        {
            for (at, y) in cells(&boundary, corner) {
                if (y < FLUID_HEIGHT || random.below(2) != 0)
                    && block::is_solid(get(level, at))
                    && self.can_line.test(level, at)
                {
                    let [x, y, z] = at;
                    level.set_block(x, y, z, barrier);
                    mark_above(level, at);
                }
            }
        }
        true
    }
}

fn get(level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> BlockState {
    level.block(x, y, z)
}

fn cells(columns: &Columns, [x, y, z]: [i32; 3]) -> impl Iterator<Item = ([i32; 3], usize)> + '_ {
    columns.iter().enumerate().flat_map(move |(dx, row)| {
        row.iter().enumerate().flat_map(move |(dz, &column)| {
            (0..HEIGHT).filter_map(move |dy| {
                (column & (1 << dy) != 0)
                    .then_some(([x + dx as i32, y + dy as i32, z + dz as i32], dy))
            })
        })
    })
}

fn cavity(random: &mut FeatureRandom) -> Columns {
    let mut columns = [[0; WIDTH]; WIDTH];
    for _ in 0..4 + random.below(4) {
        let rx = (random.next_f64() * 6.0 + 3.0) / 2.0;
        let ry = (random.next_f64() * 4.0 + 2.0) / 2.0;
        let rz = (random.next_f64() * 6.0 + 3.0) / 2.0;
        let cx = random.next_f64() * (14.0 - 2.0 * rx) + 1.0 + rx;
        let cy = random.next_f64() * (4.0 - 2.0 * ry) + 2.0 + ry;
        let cz = random.next_f64() * (14.0 - 2.0 * rz) + 1.0 + rz;

        for (x, row) in columns.iter_mut().enumerate().take(WIDTH - 1).skip(1) {
            let dx = (x as f64 - cx) / rx;
            for (z, column) in row.iter_mut().enumerate().take(WIDTH - 1).skip(1) {
                let dz = (z as f64 - cz) / rz;
                for y in 1..HEIGHT - 1 {
                    let dy = (y as f64 - cy) / ry;
                    if dx * dx + dy * dy + dz * dz < 1.0 {
                        *column |= 1 << y;
                    }
                }
            }
        }
    }
    columns
}

/// Every empty cell sharing a face with the cavity.
fn boundary(cavity: &Columns) -> Columns {
    std::array::from_fn(|x| {
        std::array::from_fn(|z| {
            let column = cavity[x][z];
            let adjacent = (column >> 1)
                | (column << 1)
                | cavity[x.saturating_sub(1)][z]
                | cavity[(x + 1).min(WIDTH - 1)][z]
                | cavity[x][z.saturating_sub(1)]
                | cavity[x][(z + 1).min(WIDTH - 1)];
            adjacent & !column
        })
    })
}
