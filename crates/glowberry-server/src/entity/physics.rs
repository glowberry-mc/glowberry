//! Moving a box through the world's block collision shapes, as vanilla's
//! entity movement does for anything without step-up: each axis in turn,
//! Y first, then the larger horizontal one.

use std::cell::Cell;

use glowberry_data::{
    Aabb, BlockState, FluidState, block,
    property::{Direction, FACING, OPEN},
    tags,
};
use glowberry_protocol::packets::block::BlockPos;
use smallvec::SmallVec;

use crate::{
    block::DirectionExt,
    world::chunk::{Chunk, ChunkPos},
};

/// Paddling and dismounting use a 16-bit heading. Hops use `hop_heading`.
pub fn heading(yaw: f32) -> [f32; 2] {
    let step = (f64::from(yaw) * 65536. / 360.).round();
    direction(step)
}

// Hops round the angle to single-precision radians before quantising.
pub fn hop_heading(yaw: f32) -> [f32; 2] {
    direction(
        (f64::from(yaw.rem_euclid(360.).to_radians()) * 65536. / std::f64::consts::TAU).round(),
    )
}

fn direction(step: f64) -> [f32; 2] {
    let (sin, cos) = (step * std::f64::consts::TAU / 65536.).sin_cos();
    [-sin as f32, cos as f32]
}

/// A block edit or chunk boundary event that may affect cached navigation data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerrainChange {
    Block(BlockPos),
    Chunk(ChunkPos),
}

/// Compact 16-byte ring entry pairing a [`TerrainChange`] with the lower 32
/// bits of the level `game_time` when it occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoggedChange {
    payload: u64,
    tick: u32,
    is_chunk: bool,
}

const _: () = assert!(std::mem::size_of::<LoggedChange>() == 16);

impl LoggedChange {
    pub fn new(change: TerrainChange, game_time: i64) -> Self {
        let (payload, is_chunk) = match change {
            TerrainChange::Block(pos) => (pos.packed() as u64, false),
            TerrainChange::Chunk(chunk) => (
                u64::from(chunk.x as u32) | (u64::from(chunk.z as u32) << 32),
                true,
            ),
        };
        Self {
            payload,
            tick: game_time as u32,
            is_chunk,
        }
    }

    pub fn change(self) -> TerrainChange {
        if self.is_chunk {
            TerrainChange::Chunk(ChunkPos {
                x: self.payload as u32 as i32,
                z: (self.payload >> 32) as u32 as i32,
            })
        } else {
            TerrainChange::Block(BlockPos::from_packed(self.payload as i64))
        }
    }

    /// Reconstructs the level game time when this change was recorded, given
    /// the current level game time `now`.
    pub fn time(self, now: i64) -> i64 {
        now.saturating_sub(i64::from((now as u32).wrapping_sub(self.tick)))
    }
}

/// Changes recorded since a caller's last observed revision.
pub enum TerrainChanges<'a> {
    None,
    Exact(&'a [LoggedChange], &'a [LoggedChange]),
    Overflow,
}

const CHANGE_LOG_CAPACITY: usize = 128;

/// Bounded ring of recent terrain changes, dormant until a navigation consumer
/// watches the dimension and allocated only on the first change after that.
#[derive(Default)]
pub struct ChangeLog {
    revision: u64,
    watching: Cell<bool>,
    entries: Option<Box<[LoggedChange; CHANGE_LOG_CAPACITY]>>,
}

impl ChangeLog {
    pub fn watch(&self) {
        self.watching.set(true);
    }

    pub fn is_watching(&self) -> bool {
        self.watching.get()
    }

    #[cfg(test)]
    pub fn is_allocated(&self) -> bool {
        self.entries.is_some()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn push(&mut self, change: TerrainChange, game_time: i64) {
        if !self.watching.get() {
            return;
        }
        let entries = self.entries.get_or_insert_with(|| {
            Box::new(
                [LoggedChange::new(TerrainChange::Block(BlockPos::new(0, 0, 0)), 0);
                    CHANGE_LOG_CAPACITY],
            )
        });
        entries[(self.revision as usize) & (CHANGE_LOG_CAPACITY - 1)] =
            LoggedChange::new(change, game_time);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Forces every observer to treat the log as wrapped, e.g. in tests.
    #[cfg(test)]
    pub fn invalidate_all(&mut self) {
        self.revision = self.revision.wrapping_add(CHANGE_LOG_CAPACITY as u64 + 1);
    }

    pub fn since(&self, since: u64) -> TerrainChanges<'_> {
        let count = self.revision.wrapping_sub(since);
        if count == 0 {
            return TerrainChanges::None;
        }
        if count > CHANGE_LOG_CAPACITY as u64 {
            return TerrainChanges::Overflow;
        }
        let Some(entries) = self.entries.as_deref() else {
            return TerrainChanges::Overflow;
        };
        let start = (since as usize) & (CHANGE_LOG_CAPACITY - 1);
        let len = count as usize;
        let first = (CHANGE_LOG_CAPACITY - start).min(len);
        TerrainChanges::Exact(&entries[start..start + first], &entries[..len - first])
    }
}

/// Whether a body moving up or down here counts it towards its steps. That
/// goes by what is just below its feet, as a step's sound does.
pub fn has_footholds(world: &dyn Terrain, [x, y, z]: [f64; 3]) -> bool {
    let floor = [x, y - 0.2, z];
    is_climbable(world, floor)
        || world.block(super::mob::block_at(floor)).block() == block::POWDER_SNOW.block()
}

/// Whether feet at `pos` are on something to climb.
pub fn is_climbable(world: &dyn Terrain, pos: [f64; 3]) -> bool {
    let feet = BlockPos::new(
        pos[0].floor() as i32,
        pos[1].floor() as i32,
        pos[2].floor() as i32,
    );
    let state = world.block(feet);
    if state == block::AIR {
        return false;
    }
    if tags::block::CLIMBABLE.contains(state.block().0) {
        return true;
    }
    if state.get(OPEN) == Some(true) && tags::block::TRAPDOORS.contains(state.block().0) {
        let below = world.block(BlockPos::new(feet.x, feet.y - 1, feet.z));
        return below.block() == block::LADDER.block() && below.get(FACING) == state.get(FACING);
    }
    false
}

/// Read access to blocks, so physics runs against the world or a test grid.
pub trait Terrain {
    /// Collision-only views and test grids need no landing rules. Any view
    /// used to move mobs must forward this lookup to the world's block rules.
    fn landing_rule(&self, _state: BlockState) -> crate::block::LandingRule {
        crate::block::LandingRule::Normal
    }

