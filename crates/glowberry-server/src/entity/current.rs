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
    /// The blocks it reaches into.
    cells: Cells,
    /// Nothing here flows and no fluid lies just out of reach, so moving about
    /// within the same blocks can't start a push.
    settled: bool,
}

/// Whether a body was in water when it last looked, for those with a splash to
/// make when they go in.
#[derive(Clone, Copy, Debug, Default)]
pub struct Soaked(bool);

impl Soaked {
    pub fn wet(self) -> bool {
        self.0
    }
    pub const WET: Self = Self(true);

    /// Notes whether it is in water now. True as it goes in.
    pub fn enters(&mut self, wet: bool) -> bool {
        let before = std::mem::replace(&mut self.0, wet);
        wet && !before
    }
}

impl Immersion {
    /// Reads the fluids inside `bounds`. A body within a block of a chunk that
    /// isn't loaded counts as dry.
    pub fn of(terrain: &dyn Terrain, bounds: Aabb) -> Self {
        Self::read(terrain, bounds, cells(bounds), true)
    }

    /// The depths alone, for whoever doesn't drift.
    pub fn still(terrain: &dyn Terrain, bounds: Aabb) -> Self {
        Self::read(terrain, bounds, cells(bounds), false)
    }

    fn read(terrain: &dyn Terrain, bounds: Aabb, cells: Cells, flows: bool) -> Self {
        let mut found = Self {
            cells,
            settled: true,
            ..Self::default()
        };
        let mut blocks = Blocks::new(terrain);
        if blocks.dry(cells) {
            return found;
        }
        let low = bounds.min[1] + INSET;
        let [from, to] = cells;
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

    /// Whether water is within a touch of `bounds`.
    pub fn touches_water(terrain: &dyn Terrain, bounds: Aabb) -> bool {
        let reach = Aabb {
            min: bounds.min.map(|v| v - INSET),
            max: bounds.max.map(|v| v + INSET),
        };
        Self::still(terrain, reach).water().is_some()
    }

    /// Whether a body that left `bounds` by `moved` went through water, which
    /// breaks a fall. It drops or rises first, then goes sideways, starting
    /// with whichever of the two it `wanted` to go further along. That takes a
    /// diagonal over or under some of the water inside the box around it.
    pub fn splashes(
        terrain: &dyn Terrain,
        bounds: Aabb,
        moved: [f64; 3],
        wanted: [f64; 3],
    ) -> bool {
        Self::touches_water(terrain, sweep(bounds, moved))
            && Self::crosses(bounds, moved, wanted, |path| {
                Self::touches_water(terrain, path)
            })
    }

    /// A fast step can pass right through lava without ending in it.
    pub fn enters_lava(
        &self,
        terrain: &dyn Terrain,
        bounds: Aabb,
        moved: [f64; 3],
        wanted: [f64; 3],
    ) -> bool {
        let area = sweep(bounds, moved);
        let covered = cells(area);
        if self.settled && self.cells == covered {
            return false;
        }
        let mut blocks = Blocks::new(terrain);
        !blocks.excludes(covered, true)
            && surrounded(terrain, area)
            && Self::crosses(bounds, moved, wanted, |path| blocks.touches_lava(path))
    }

    #[cfg(test)]
    pub(super) fn plain_lava(
        terrain: &dyn Terrain,
        bounds: Aabb,
        moved: [f64; 3],
        wanted: [f64; 3],
    ) -> bool {
        surrounded(terrain, sweep(bounds, moved))
            && Self::crosses(bounds, moved, wanted, |path| {
                let [lo, hi] = cells(path);
                for x in lo[0]..hi[0] {
                    for y in lo[1]..hi[1] {
                        for z in lo[2]..hi[2] {
                            if let Some((top, false)) =
                                super::physics::fluid_at(terrain, BlockPos::new(x, y, z))
                                && top >= path.min[1] + INSET
                            {
                                return true;
                            }
                        }
                    }
                }
                false
            })
    }

    fn crosses(
        mut bounds: Aabb,
        moved: [f64; 3],
        wanted: [f64; 3],
        mut touches: impl FnMut(Aabb) -> bool,
    ) -> bool {
        let sideways = if wanted[0].abs() < wanted[2].abs() {
            [2, 0]
        } else {
            [0, 2]
        };
        [1, sideways[0], sideways[1]].into_iter().any(|axis| {
            let mut leg = [0.0; 3];
            leg[axis] = moved[axis];
            let path = sweep(bounds, leg);
            bounds.min[axis] += moved[axis];
            bounds.max[axis] += moved[axis];
            touches(path)
        })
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

    /// What carries it once it has moved to `after`. The depths can be the old
    /// ones, as the blocks are only read again if they could push it.
    pub fn after(self, terrain: &dyn Terrain, after: Aabb) -> Self {
        let cells = cells(after);
        if self.settled && self.cells == cells {
            self
        } else {
            Self::read(terrain, after, cells, true)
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
            let [x, z] = [0, 2].map(|i| velocity[i] + direction[i] * strength);
            let resting = x.hypot(z) < AT_REST;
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

/// Everything `bounds` covers on its way along one axis, or the box around a
/// longer move.
fn sweep(bounds: Aabb, by: [f64; 3]) -> Aabb {
    Aabb {
        min: std::array::from_fn(|i| bounds.min[i] + by[i].min(0.0)),
        max: std::array::from_fn(|i| bounds.max[i] + by[i].max(0.0)),
    }
}

/// The first block a body reaches into on each axis, and the one past the last.
pub(super) type Cells = [[i32; 3]; 2];

fn cells(bounds: Aabb) -> Cells {
    [
        bounds.min.map(|v| cell(v + INSET)),
        bounds.max.map(|v| cell(INSET - v).saturating_neg()),
    ]
}

/// Reads neighbouring blocks without looking their chunk up each time.
pub(super) struct Blocks<'a> {
    terrain: &'a dyn Terrain,
    chunk: Option<(ChunkPos, &'a Chunk)>,
}

impl<'a> Blocks<'a> {
    pub(super) fn new(terrain: &'a dyn Terrain) -> Self {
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

    /// Whether every section these blocks are in is known to hold no fluid. Most
    /// don't, which spares whatever stands in them from reading its blocks.
    pub(super) fn dry(&mut self, cells: Cells) -> bool {
        self.excludes(cells, false)
    }

    fn excludes(&mut self, cells: Cells, lava_only: bool) -> bool {
        self.sections(cells, |chunk, low, high| {
            !chunk.holds_fluid(low, high)
                || lava_only && !chunk.may_have_block(low, high, |s| s.data().fluid.is_lava())
        })
    }

    pub(super) fn dry_without(
        &mut self,
        cells: Cells,
        wanted: impl Fn(BlockState) -> bool,
    ) -> bool {
        self.sections(cells, |chunk, low, high| {
            !chunk.holds_fluid(low, high) && !chunk.may_have_block(low, high, &wanted)
        })
    }

    fn sections(
        &mut self,
        [[x0, y0, z0], past]: Cells,
        clear: impl Fn(&Chunk, i32, i32) -> bool,
    ) -> bool {
        let [x1, y1, z1] = past.map(|v| v.saturating_sub(1));
        (x0 >> 4..=x1 >> 4).all(|x| {
            (z0 >> 4..=z1 >> 4).all(|z| {
                self.chunk(ChunkPos { x, z }).is_some_and(|chunk| {
                    y0 >= chunk.max_y()
                        || y1 < chunk.min_y()
                        || clear(chunk, y0.max(chunk.min_y()), y1.min(chunk.max_y() - 1))
                })
            })
        })
    }

    fn touches_lava(&mut self, path: Aabb) -> bool {
        let [[x0, y0, z0], [x1, y1, z1]] = cells(path);
        for x in x0..x1 {
            for y in y0..y1 {
                for z in z0..z1 {
                    let pos = BlockPos::new(x, y, z);
                    let fluid = self.at(pos).data().fluid;
                    if fluid.is_lava() {
                        let above = self.at(relative(pos, Direction::Up)).data().fluid;
                        if f64::from(y) + f64::from(fluid_level(fluid, above))
                            >= path.min[1] + INSET
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    pub(super) fn at(&mut self, pos: BlockPos) -> BlockState {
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
