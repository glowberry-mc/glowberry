//! How water and lava carry whatever is in them. The rules were fitted to the
//! recordings of `tools/fluid-probe/StreamProbe.java`.

use glowberry_data::{Aabb, BlockState, FluidState, property::Direction};
use glowberry_protocol::packets::block::BlockPos;

use super::physics::{Terrain, cell, fluid_level, open_level};
use crate::{
    block::{DirectionExt, HORIZONTAL, relative},
    world::chunk::{Chunk, ChunkPos},
};

const WATER: usize = 0;
const LAVA: usize = 1;

/// What a stream adds to a body's speed each tick.
const WATER_PUSH: f64 = 0.014;
const LAVA_PUSH: f64 = 0.014 / 6.0;
const FAST_LAVA_PUSH: f64 = 0.007;
/// Slower than this a body counts as at rest, so a push which would leave it
/// there is raised to one that gets it moving.
const AT_REST: f64 = 0.003;
const LEAST_PUSH: f64 = 0.0045;

/// A body reaches a fluid once it is this far below the surface.
const INSET: f64 = 0.001;
/// Shallower water than this carries a body less.
const SHALLOW: f64 = 0.4;

/// The fluids a body is in and where they are taking it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Immersion {
    /// How far the highest surface of each is above the body's base.
    depths: [Option<f64>; 2],
    /// The unscaled direction each flows in, which is zero for still fluid.
    flows: [[f64; 3]; 2],
    fast_lava: bool,
    /// Nothing here flows and no fluid lies just out of reach, so moving about
    /// within the same blocks can't start a push.
    settled: bool,
}

impl Immersion {
    /// Reads the fluids inside `bounds`. A body within a block of a chunk that
    /// isn't loaded counts as dry.
    pub fn of(terrain: &dyn Terrain, bounds: Aabb) -> Self {
        Self::read(terrain, bounds, true)
    }

    /// The depths alone, for whoever doesn't drift.
    pub fn still(terrain: &dyn Terrain, bounds: Aabb) -> Self {
        Self::read(terrain, bounds, false)
    }

    fn read(terrain: &dyn Terrain, bounds: Aabb, flows: bool) -> Self {
        let mut found = Self {
            settled: true,
            ..Self::default()
        };
        let mut blocks = Blocks::new(terrain);
        if blocks.dry(bounds) {
            return found;
        }
        let low = bounds.min[1] + INSET;
        let [from, to] = cells(bounds);
        for x in from[0]..to[0] {
            for y in from[1]..to[1] {
                for z in from[2]..to[2] {
                    let pos = BlockPos::new(x, y, z);
                    let state = blocks.at(pos);
                    let fluid = state.data().fluid;
                    if fluid.is_empty() {
                        continue;
                    }
                    let above = blocks.at(relative(pos, Direction::Up)).data().fluid;
                    let surface = f64::from(y) + f64::from(fluid_level(fluid, above));
                    if surface < low {
                        found.settled = false;
                        continue;
                    }
                    let kind = if fluid.is_water() { WATER } else { LAVA };
                    let depth = found.depths[kind].get_or_insert(0.0);
                    *depth = depth.max(surface - bounds.min[1]);
                    if !flows {
                        continue;
                    }
                    // The deepest cell so far decides how much of this one counts.
                    let share = if *depth < SHALLOW { *depth } else { 1.0 };
                    for (sum, axis) in
                        found.flows[kind]
                            .iter_mut()
                            .zip(flow(&mut blocks, pos, state))
                    {
                        *sum += axis * share;
                    }
                }
            }
        }
        if found.depths == [None; 2] {
            return found;
        }
        if !surrounded(terrain, bounds) {
            return Self::default();
        }
        found.fast_lava = terrain.fast_lava();
        found.settled &= !found.flowing();
        found
    }

    /// Whether a move from `before` to `after` goes through water, which breaks
    /// a fall.
    pub fn splashes(terrain: &dyn Terrain, before: Aabb, after: Aabb) -> bool {
        let swept = Aabb {
            // Here a touch is enough.
            min: std::array::from_fn(|i| before.min[i].min(after.min[i]) - INSET),
            max: std::array::from_fn(|i| before.max[i].max(after.max[i]) + INSET),
        };
        Self::still(terrain, swept).water().is_some()
    }

    /// How deep the body stands in water, if it touches any.
    pub fn water(&self) -> Option<f64> {
        self.depths[WATER]
    }

    pub fn lava(&self) -> Option<f64> {
        self.depths[LAVA]
    }

    /// Whether anything it is in flows. Still fluid leaves it where it is.
    pub fn flowing(&self) -> bool {
        self.flows != [[0.0; 3]; 2]
    }

    /// What carries it once it has moved from `before` to `after`. The depths
    /// can be the old ones, as the blocks are only read again if they could
    /// push it.
    pub fn after(self, terrain: &dyn Terrain, before: Aabb, after: Aabb) -> Self {
        if self.settled && cells(before) == cells(after) {
            self
        } else {
            Self::of(terrain, after)
        }
    }