    /// Whether a block's whole underside is solid, leaving a pair of eyes no
    /// air above the source beneath it.
    fn seals_below(&self, state: BlockState) -> bool {
        is_full_block(state)
    }

    /// Whether a stream falling beside a block is drawn down it, given the face
    /// on the side away from the stream.
    fn guides_streams(&self, state: BlockState, _face: Direction) -> bool {
        is_full_block(state)
    }

    /// Whether the block keeps a stream from pouring over the edge beneath it.
    fn dams_streams(&self, state: BlockState) -> bool {
        state.data().stops_movement()
    }

    /// Whether feet in the block are spared the slowing of the floor below.
    fn bears_up(&self, _state: BlockState) -> bool {
        false
    }

    /// Lava runs as quickly as water here.
    fn fast_lava(&self) -> bool {
        false
    }

    fn border_bounds(&self) -> [[f64; 2]; 2] {
        let limit = f64::from(crate::world::border::LIMIT);
        [[-limit, limit]; 2]
    }

    /// The height below which nothing survives.
    fn void(&self) -> f64 {
        f64::from(crate::world::chunk::MIN_Y - 64)
    }

    fn bright_outside(&self) -> bool {
        true
    }

    fn rains_at(&self, _pos: BlockPos) -> bool {
        false
    }
    fn block(&self, pos: BlockPos) -> BlockState;

    /// Local collision boxes for the moving entity.
    fn collision_boxes(&self, pos: BlockPos) -> &'static [Aabb] {
        self.block(pos).data().collision.boxes()
    }

    fn piston_world(&self) -> Option<&crate::world::World> {
        None
    }

    fn shulker_lids(&self) -> &[(BlockPos, u8)] {
        &[]
    }

    fn solid_bodies(&self) -> &[crate::world::SolidBody] {
        &[]
    }

    fn in_berry_bush(&self, _bounds: Aabb) -> bool {
        false
    }

    fn is_loaded(&self, _pos: ChunkPos) -> bool {
        true
    }

    /// The chunk behind these blocks, for a reader with several to look at.
    /// Unlike `World::chunk` it never asks for a missing one, and a trait method
    /// of that name would be picked over it.
    fn chunk_if_loaded(&self, _pos: ChunkPos) -> Option<&Chunk> {
        None
    }

    /// Level game time in ticks. Used for vanilla's 20-tick path
    /// recomputation cooldown.
    fn game_time(&self) -> i64 {
        0
    }

    /// Revision of collision-shape edits and chunk loads or unloads.
    fn path_revision(&self) -> u64 {
        0
    }

    fn path_changes_since(&self, since: u64) -> TerrainChanges<'_> {
        if since == self.path_revision() {
            TerrainChanges::None
        } else {
            TerrainChanges::Overflow
        }
    }

    /// Revision of pathfinding-surface edits and chunk loads or unloads.
    fn surface_revision(&self) -> u64 {
        self.path_revision()
    }

    fn surface_changes_since(&self, since: u64) -> TerrainChanges<'_> {
        self.path_changes_since(since)
    }
}

impl Terrain for crate::world::World {
    fn landing_rule(&self, state: BlockState) -> crate::block::LandingRule {
        self.block_rules.landing(state)
    }

    fn seals_below(&self, state: BlockState) -> bool {
        self.block_rules
            .face_supports(state, Direction::Down, crate::block::Support::Full)
    }

    fn void(&self) -> f64 {
        f64::from(self.min_y()) - 64.
    }

    fn guides_streams(&self, state: BlockState, face: Direction) -> bool {
        self.block_rules.guides_streams(state, face)
    }

    fn dams_streams(&self, state: BlockState) -> bool {
        self.block_rules.dams_streams(state)
    }

