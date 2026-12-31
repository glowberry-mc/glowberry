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

use super::current::{Blocks, Cells};
use crate::{
    block::{DirectionExt, LandingRule},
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

/// A ladder can be just underfoot. Powder only counts once the feet
/// reach its surface, and stops counting at the floor underneath.
pub fn has_footholds(world: &dyn Terrain, [x, y, z]: [f64; 3]) -> bool {
    let floor = [x, y - 0.2, z];
    is_climbable(world, floor)
        || world.block(super::mob::block_at([x, y - INSET, z])) == block::POWDER_SNOW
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

    fn acts_inside(&self, _state: BlockState) -> bool {
        false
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

    /// Entity-specific local boxes for a context-dependent shape.
    fn collision_boxes(&self, _pos: BlockPos, state: BlockState) -> &'static [Aabb] {
        state.data().collision.boxes()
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

    fn acts_inside(&self, state: BlockState) -> bool {
        self.block_rules.behaviour(state).interior_effect.is_some()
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

pub fn enclosed(terrain: &dyn Terrain, bounds: Aabb) -> bool {
    let min = bounds.min.map(cell);
    let max = bounds.max.map(cell);
    (min[1]..=max[1]).all(|y| {
        (min[2]..=max[2]).all(|z| {
            (min[0]..=max[0]).all(|x| !terrain.block(BlockPos::new(x, y, z)).data().is_air())
        })
    })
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
/// How far down it looks for the block that breaks its fall.
pub const CONTACT: f64 = 0.2;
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
    Floor::new(terrain, bounds, moved.unwrap_or_default(), moved.is_some()).at(reach)
}

/// One move can ask for the supporting column at several depths. Keep the
/// last block only until the end of this move, even for a resting body.
pub(super) struct Floor<'a> {
    terrain: &'a dyn Terrain,
    bounds: &'a Aabb,
    delta: [f64; 3],
    grounded: bool,
    last: Option<(BlockPos, BlockState)>,
}

impl<'a> Floor<'a> {
    pub(super) fn new(
        terrain: &'a dyn Terrain,
        bounds: &'a Aabb,
        delta: [f64; 3],
        grounded: bool,
    ) -> Self {
        Self {
            terrain,
            bounds,
            delta,
            grounded,
            last: None,
        }
    }

    /// A resting item's clearance check already reads the block under it.
    /// Remember it when it supports the centre. At edges another column can
    /// win a tie, so leave those to the full search.
    pub(super) fn item_stuck(&mut self) -> bool {
        let bounds = self.bounds;
        let area = shrunk(bounds);
        let [x, z] = [0, 2].map(|i| (bounds.min[i] + bounds.max[i]) / 2.);
        let y = bounds.min[1];
        let centre = BlockPos::new(cell(x), cell(y - 0.000_001), cell(z));
        collisions_with(self.terrain, &area, |pos, state, origin, boxes| {
            if pos == centre
                && (is_full_block(state) || supports_centre(bounds, pos, origin, boxes))
            {
                self.last = Some((pos, state));
            }
        })
        .next()
        .is_some()
    }

    pub(super) fn at(&mut self, reach: f64) -> BlockState {
        let y = cell(self.bounds.min[1] - reach);
        let (pos, state) = self.last.get_or_insert_with(|| {
            let [x, z] = [0, 2].map(|i| (self.bounds.min[i] + self.bounds.max[i]) / 2.);
            let [cx, cz] = [x, z].map(cell);
            let [dx, _, dz] = self.delta;
            if !self.grounded {
                let pos = BlockPos::new(cx, y, cz);
                return (pos, self.terrain.block(pos));
            };
            let touch = self.bounds.min[1] - 0.000_001;
            let pos = BlockPos::new(cx, cell(touch), cz);
            let state = self.terrain.block(pos);
            if !is_full_block(state)
                && let Some([bx, bz]) = bearing(self.terrain, self.bounds, [x, z], [dx, dz])
                && [bx, bz] != [cx, cz]
            {
                let pos = BlockPos::new(bx, y, bz);
                return (pos, self.terrain.block(pos));
            }
            (pos, state)
        });
        if pos.y != y {
            pos.y = y;
            *state = self.terrain.block(*pos);
        }
        *state
    }
}

/// A shape touching the sole in the nearest column wins outright unless
/// the centre is on a boundary. Keep a margin for rounding in the distance.
fn supports_centre(bounds: &Aabb, pos: BlockPos, origin: [f64; 3], boxes: &[Aabb]) -> bool {
    let y = bounds.min[1];
    boxes.iter().any(|b| {
        let top = f64::from(pos.y) + b.max[1];
        top > y - 0.000_001
            && top <= y
            && [(0, pos.x), (2, pos.z)].into_iter().all(|(i, at)| {
                let centre = (bounds.min[i] + bounds.max[i]) / 2. - f64::from(at);
                let lo = origin[i] + b.min[i];
                let hi = origin[i] + b.max[i];
                (0.000_001..0.999_999).contains(&centre)
                    && lo < bounds.max[i]
                    && hi > bounds.min[i]
                    && cell((lo + hi) / 2.) == at
            })
    })
}

fn bearing(
    terrain: &dyn Terrain,
    bounds: &Aabb,
    [x, z]: [f64; 2],
    back: [f64; 2],
) -> Option<[i32; 2]> {
    let y = bounds.min[1];
    let touch = y - 0.000_001;
    let bearing = |[dx, dz]: [f64; 2]| {
        let [x0, x1] = [bounds.min[0], bounds.max[0]].map(|v| v - dx);
        let [z0, z1] = [bounds.min[2], bounds.max[2]].map(|v| v - dz);
        let sole = Aabb {
            min: [x0, touch, z0],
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
    bearing([0.; 2]).or_else(|| bearing(back))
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

/// Slime and beds throw anything that isn't alive back this much more weakly.
const REBOUND: f64 = 0.8_f32 as f64;

/// Stops the fall of anything but a living body on whatever it came down on,
/// or throws it back off slime or a bed. `down` is the speed it asked for and
/// `keeps` the share of its speed it has left after a tick in the air.
pub fn touch_down(
    terrain: &dyn Terrain,
    bounds: &Aabb,
    delta: [f64; 3],
    down: f64,
    falls: [f64; 2],
    velocity: &mut [f64; 3],
) {
    Floor::new(terrain, bounds, delta, true).touch_down(down, falls, velocity);
}

impl Floor<'_> {
    pub(super) fn touch_down(
        &mut self,
        down: f64,
        [gravity, keeps]: [f64; 2],
        velocity: &mut [f64; 3],
    ) {
        velocity[1] = 0.;
        if down < -gravity {
            let block = self.at(CONTACT);
            let rule = self.terrain.landing_rule(block);
            velocity[1] = REBOUND * rule.spring(down, self.delta[1], gravity, 0., keeps);
        }
    }

    pub(super) fn contact<const SNARES: bool>(
        &mut self,
        wanted: [f64; 3],
        velocity: &mut [f64; 3],
    ) -> BlockContact {
        if self.grounded {
            self.hold_back(velocity);
        }
        let falls = velocity[1] < SLIDE_FROM;
        BlockContact::touch::<SNARES>(
            self.terrain,
            *self.bounds,
            [self.delta, wanted],
            velocity,
            |state| {
                column_or_honey(self.terrain, state, falls)
                    .or_else(|| SNARES.then(|| snag(self.terrain, state)).flatten())
            },
        )
    }
}

/// How far inside its box a body has to be before it touches a block.
pub(super) const INSET: f64 = 1.0e-5_f32 as f64;

/// A block slows the next attempted move, even after a fast crossing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Snare {
    #[default]
    Free = 0,
    Web = 1,
    Powder = 2,
    Bush = 3,
}

impl Snare {
    pub(super) fn from_code(value: u64) -> Self {
        match value {
            1 => Self::Web,
            2 => Self::Powder,
            3 => Self::Bush,
            _ => Self::Free,
        }
    }
    pub fn after_fall(self, fall: f64) -> Self {
        if fall > 2.5 && self == Self::Powder {
            Self::Free
        } else {
            self
        }
    }

    pub fn scale(self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let (across, down) = match self {
            Self::Free => return [x, y, z],
            Self::Bush => (f64::from(0.8_f32), 0.75),
            Self::Web => (0.25, f64::from(0.05_f32)),
            Self::Powder => (f64::from(0.9_f32), 1.5),
        };
        [x * across, y * down, z * across]
    }

    pub fn take_move(&mut self, velocity: &mut [f64; 3]) -> [f64; 3] {
        if *self == Self::Free {
            return *velocity;
        }
        std::mem::take(self).scale(std::mem::take(velocity))
    }
}

/// What the blocks a body went through this tick did to it.
#[derive(Debug, Default, PartialEq)]
pub struct BlockContact {
    pub snare: Snare,
    // A stand can ignore powder at head height while caught in a web below.
    pub(super) web: bool,
    /// Freezing applies even if a web wins the movement slowdown.
    pub powder: bool,
    pub bush: bool,
    /// Inside a bubble column, under more water.
    pub submerged: bool,
    /// Bubble columns it broke the surface of.
    pub surfaces: BubbleSurfaces,
    /// Slid down the side of a honey block, which ends its fall.
    pub slid: bool,
}

/// Something in a block that acts on a body.
#[derive(Clone, Copy)]
enum Touch {
    /// A bubble column, and whether it pulls down.
    Column(bool),
    Jet(bool),
    Bush,
    Snare(Snare),
    Honey,
}

impl BlockContact {
    pub fn breaks_fall(&self) -> bool {
        self.bush || self.slid || self.snare != Snare::Free
    }

    pub fn after_flight(&self, fall: f64, dy: f64) -> f64 {
        if self.submerged {
            return 0.;
        }
        fall_after(if self.breaks_fall() { 0. } else { fall }, dy, false)
    }

    /// Applies each block touched on the way, once a body has moved by `delta`
    /// of what it `wanted`. It can span several column blocks, each with an
    /// impulse of its own.
    pub fn apply(
        terrain: &dyn Terrain,
        bounds: Aabb,
        [delta, wanted]: [[f64; 3]; 2],
        grounded: bool,
        velocity: &mut [f64; 3],
    ) -> Self {
        Floor::new(terrain, &bounds, delta, grounded).contact::<true>(wanted, velocity)
    }

    pub fn stationary(terrain: &dyn Terrain, bounds: Aabb, velocity: &mut [f64; 3]) -> Self {
        Floor::new(terrain, &bounds, [0.; 3], false).contact::<false>([0.; 3], velocity)
    }

    pub fn columns(terrain: &dyn Terrain, bounds: Aabb, velocity: &mut [f64; 3]) {
        Self::touch::<false>(terrain, bounds, [[0.; 3]; 2], velocity, |state| {
            crate::block::bubble::drag(state).map(Touch::Jet)
        });
    }

    /// Projectiles fly through webs but still take each column impulse.
    pub fn flight(
        terrain: &dyn Terrain,
        bounds: Aabb,
        delta: [f64; 3],
        velocity: &mut [f64; 3],
    ) -> Self {
        let falls = velocity[1] < SLIDE_FROM;
        Self::touch::<true>(terrain, bounds, [delta, delta], velocity, |state| {
            crate::block::bubble::drag(state)
                .map(Touch::Jet)
                .or_else(|| snag(terrain, state))
                .or_else(|| honey(terrain, state, falls))
        })
    }

    /// Boats and rockets handle their own buoyancy.
    pub fn slides(
        terrain: &dyn Terrain,
        bounds: Aabb,
        path: [[f64; 3]; 2],
        grounded: bool,
        velocity: &mut [f64; 3],
    ) -> Self {
        if grounded {
            Floor::new(terrain, &bounds, path[0], true).hold_back(velocity);
        }
        let falls = velocity[1] < SLIDE_FROM;
        Self::touch::<true>(terrain, bounds, path, velocity, |state| {
            snag(terrain, state).or_else(|| honey(terrain, state, falls))
        })
    }

    /// Hardly anything is ever next to a block that acts on it, so this looks
    /// at all of those around the whole move before it goes [`along`].
    ///
    /// [`along`]: Self::along
    fn touch<const SNARES: bool>(
        terrain: &dyn Terrain,
        bounds: Aabb,
        path: [[f64; 3]; 2],
        velocity: &mut [f64; 3],
        touch: impl Fn(BlockState) -> Option<Touch>,
    ) -> Self {
        let [delta, _] = path;
        let mut blocks = Blocks::new(terrain);
        let around: Cells = [
            std::array::from_fn(|i| cell(bounds.min[i] + INSET - delta[i].max(0.))),
            std::array::from_fn(|i| {
                cell(bounds.max[i] - INSET - delta[i].min(0.)).saturating_add(1)
            }),
        ];
        // A resting drop or a shot in open air usually occupies one cell.
        // Read it once, without building a list of blocks along the path.
        if SNARES && around[0].map(|n| n.saturating_add(1)) == around[1] {
            let [x, y, z] = around[0];
            let pos = BlockPos::new(x, y, z);
            let state = terrain.block(pos);
            let mut contact = Self::default();
            if !state.data().is_air()
                && let Some(effect) = touch(state)
            {
                contact.push(terrain, &bounds, pos, effect, velocity);
            }
            return contact;
        }
        if !Self::nears(
            &mut blocks,
            around,
            SNARES || velocity[1] < SLIDE_FROM,
            &touch,
        ) {
            return Self::default();
        }
        let mut contact = Self::along(terrain, bounds, path, velocity, |pos| {
            let effect = touch(blocks.at(pos))?;
            // A short flight goes straight to its destination. An intermediate
            // axis of the box sweep must not add another column impulse.
            if matches!(effect, Touch::Jet(_))
                && delta.into_iter().map(|v| v * v).sum::<f64>() < 1.
                && [pos.x, pos.y, pos.z].into_iter().enumerate().any(|(i, n)| {
                    n < cell(bounds.min[i] + INSET) || n > cell(bounds.max[i] - INSET)
                })
            {
                return None;
            }
            Some(effect)
        });
        if SNARES && delta != [0.; 3] {
            let start = Aabb {
                min: std::array::from_fn(|i| bounds.min[i] - delta[i]),
                max: std::array::from_fn(|i| bounds.max[i] - delta[i]),
            };
            // A bush checks the feet. Web and powder also catch the trailing
            // edge of a body on the move that takes it clear.
            if contact.bush {
                contact.bush = [start, bounds].iter().any(|body| {
                    let [x, z] = [0, 2].map(|i| cell((body.min[i] + body.max[i]) / 2.));
                    matches!(
                        touch(blocks.at(BlockPos::new(x, cell(body.min[1]), z))),
                        Some(Touch::Bush)
                    )
                });
            }
            if contact.snare == Snare::Free {
                let leaving = Self::along(terrain, start, [[0.; 3]; 2], velocity, |pos| {
                    touch(blocks.at(pos)).filter(|t| {
                        matches!(t, Touch::Snare(_)) || (!contact.slid && matches!(t, Touch::Honey))
                    })
                });
                contact.snare = leaving.snare;
                contact.web = leaving.web;
                contact.powder |= leaving.powder;
                contact.slid |= leaving.slid;
            }
        }
        contact
    }

    /// A body moves one axis at a time, down or up first. It touches what it
    /// overlaps at the end of each leg, and all it passed on one of a block or
    /// more. Nothing acts on it twice.
    fn along(
        terrain: &dyn Terrain,
        bounds: Aabb,
        [delta, wanted]: [[f64; 3]; 2],
        velocity: &mut [f64; 3],
        mut touch: impl FnMut(BlockPos) -> Option<Touch>,
    ) -> Self {
        let mut contact = Self::default();
        let mut touched = SmallVec::<[[i32; 3]; 4]>::new();
        let mut scanned = None;
        let order = if wanted[0].abs() < wanted[2].abs() || delta == [0.; 3] {
            [1, 2, 0]
        } else {
            [1, 0, 2]
        };
        for (leg, axis) in order.into_iter().enumerate() {
            let step = delta[axis];
            if step == 0. && (delta != [0.; 3] || leg > 0) {
                continue;
            }
            let ahead = |i: usize| {
                let still_to_go = order[leg + 1..].contains(&i);
                if still_to_go { delta[i] } else { 0. }
            };
            let mut lo: [f64; 3] = std::array::from_fn(|i| bounds.min[i] + INSET - ahead(i));
            let mut hi: [f64; 3] = std::array::from_fn(|i| bounds.max[i] - INSET - ahead(i));
            let mut loops = order;
            if step.abs() >= 1. - INSET {
                lo[axis] -= step.max(0.);
                hi[axis] -= step.min(0.);
                loops[..=leg].rotate_right(1);
            }
            let [lo, hi] = [lo, hi].map(|corner| corner.map(cell));
            // Most bodies stay in the same blocks throughout.
            if scanned.replace((lo, hi)) == Some((lo, hi)) {
                continue;
            }
            let [outer, middle, inner] = loops;
            for a in 0..=hi[outer].saturating_sub(lo[outer]) {
                for b in 0..=hi[middle].saturating_sub(lo[middle]) {
                    for c in 0..=hi[inner].saturating_sub(lo[inner]) {
                        let mut at = lo;
                        for (i, along) in [(outer, a), (middle, b), (inner, c)] {
                            at[i] = if i == axis && step < 0. {
                                hi[i] - along
                            } else {
                                lo[i] + along
                            };
                        }
                        let pos = BlockPos::new(at[0], at[1], at[2]);
                        if let Some(touch) = touch(pos)
                            && !touched.contains(&at)
                        {
                            touched.push(at);
                            contact.push(terrain, &bounds, pos, touch, velocity);
                        }
                    }
                }
            }
        }
        contact
    }

    /// Whether any of these blocks acts on a body. Unless it `falls`, only
    /// bubble columns do, and those are never in a section without fluid. A
    /// move across this many blocks is better off following its legs.
    fn nears(
        blocks: &mut Blocks,
        cells: Cells,
        falls: bool,
        touch: &impl Fn(BlockState) -> Option<Touch>,
    ) -> bool {
        let [from, to] = cells;
        // A saturated upper bound cannot represent the exclusive end.
        let volume = (0..3).fold(1_i32, |n, i| {
            n.saturating_mul(to[i].saturating_sub(from[i]))
        });
        if volume > 256 || to.contains(&i32::MAX) {
            return true;
        }
        if (!falls && blocks.dry(cells))
            || (falls && volume > 1 && blocks.dry_without(cells, |s| touch(s).is_some()))
        {
            return false;
        }
        (from[1]..to[1]).any(|y| {
            (from[2]..to[2]).any(|z| {
                (from[0]..to[0]).any(|x| touch(blocks.at(BlockPos::new(x, y, z))).is_some())
            })
        })
    }

    fn push(
        &mut self,
        terrain: &dyn Terrain,
        bounds: &Aabb,
        pos: BlockPos,
        touch: Touch,
        velocity: &mut [f64; 3],
    ) {
        let drag = match touch {
            Touch::Column(drag) | Touch::Jet(drag) => drag,
            Touch::Bush => {
                self.bush = true;
                return;
            }
            Touch::Snare(snare) => {
                self.snare = snare;
                self.web |= snare == Snare::Web;
                self.powder |= snare == Snare::Powder;
                return;
            }
            Touch::Honey => {
                self.slid |= slide(bounds, pos, velocity);
                return;
            }
        };
        let y_speed = &mut velocity[1];
        let above = terrain
            .block(BlockPos::new(pos.x, pos.y.saturating_add(1), pos.z))
            .data();
        let surface = above.fluid.is_empty() && above.collision.boxes().is_empty();
        if surface {
            self.surfaces.push(pos);
        } else {
            self.submerged = true;
        }
        if matches!(touch, Touch::Jet(_)) {
            *y_speed += if drag {
                -0.03
            } else if surface {
                0.1
            } else {
                0.06
            };
            return;
        }
        *y_speed = match (drag, surface) {
            (true, true) => (*y_speed - 0.03).max(-0.9),
            (true, false) => (*y_speed - 0.03).max(-0.3),
            (false, true) => (*y_speed + 0.1).min(1.8),
            (false, false) => (*y_speed + 0.06).min(0.7),
        };
    }
}

impl Floor<'_> {
    pub(super) fn sliding([x, y, z]: [f64; 3]) -> bool {
        (x != 0. || z != 0.) && y.abs() < 0.1
    }

    /// Slime holds back whatever slides over it without bouncing.
    fn hold_back(&mut self, velocity: &mut [f64; 3]) {
        if !Self::sliding(*velocity) {
            return;
        }
        let floor = self.at(CONTACT);
        if self.terrain.landing_rule(floor) == LandingRule::Slime {
            let keeps = 0.4 + velocity[1].abs() * 0.2;
            velocity[0] *= keeps;
            velocity[2] *= keeps;
        }
    }
}

fn column_or_honey(terrain: &dyn Terrain, state: BlockState, falls: bool) -> Option<Touch> {
    match crate::block::bubble::drag(state) {
        Some(down) => Some(Touch::Column(down)),
        None => honey(terrain, state, falls),
    }
}

fn snag(terrain: &dyn Terrain, state: BlockState) -> Option<Touch> {
    if state.data().is_air() {
        return None;
    }
    match terrain.landing_rule(state) {
        LandingRule::Bush => Some(Touch::Bush),
        LandingRule::Web => Some(Touch::Snare(Snare::Web)),
        LandingRule::Powder => Some(Touch::Snare(Snare::Powder)),
        _ => None,
    }
}

fn honey(terrain: &dyn Terrain, state: BlockState, falls: bool) -> Option<Touch> {
    (falls && terrain.landing_rule(state) == LandingRule::Sticky).then_some(Touch::Honey)
}

/// A body slides down honey at this speed, its own drag aside.
const SLIDE: f64 = (-0.05 - 0.08) * 0.98_f32 as f64;
/// It has to be falling faster than this to slide.
const SLIDE_FROM: f64 = (-0.08 - 0.08) * 0.98_f32 as f64;

/// Slows a body falling against the side of a honey block. Coming in faster
/// costs it the same share of its speed along the wall.
fn slide(bounds: &Aabb, pos: BlockPos, velocity: &mut [f64; 3]) -> bool {
    let against = |axis: usize, block: i32| {
        let middle = (bounds.min[axis] + bounds.max[axis]) / 2.;
        let reach = (bounds.max[axis] - bounds.min[axis]) / 2. + 0.4375;
        (middle - f64::from(block) - 0.5).abs() + EPSILON > reach
    };
    if velocity[1] >= SLIDE_FROM
        || bounds.min[1] > f64::from(pos.y) + 0.9375 - EPSILON
        || !(against(0, pos.x) || against(2, pos.z))
    {
        return false;
    }
    let speed = velocity[1] / f64::from(0.98_f32) + 0.08;
    if speed < -0.13 {
        let keeps = -0.05 / speed;
        velocity[0] *= keeps;
        velocity[2] *= keeps;
    }
    velocity[1] = SLIDE;
    true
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
    collisions_with(terrain, area, |_, _, _, _| {})
}

fn collisions_with<'a>(
    terrain: &'a dyn Terrain,
    area: &'a Aabb,
    mut observe: impl FnMut(BlockPos, BlockState, [f64; 3], &'static [Aabb]) + 'a,
) -> impl Iterator<Item = Aabb> + 'a {
    let lo = area.min.map(|v| cell(v - EPSILON));
    let hi = area.max.map(|v| cell(v + EPSILON));
    (lo[0]..=hi[0])
        .flat_map(move |x| (lo[2]..=hi[2]).map(move |z| (x, z)))
        // Fences and walls stick up past their block.
        .flat_map(move |(x, z)| (lo[1] - 1..=hi[1]).map(move |y| [x, y, z]))
        .flat_map(move |[x, y, z]| {
            let pos = BlockPos::new(x, y, z);
            let state = terrain.block(pos);
            let (origin, boxes) = state
                .data()
                .collision_at([x, y, z], || terrain.collision_boxes(pos, state));
            observe(pos, state, origin, boxes);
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

pub(super) fn shifted(b: &Aabb, axis: usize, by: f64) -> Aabb {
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
    let below = BlockPos::new(x, y - 1, z);
    if !overlaps(0, x) || !overlaps(2, z) {
        return false;
    }
    let state = terrain.block(below);
    let boxes = if state.data().collision_depends_on_context() {
        terrain.collision_boxes(below, state)
    } else {
        state.data().collision.boxes()
    };
    fills_cube(boxes)
}

/// A long fall compresses the top of powder. A falling block also hits
/// the sides, and rests on the full block after a short fall.
pub fn collide_body(
    terrain: &dyn Terrain,
    bbox: &Aabb,
    delta: [f64; 3],
    fall: f64,
    solid: bool,
) -> Moved {
    if delta == [0.; 3] || (!solid && fall <= 2.5) {
        return collide(terrain, bbox, delta);
    }
    let height = if fall > 2.5 { f64::from(0.9_f32) } else { 1. };
    let swept = Aabb {
        min: std::array::from_fn(|i| bbox.min[i] + delta[i].min(0.)),
        max: std::array::from_fn(|i| bbox.max[i] + delta[i].max(0.)),
    };
    let mut boxes = SmallVec::<[Aabb; 8]>::new();
    let mut powder = SmallVec::<[Aabb; 2]>::new();
    boxes.extend(collisions_with(terrain, &swept, |pos, state, _, _| {
        if !state.data().is_air() && terrain.landing_rule(state) == LandingRule::Powder {
            let min = [pos.x, pos.y, pos.z].map(f64::from);
            powder.push(Aabb {
                min,
                max: [min[0] + 1., min[1] + height, min[2] + 1.],
            });
        }
    }));
    boxes.extend(powder);
    clip_with_border(terrain, bbox, delta, |moving, axis, distance| {
        clip(&boxes, moving, axis, distance)
    })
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
                        // Lava that flows gives way.
                        || (LAVA
                            && is_lava(state)
                            && state.data().fluid.is_source()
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

/// Try the reachable ledges from lowest to highest. A wide body can
/// advance onto a slab even if a higher block would let it go further.
pub fn step_up(
    terrain: &dyn Terrain,
    bbox: &Aabb,
    delta: [f64; 3],
    height: f64,
    flat: Moved,
) -> Option<Moved> {
    // The ordinary sweep already clipped the fall before moving sideways.
    let fall = flat.delta[1].min(0.);
    let landed = shifted(bbox, 1, fall);
    let [x, _, z] = delta;
    let swept = [x, height, z];
    let boxes = colliders(
        terrain,
        &Aabb {
            min: std::array::from_fn(|i| landed.min[i] + swept[i].min(0.)),
            max: std::array::from_fn(|i| landed.max[i] + swept[i].max(0.)),
        },
    );
    let mut rises: SmallVec<[f64; 4]> = boxes
        .iter()
        .map(|b| b.max[1] - landed.min[1])
        .filter(|&rise| rise > EPSILON && rise <= height)
        .collect();
    rises.sort_unstable_by(f64::total_cmp);
    rises.dedup();
    let across = |m: Moved| m.delta[0].powi(2) + m.delta[2].powi(2);
    for rise in rises {
        let mut step =
            clip_with_border(terrain, &landed, [x, rise, z], |moving, axis, distance| {
                clip(&boxes, moving, axis, distance)
            });
        if across(step) > across(flat) {
            step.delta[1] += fall;
            step.collided[1] = step.delta[1] != delta[1];
            return Some(step);
        }
    }
    None
}

/// Whether any block collision box overlaps `bbox`.
pub fn is_stuck(terrain: &dyn Terrain, bbox: &Aabb) -> bool {
    block_collisions(terrain, &shrunk(bbox)).next().is_some()
}

fn shrunk(bbox: &Aabb) -> Aabb {
    Aabb {
        min: bbox.min.map(|v| v + EPSILON),
        max: bbox.max.map(|v| v - EPSILON),
    }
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

/// Movement of entities that count a fall but take no landing damage.
pub fn fall_after(fall: f64, dy: f64, landed_or_wet: bool) -> f64 {
    if landed_or_wet { 0. } else { fall - dy.min(0.) }
}

#[cfg(test)]
mod random;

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
            let mut velocity = [0.0, initial, 0.0];
            let result = BlockContact::apply(&grid, bounds, [[0.0; 3]; 2], false, &mut velocity);
            assert!((velocity[1] - expected).abs() < 1.0e-9);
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