    /// Adds one tick's push from each fluid.
    pub fn carry(&self, velocity: &mut [f64; 3]) {
        if !self.flowing() {
            return;
        }
        let lava = if self.fast_lava {
            FAST_LAVA_PUSH
        } else {
            LAVA_PUSH
        };
        for (flow, strength) in self.flows.into_iter().zip([WATER_PUSH, lava]) {
            let Some(direction) = normalized(flow) else {
                continue;
            };
            let resting = [0, 2]
                .into_iter()
                .all(|i| (velocity[i] + direction[i] * strength).abs() < AT_REST);
            let strength = if resting {
                strength.max(LEAST_PUSH)
            } else {
                strength
            };
            for (speed, axis) in velocity.iter_mut().zip(direction) {
                *speed += axis * strength;
            }
        }
    }
}

/// The first block a body reaches into on each axis, and the one past the last.
fn cells(bounds: Aabb) -> [[i32; 3]; 2] {
    [
        bounds.min.map(|v| cell(v + INSET)),
        bounds.max.map(|v| -cell(INSET - v)),
    ]
}

/// Reads neighbouring blocks without looking their chunk up each time.
struct Blocks<'a> {
    terrain: &'a dyn Terrain,
    chunk: Option<(ChunkPos, &'a Chunk)>,
}

impl<'a> Blocks<'a> {
    fn new(terrain: &'a dyn Terrain) -> Self {
        Self {
            terrain,
            chunk: None,
        }
    }

    fn chunk(&mut self, pos: ChunkPos) -> Option<&'a Chunk> {
        if self.chunk.is_none_or(|(at, _)| at != pos) {
            self.chunk = self.terrain.chunk_if_loaded(pos).map(|chunk| (pos, chunk));
        }
        self.chunk.map(|(_, chunk)| chunk)
    }

    /// Whether every section `bounds` reaches is known to hold no fluid. Most
    /// don't, which spares whatever stands in them from reading its blocks.
    fn dry(&mut self, bounds: Aabb) -> bool {
        let [x0, y0, z0] = bounds.min.map(cell);
        let [x1, y1, z1] = bounds.max.map(cell);
        (x0 >> 4..=x1 >> 4).all(|x| {
            (z0 >> 4..=z1 >> 4).all(|z| {
                self.chunk(ChunkPos { x, z })
                    .is_some_and(|chunk| !chunk.holds_fluid(y0, y1))
            })
        })
    }

    fn at(&mut self, pos: BlockPos) -> BlockState {
        match self.chunk(ChunkPos::of_block(pos)) {
            Some(chunk) if (chunk.min_y()..chunk.max_y()).contains(&pos.y) => {
                chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
            }
            _ => self.terrain.block(pos),
        }
    }
}

/// Whether every chunk within a block of the body is loaded.
fn surrounded(terrain: &dyn Terrain, bounds: Aabb) -> bool {
    let [x0, z0] = [0, 2].map(|i| cell(bounds.min[i] - 1.0) >> 4);
    let [x1, z1] = [0, 2].map(|i| cell(bounds.max[i] + 1.0) >> 4);
    // Its own chunk is there, or it wouldn't be moving.
    [x0, z0] == [x1, z1]
        || (x0..=x1).all(|x| (z0..=z1).all(|z| terrain.is_loaded(ChunkPos { x, z })))
}

/// The direction of the flow in one block, of length one or zero.
fn flow(blocks: &mut Blocks, pos: BlockPos, block: BlockState) -> [f64; 3] {
    let fluid = block.data().fluid;
    let terrain = blocks.terrain;
    let level = |fluid: FluidState| f64::from(open_level(fluid));
    let own = level(fluid);
    let mut flow = [0.0; 3];
    for side in HORIZONTAL {
        let beside = relative(pos, side);
        let state = blocks.at(beside);
        if state == block {
            continue;
        }
        let data = state.data();
        let drop = if data.fluid.is_same_kind(fluid) {
            own - level(data.fluid)
        } else if !data.fluid.is_empty() || terrain.dams_streams(state) {
            continue;
        } else {
            // Fluid spills over an edge towards more of it a block down.
            let below = blocks.at(relative(beside, Direction::Down)).data();
            if !below.fluid.is_same_kind(fluid) {
                continue;
            }
            own - (level(below.fluid) - 8.0 / 9.0)
        };
        let [dx, _, dz] = side.step();
        flow[0] += f64::from(dx) * drop;
        flow[2] += f64::from(dz) * drop;
    }
    let flow = normalized(flow).unwrap_or_default();
    // A falling stream pulls down hard where it runs along a wall.
    let clings = fluid.is_falling()
        && HORIZONTAL.into_iter().any(|side| {
            // It is the wall's far face that has to be whole.
            let beside = relative(pos, side);
            [beside, relative(beside, Direction::Up)]
                .into_iter()
                .any(|at| {
                    let state = blocks.at(at);
                    !state.data().fluid.is_same_kind(fluid) && terrain.guides_streams(state, side)
                })
        });
    if clings {
        normalized([flow[0], -6.0, flow[2]]).unwrap_or_default()
    } else {
        flow
    }
}

fn normalized(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = v.iter().map(|axis| axis * axis).sum::<f64>().sqrt();
    // Nothing weaker than this moves a body that barely touches the surface.
    (length > 0.0032).then(|| v.map(|axis| axis / length))
}