    fn bears_up(&self, state: BlockState) -> bool {
        self.block_rules.bears_up(state)
    }

    fn fast_lava(&self) -> bool {
        self.dimension().settings().fast_lava
    }

    fn border_bounds(&self) -> [[f64; 2]; 2] {
        self.border().bounds()
    }

    fn bright_outside(&self) -> bool {
        self.sky_darken() < 4
    }

    fn rains_at(&self, pos: BlockPos) -> bool {
        self.rains_at(pos)
    }
    fn block(&self, pos: BlockPos) -> BlockState {
        crate::world::World::block(self, pos)
    }

    fn shulker_lids(&self) -> &[(BlockPos, u8)] {
        &self.shulker_lids
    }

    fn solid_bodies(&self) -> &[crate::world::SolidBody] {
        &self.solid_bodies
    }

    fn piston_world(&self) -> Option<&crate::world::World> {
        (!self.moving_blocks.is_empty()).then_some(self)
    }

    fn in_berry_bush(&self, bounds: Aabb) -> bool {
        crate::world::World::in_berry_bush(self, bounds)
    }

    fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.has_entity_chunk(pos)
    }

    fn chunk_if_loaded(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.loaded(pos)
    }

    fn game_time(&self) -> i64 {
        crate::world::World::game_time(self)
    }

    fn path_revision(&self) -> u64 {
        crate::world::World::path_revision(self)
    }

    fn path_changes_since(&self, since: u64) -> TerrainChanges<'_> {
        crate::world::World::path_changes_since(self, since)
    }

    fn surface_revision(&self) -> u64 {
        crate::world::World::surface_revision(self)
    }

    fn surface_changes_since(&self, since: u64) -> TerrainChanges<'_> {
        crate::world::World::surface_changes_since(self, since)
    }
}

/// How much of its block a fluid fills with nothing on top of it.
pub(super) fn open_level(fluid: FluidState) -> f32 {
    f32::from(fluid.amount()) / 9.0
}

/// How much of its block a fluid fills. The same fluid above leaves no gap.
pub fn fluid_level(fluid: FluidState, above: FluidState) -> f32 {
    if !fluid.is_empty() && fluid.is_same_kind(above) {
        1.0
    } else {
        open_level(fluid)
    }
}

/// The fluid in the block at `pos`: the height of its surface and whether
/// it is water (else lava). To test a point, [`fluid_over`] reads less.
pub fn fluid_at(terrain: &dyn Terrain, pos: BlockPos) -> Option<(f64, bool)> {
    let fluid = terrain.block(pos).data().fluid;
    if fluid.is_empty() {
        return None;
    }
    let above = terrain.block(BlockPos::new(pos.x, pos.y + 1, pos.z));
    let level = fluid_level(fluid, above.data().fluid);
    Some((f64::from(pos.y) + f64::from(level), fluid.is_water()))
}

/// The fluid whose surface is above `point`: true for water, false for lava.
pub fn fluid_over(terrain: &dyn Terrain, point: [f64; 3]) -> Option<bool> {
    submerged(terrain, point, false)
}

/// Every wet entity asks this each tick, so the block above is only read for
/// a point too high for the fluid to cover by itself.
fn submerged(terrain: &dyn Terrain, point: [f64; 3], eyes: bool) -> Option<bool> {
    let [x, y, z] = point.map(cell);
    let fluid = terrain.block(BlockPos::new(x, y, z)).data().fluid;
    if fluid.is_empty() {
        return None;
    }
    let covered = || {
        let above = terrain.block(BlockPos::new(x, y + 1, z));
        fluid.is_same_kind(above.data().fluid)
            || eyes && fluid.is_source() && terrain.seals_below(above)
    };
    (point[1] - f64::from(y) < f64::from(open_level(fluid)) || covered()).then(|| fluid.is_water())
}

pub fn touches_block(terrain: &dyn Terrain, bounds: Aabb, state: BlockState) -> bool {
    let min = bounds.min.map(|a| cell(a + 0.000_001));
    let max = bounds.max.map(|a| cell(a - 0.000_001));
    (min[1]..=max[1]).any(|y| {
        (min[2]..=max[2])
            .any(|z| (min[0]..=max[0]).any(|x| terrain.block(BlockPos::new(x, y, z)) == state))
    })
}

/// How far down a mob or a vehicle feels the ground.
pub const REACH: f64 = 0.500_001;
/// `v.floor() as i32`, which is a function call unless the build targets newer
/// processors.
pub fn cell(v: f64) -> i32 {
    let whole = v as i32;
    whole.saturating_sub(i32::from(f64::from(whole) > v))
}

/// Items and orbs feel a whole block down.
pub const LONG_REACH: f64 = 0.999_999;

/// The block a body feels under it. In the air that is the one below its
/// centre. After landing with `moved` it is the one holding the body up, which
/// matters at the edge of ice.
pub fn footing(
    terrain: &dyn Terrain,
    bounds: &Aabb,
    moved: Option<[f64; 3]>,
    reach: f64,
) -> BlockState {
    let [x, z] = [0, 2].map(|i| (bounds.min[i] + bounds.max[i]) / 2.);
    let at = |[x, z]: [i32; 2], y: f64| terrain.block(BlockPos::new(x, cell(y), z));
    let y = bounds.min[1];
    let centre = [x, z].map(cell);
    let Some([dx, _, dz]) = moved.filter(|_| !is_full_block(at(centre, y - 0.000_001))) else {
        return at(centre, y - reach);
    };
    let bearing = |[dx, dz]: [f64; 2]| {
        let [x0, x1] = [bounds.min[0], bounds.max[0]].map(|v| v - dx);
        let [z0, z1] = [bounds.min[2], bounds.max[2]].map(|v| v - dz);
        let sole = Aabb {
            min: [x0, y - 0.000_001, z0],
            max: [x1, y, z1],
        };
        let away = |column: &[i32; 2]| {
            (f64::from(column[0]) + 0.5 - x).powi(2) + (f64::from(column[1]) + 0.5 - z).powi(2)
        };
        block_collisions(terrain, &sole)
            .map(|b| [0, 2].map(|i| cell((b.min[i] + b.max[i]) / 2.)))
            .min_by(|a, b| away(a).total_cmp(&away(b)))
    };
    // A body can land and slide off within one tick.
    let column = bearing([0.; 2]).or_else(|| bearing([dx, dz]));
    at(column.unwrap_or(centre), y - reach)
}

/// How much of its sideways speed a body keeps. Soul sand and honey take most
/// of it from what sinks into them or passes over, unless its feet are in a
/// block that bears it up.
pub fn grip(terrain: &dyn Terrain, feet: [f64; 3], footing: impl FnOnce() -> BlockState) -> f32 {
    let [x, y, z] = feet.map(cell);
    let within = terrain.block(BlockPos::new(x, y, z));
    match within.block().data().speed_factor {
        1. if !terrain.bears_up(within) => footing().block().data().speed_factor,
        factor => factor,
    }
}

/// Whether the point is under the surface of water.
pub fn in_water(terrain: &dyn Terrain, point: [f64; 3]) -> bool {
    fluid_over(terrain, point) == Some(true)
}

/// Whether eyes at this point are under water. Unlike the rest of the body,
/// they find no gap between a source and a solid ceiling such as ice.
pub fn eyes_in_water(terrain: &dyn Terrain, eyes: [f64; 3]) -> bool {
    submerged(terrain, eyes, true) == Some(true)
}

pub fn is_lava(state: BlockState) -> bool {
    state.data().fluid.is_lava()
}

/// Striders treat an exposed lava block as a half-height floor.
pub const LAVA_FLOOR: f64 = 0.5;

pub type BubbleSurfaces = SmallVec<[BlockPos; 2]>;

#[derive(Default)]
pub struct BubbleContact {
    pub submerged: bool,
    pub surfaces: BubbleSurfaces,
}

impl BubbleContact {
    /// Applies each touched block's current, after movement. A body can span
    /// several column blocks, each of which contributes its own impulse.
    pub fn apply(terrain: &dyn Terrain, bounds: Aabb, delta: [f64; 3], y_speed: &mut f64) -> Self {
        let mut contact = Self::default();
        let inset = f64::from(1.0e-5f32);
        let distance_squared: f64 = delta.iter().map(|v| v * v).sum();
        let moving = distance_squared >= inset * inset;
        let fast = distance_squared > (1.0 - inset).powi(2);
        let start = Aabb {
            min: std::array::from_fn(|i| bounds.min[i] + inset - delta[i]),
            max: std::array::from_fn(|i| bounds.max[i] - inset - delta[i]),
        };
        let lo: [i32; 3] = std::array::from_fn(|i| {
            cell(bounds.min[i] + inset - if fast { delta[i].max(0.0) } else { 0.0 })
        });
        let hi: [i32; 3] = std::array::from_fn(|i| {
            cell(bounds.max[i] - inset - if fast { delta[i].min(0.0) } else { 0.0 })
        });
        let [outer, middle, inner] = if !moving || delta[0].abs() < delta[2].abs() {
            [1, 2, 0]
        } else {
            [1, 0, 2]
        };
        let offset = |axis: usize, index| {
            if moving && delta[axis] < 0.0 {
                hi[axis] - index
            } else {
                lo[axis] + index
            }
        };
        let mut crossed = SmallVec::<[_; 4]>::new();
        for a in 0..=hi[outer] - lo[outer] {
            for b in 0..=hi[middle] - lo[middle] {
                for c in 0..=hi[inner] - lo[inner] {
                    let mut cell = [0; 3];
                    cell[outer] = offset(outer, a);
                    cell[middle] = offset(middle, b);
                    cell[inner] = offset(inner, c);
                    let [x, y, z] = cell;
                    let pos = BlockPos::new(x, y, z);
                    if let Some(drag) = crate::block::bubble::drag(terrain.block(pos)) {
                        if moving {
                            if let Some(entry) = block_entry(start, delta, cell) {
                                crossed.push((entry, pos, drag));
                            }
                        } else {
                            contact.push(terrain, pos, drag, y_speed);
                        }
                    }
                }
            }
        }
        crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, pos, drag) in crossed {
            contact.push(terrain, pos, drag, y_speed);
        }
        contact
    }

    fn push(&mut self, terrain: &dyn Terrain, pos: BlockPos, drag: bool, y_speed: &mut f64) {
        let above = terrain.block(BlockPos::new(pos.x, pos.y + 1, pos.z)).data();
        let surface = above.fluid.is_empty() && above.collision.boxes().is_empty();
        if surface {
            self.surfaces.push(pos);
        } else {
            self.submerged = true;
        }
        *y_speed = match (drag, surface) {
            (true, true) => (*y_speed - 0.03).max(-0.9),
            (true, false) => (*y_speed - 0.03).max(-0.3),
            (false, true) => (*y_speed + 0.1).min(1.8),
            (false, false) => (*y_speed + 0.06).min(0.7),
        };
    }
}

/// Time of first contact between a moving box and a block, in ticks.
fn block_entry(start: Aabb, delta: [f64; 3], block: [i32; 3]) -> Option<f64> {
    let mut entry = 0.0f64;
    let mut exit = 1.0f64;
    for (axis, low) in block.map(f64::from).into_iter().enumerate() {
        let high = low + 1.0;
        let speed = delta[axis];
        if speed == 0.0 {
            if start.max[axis] <= low || start.min[axis] >= high {
                return None;
            }
            continue;
        }
        let a = (low - start.max[axis]) / speed;
        let b = (high - start.min[axis]) / speed;
        entry = entry.max(a.min(b));
        exit = exit.min(a.max(b));
    }
    (entry < exit).then_some(entry)
}

/// Vanilla's tolerance when comparing a box with a shape.
const EPSILON: f64 = 1.0e-7;

/// Suffocation tests a thin box across the eyes, including neighbouring blocks.
pub fn eyes_in_wall(terrain: &dyn Terrain, eye: [f64; 3], width: f32) -> bool {
    let half_width = f64::from(width * 0.8) / 2.0;
    let half = [half_width, 5.0e-7, half_width];
    let min: [f64; 3] = std::array::from_fn(|i| eye[i] - half[i]);
    let max: [f64; 3] = std::array::from_fn(|i| eye[i] + half[i]);
    let lo = min.map(cell);
    let hi = max.map(cell);
    for y in lo[1]..=hi[1] {
        for z in lo[2]..=hi[2] {
            for x in lo[0]..=hi[0] {
                let state = terrain.block(BlockPos::new(x, y, z));
                if !state.can_suffocate() {
                    continue;
                }
                let origin = [x, y, z].map(f64::from);
                if state.data().collision.boxes().iter().any(|bounds| {
                    (0..3).all(|i| {
                        bounds.max[i] + origin[i] - EPSILON > min[i]
                            && bounds.min[i] + origin[i] + EPSILON < max[i]
                    })
                }) {
                    return true;
                }
            }
        }
    }
    false
}

/// How a move went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved {
    /// The movement actually made.
    pub delta: [f64; 3],
    /// Which axes ran into something.
    pub collided: [bool; 3],
}

impl Moved {
    /// Suppress tiny slides left by a collision, but keep tiny unobstructed moves.
    pub(crate) fn apply_to(&self, pos: &mut [f64; 3], requested: [f64; 3]) {
        let travel = self.delta.iter().map(|d| d * d).sum::<f64>();
        if travel > 1e-7 || (requested.iter().map(|d| d * d).sum::<f64>() - travel).abs() < 1e-7 {
            for (coordinate, delta) in pos.iter_mut().zip(self.delta) {
                *coordinate += delta;
            }
        }
    }

    /// Came down onto something.
    pub fn landed(&self, wanted_y: f64) -> bool {
        self.collided[1] && wanted_y < 0.0
    }
}

/// A lid sweeps half a block in ten steps. Faces which only touch are clear.
pub(crate) fn lid_space(pos: BlockPos, state: BlockState, from: u8, to: u8) -> Aabb {
    let step = state.get(FACING).unwrap_or(Direction::Up).step();
    let mut min = [pos.x, pos.y, pos.z].map(f64::from);
    let mut max = min.map(|v| v + 1.0);
    for axis in 0..3 {
        let start = f64::from(from) / 20.0;
        let end = f64::from(to) / 20.0;
        match step[axis] {
            1 => {
                min[axis] = max[axis] + start;
                max[axis] += end;
            }
            -1 => {
                max[axis] = min[axis] - start;
                min[axis] -= end;
            }
            _ => (),
        }
    }
    Aabb { min, max }
}

/// Every block collision box touching `area`, in world coordinates.
pub(crate) fn block_collisions<'a>(
    terrain: &'a dyn Terrain,
    area: &'a Aabb,
) -> impl Iterator<Item = Aabb> + 'a {
    let lo = area.min.map(|v| cell(v - EPSILON));
    let hi = area.max.map(|v| cell(v + EPSILON));
    (lo[0]..=hi[0])
        .flat_map(move |x| (lo[2]..=hi[2]).map(move |z| (x, z)))
        // Fences and walls stick up past their block.
        .flat_map(move |(x, z)| (lo[1] - 1..=hi[1]).map(move |y| [x, y, z]))
        .flat_map(move |[x, y, z]| {
            let boxes = terrain.collision_boxes(BlockPos::new(x, y, z));
            let origin = [x, y, z].map(f64::from);
            boxes.iter().map(move |b| Aabb {
                min: std::array::from_fn(|i| b.min[i] + origin[i]),
                max: std::array::from_fn(|i| b.max[i] + origin[i]),
            })
        })
        .chain(
            terrain
                .shulker_lids()
                .iter()
                .filter_map(move |&(pos, step)| {
                    let nearby = [pos.x, pos.y, pos.z]
                        .into_iter()
                        .enumerate()
                        .all(|(axis, v)| v >= lo[axis] - 1 && v <= hi[axis] + 1);
                    (step > 0 && nearby).then(|| lid_space(pos, terrain.block(pos), 0, step))
                }),
        )
        .chain(terrain.solid_bodies().iter().map(|body| body.bounds))
        // The carrier lives at the destination, up to one cell outside
        // the sweep. Reject distant carriers before looking up their shapes.
        .chain(terrain.piston_world().into_iter().flat_map(move |world| {
            world
                .moving_blocks
                .iter()
                .copied()
                .filter(move |p| {
                    (lo[0] - 1..=hi[0] + 1).contains(&p.x)
                        && (lo[2] - 1..=hi[2] + 1).contains(&p.z)
                        && (lo[1] - 2..=hi[1] + 1).contains(&p.y)
                })
                .filter_map(move |p| Some((p, world.moving_block(p)?)))
                .flat_map(|(p, moving)| moving.collision(p))
        }))
        .filter(|placed| (0..3).all(|i| placed.max[i] > area.min[i] && placed.min[i] < area.max[i]))
}

fn colliders(terrain: &dyn Terrain, area: &Aabb) -> SmallVec<[Aabb; 8]> {
    block_collisions(terrain, area).collect()
}

/// How far `moving` can go along `axis` before hitting one of `boxes`.
pub(super) fn clip(boxes: &[Aabb], moving: &Aabb, axis: usize, distance: f64) -> f64 {
    clip_axis(boxes.iter().copied(), moving, axis, distance)
}

fn clip_axis(
    boxes: impl Iterator<Item = Aabb>,
    moving: &Aabb,
    axis: usize,
    mut distance: f64,
) -> f64 {
    let others = [(axis + 1) % 3, (axis + 2) % 3];
    for b in boxes {
        let overlaps = others
            .iter()
            .all(|&i| b.max[i] - EPSILON > moving.min[i] && b.min[i] + EPSILON < moving.max[i]);
        if !overlaps {
            continue;
        }
        if distance > 0.0 && b.min[axis] >= moving.max[axis] - EPSILON {
            distance = distance.min(b.min[axis] - moving.max[axis]);
        } else if distance < 0.0 && b.max[axis] <= moving.min[axis] + EPSILON {
            distance = distance.max(b.max[axis] - moving.min[axis]);
        }
    }
    distance
}

fn shifted(b: &Aabb, axis: usize, by: f64) -> Aabb {
    let mut moved = *b;
    moved.min[axis] += by;
    moved.max[axis] += by;
    moved
}

/// Moves `bbox` by `delta` as far as the blocks allow.
pub fn collide(terrain: &dyn Terrain, bbox: &Aabb, delta: [f64; 3]) -> Moved {
    // A full cube touching the feet clips descent to zero. Later shapes
    // (including moving pistons and solid bodies) cannot change a zero clip.
    if delta[0] == 0.0
        && delta[2] == 0.0
        && delta[1] <= -f64::MIN_POSITIVE
        && on_full_cube(terrain, bbox, delta[1])
    {
        return Moved {
            delta: [0.0; 3],
            collided: [false, true, false],
        };
    }
    collide_with_support::<false, false>(terrain, bbox, delta)
}

fn on_full_cube(terrain: &dyn Terrain, bbox: &Aabb, dy: f64) -> bool {
    let feet = bbox.min[1];
    let y = feet as i32;
    // The sweep must actually reach into the block, even after rounding.
    if feet != f64::from(y) || feet + dy == feet || y == i32::MIN {
        return false;
    }
    let centre = |i: usize| cell((bbox.min[i] + bbox.max[i]) * 0.5);
    let (x, z) = (centre(0), centre(2));
    let overlaps = |i: usize, origin: i32| {
        f64::from(origin) + 1.0 - EPSILON > bbox.min[i] && f64::from(origin) + EPSILON < bbox.max[i]
    };
    overlaps(0, x)
        && overlaps(2, z)
        && fills_cube(terrain.collision_boxes(BlockPos::new(x, y - 1, z)))
}

pub fn collide_with_support<const LAVA: bool, const POWDER: bool>(
    terrain: &dyn Terrain,
    bbox: &Aabb,
    delta: [f64; 3],
) -> Moved {
    if delta == [0.0; 3] {
        return Moved {
            delta,
            collided: [false; 3],
        };
    }
    let swept = Aabb {
        min: std::array::from_fn(|i| bbox.min[i] + delta[i].min(0.0)),
        max: std::array::from_fn(|i| bbox.max[i] + delta[i].max(0.0)),
    };
    let mut boxes = colliders(terrain, &swept);
    if (LAVA || POWDER) && delta[1] < 0.0 {
        let lo = swept.min.map(cell);
        let hi = swept.max.map(cell);
        let height = if POWDER { 1.0 } else { LAVA_FLOOR };
        for y in lo[1]..=((bbox.min[1] - height + EPSILON).floor() as i32) {
            for x in lo[0]..=hi[0] {
                for z in lo[2]..=hi[2] {
                    let state = terrain.block(BlockPos::new(x, y, z));
                    if (POWDER && state == block::POWDER_SNOW)
                        || (LAVA
                            && is_lava(state)
                            && !is_lava(terrain.block(BlockPos::new(x, y + 1, z))))
                    {
                        boxes.push(Aabb {
                            min: [f64::from(x), f64::from(y), f64::from(z)],
                            max: [f64::from(x + 1), f64::from(y) + height, f64::from(z + 1)],
                        });
                    }
                }
            }
        }
    }
    clip_with_border(terrain, bbox, delta, |moving, axis, distance| {
        clip(&boxes, moving, axis, distance)
    })
}

pub(crate) fn inside_border(bounds: [[f64; 2]; 2], bbox: &Aabb, tolerance: f64) -> bool {
    [0, 2].into_iter().zip(bounds).all(|(axis, [lo, hi])| {
        bbox.min[axis] >= lo.floor() - tolerance && bbox.max[axis] <= hi.ceil() + tolerance
    })
}

// Collision follows whole block faces. A shrinking edge can overtake a
// traveller, who must still be able to walk back in.
fn clip_with_border(
    terrain: &dyn Terrain,
    bbox: &Aabb,
    delta: [f64; 3],
    clip: impl Fn(&Aabb, usize, f64) -> f64,
) -> Moved {
    let bounds = terrain.border_bounds();
    let inside = inside_border(bounds, bbox, EPSILON);
    clip_by(bbox, delta, |moving, axis, mut distance| {
        if inside && axis != 1 {
            let [lo, hi] = bounds[axis / 2];
            let left = lo.floor() - moving.min[axis];
            let right = hi.ceil() - moving.max[axis];
            distance = distance.clamp(left.min(0.), right.max(0.));
        }
        clip(moving, axis, distance)
    })
}

pub(crate) fn clip_move(boxes: &[Aabb], bbox: &Aabb, delta: [f64; 3]) -> Moved {
    clip_by(bbox, delta, |moving, axis, distance| {
        clip(boxes, moving, axis, distance)
    })
}

/// Stream each narrow sweep. A long diagonal packet never builds a list
/// of every collision shape in the box between the two positions.
pub(crate) fn sweep(terrain: &dyn Terrain, bbox: &Aabb, delta: [f64; 3]) -> Moved {
    clip_with_border(terrain, bbox, delta, |moving, axis, distance| {
        let mut area = *moving;
        area.min[axis] += distance.min(0.);
        area.max[axis] += distance.max(0.);
        clip_axis(block_collisions(terrain, &area), moving, axis, distance)
    })
}

fn clip_by(bbox: &Aabb, delta: [f64; 3], clip: impl Fn(&Aabb, usize, f64) -> f64) -> Moved {
    // Y first, then whichever horizontal axis moves further, X on a tie.
    let order = if delta[0].abs() < delta[2].abs() {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    };
    let mut moving = *bbox;
    let mut done = [0.0; 3];
    for axis in order {
        if delta[axis] == 0.0 {
            continue;
        }
        let allowed = clip(&moving, axis, delta[axis]);
        moving = shifted(&moving, axis, allowed);
        done[axis] = allowed;
    }
    Moved {
        delta: done,
        // Something that all but reaches a wall keeps its speed until the
        // next tick.
        collided: std::array::from_fn(|i| {
            (done[i] - delta[i]).abs() >= if i == 1 { f64::MIN_POSITIVE } else { 1.0e-5 }
        }),
    }
}

/// Try a small step, clipping up before moving sideways, then settling down.
pub fn step_up(terrain: &dyn Terrain, bbox: &Aabb, delta: [f64; 3], height: f64) -> Moved {
    step_up_with_support::<false, false>(terrain, bbox, delta, height)
}

pub fn step_up_with_support<const LAVA: bool, const POWDER: bool>(
    terrain: &dyn Terrain,
    bbox: &Aabb,
    delta: [f64; 3],
    height: f64,
) -> Moved {
    let mut raised =
        collide_with_support::<LAVA, POWDER>(terrain, bbox, [delta[0], height, delta[2]]);
    let stepped = Aabb {
        min: std::array::from_fn(|i| bbox.min[i] + raised.delta[i]),
        max: std::array::from_fn(|i| bbox.max[i] + raised.delta[i]),
    };
    let down = collide_with_support::<false, POWDER>(
        terrain,
        &stepped,
        [0.0, delta[1].min(0.0) - raised.delta[1], 0.0],
    );
    raised.delta[1] += down.delta[1];
    raised.collided[1] = down.collided[1];
    raised
}

/// Whether any block collision box overlaps `bbox`.
pub fn is_stuck(terrain: &dyn Terrain, bbox: &Aabb) -> bool {
    let shrunk = Aabb {
        min: bbox.min.map(|v| v + EPSILON),
        max: bbox.max.map(|v| v - EPSILON),
    };
    block_collisions(terrain, &shrunk).next().is_some()
}

/// Whether `bbox` has neither blocks nor fluid in it.
pub fn is_open(terrain: &dyn Terrain, bbox: &Aabb) -> bool {
    let [min, max] = [bbox.min.map(cell), bbox.max.map(|v| v.ceil() as i32)];
    let mut cells = (min[0]..max[0])
        .flat_map(|x| (min[1]..max[1]).map(move |y| (x, y)))
        .flat_map(|(x, y)| (min[2]..max[2]).map(move |z| BlockPos::new(x, y, z)));
    !is_stuck(terrain, bbox) && cells.all(|at| terrain.block(at).data().fluid.is_empty())
}

/// Whether the block's collision shape fills it entirely.
pub fn is_full_block(state: BlockState) -> bool {
    fills_cube(state.data().collision.boxes())
}

fn fills_cube(boxes: &[Aabb]) -> bool {
    matches!(
        boxes,
        [b] if b.min == [0.0; 3] && b.max == [1.0; 3]
    )
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;

    use glowberry_data::block;

    use super::*;

    /// A few blocks in a sea of air.
    #[derive(Default)]
    pub struct Grid(pub HashMap<(i32, i32, i32), BlockState>);

    impl Terrain for Grid {
        fn block(&self, pos: BlockPos) -> BlockState {
            self.0
                .get(&(pos.x, pos.y, pos.z))
                .copied()
                .unwrap_or(block::AIR)
        }
    }

    impl Grid {
        /// A floor of `state` at `y`, 9 by 9 around the origin.
        pub fn floor(state: BlockState, y: i32) -> Self {
            let mut grid = Self::default();
            for x in -4..=4 {
                for z in -4..=4 {
                    grid.0.insert((x, y, z), state);
                }
            }
            grid
        }
    }

    #[test]
    fn bubble_currents_match_vanilla_impulses_and_caps() {
        let bounds = Aabb {
            min: [0.375, 100.2, 0.375],
            max: [0.625, 100.45, 0.625],
        };
        for (drag, surface, initial, expected) in [
            (false, false, 0.0, 0.06),
            (false, false, 0.68, 0.7),
            (false, true, 0.0, 0.1),
            (false, true, 2.0, 1.8),
            (true, false, 0.0, -0.03),
            (true, false, -1.0, -0.3),
            (true, true, 0.0, -0.03),
            (true, true, -1.0, -0.9),
        ] {
            let mut grid = Grid::default();
            grid.0
                .insert((0, 100, 0), crate::block::bubble::column(drag));
            if !surface {
                grid.0.insert((0, 101, 0), block::WATER);
            }
            let mut vertical = initial;
            let result = BubbleContact::apply(&grid, bounds, [0.0; 3], &mut vertical);
            assert!((vertical - expected).abs() < 1.0e-9);
            assert_eq!(result.submerged, !surface);
            assert_eq!(
                result.surfaces.first().copied(),
                surface.then_some(BlockPos::new(0, 100, 0))
            );
        }
    }

    #[test]
    fn straight_descent_matches_the_full_sweep() {
        let mut grid = Grid::default();
        grid.0.insert((-1, -61, 0), block::GRASS_BLOCK);
        grid.0.insert((1, -61, 0), block::STONE_SLAB);

        for (x, width) in [
            (-0.5, 0.9),
            (0.0, 0.9),
            (-0.25 * EPSILON, EPSILON),
            (-EPSILON, EPSILON),
            (1.5, 0.9),
        ] {
            for y in [-60.0, -60.0 + EPSILON, -60.0 - EPSILON] {
                let bbox = Aabb {
                    min: [x - width * 0.5, y, 0.1],
                    max: [x + width * 0.5, y + 1.4, 0.9],
                };
                for delta in [
                    [0.0, -0.0784, 0.0],
                    [0.0, -1.0, 0.0],
                    [0.0, -1.0e-16, 0.0],
                    [0.1, -0.0784, 0.0],
                    [0.0, -0.0784, -0.1],
                    [0.0, 0.1, 0.0],
                ] {
                    assert_eq!(
                        collide(&grid, &bbox, delta),
                        collide_with_support::<false, false>(&grid, &bbox, delta),
                        "{bbox:?} {delta:?}",
                    );
                }
            }
        }
    }

    #[test]
    fn falling_box_lands_on_the_floor() {
        let grid = Grid::floor(block::STONE, 63);
        let bbox = Aabb {
            min: [0.375, 64.5, 0.375],
            max: [0.625, 64.75, 0.625],
        };
        let moved = collide(&grid, &bbox, [0.0, -1.0, 0.0]);
        assert_eq!(moved.delta, [0.0, -0.5, 0.0]);
        assert!(moved.landed(-1.0));
        let wall = collide(&grid, &bbox, [0.0, -0.4, 0.0]);
        assert!(!wall.collided[1]);
    }
}
