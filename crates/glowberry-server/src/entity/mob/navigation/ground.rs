use std::cell::{OnceCell, RefCell};

use glowberry_data::{Aabb, BLOCK_STATE_COUNT, BlockState, TagKey, block, property, tags};

use glowberry_protocol::packets::block::DIRECTIONS_3D;

use super::*;
use crate::{
    block::relative,
    entity::physics::{self, TerrainChange, TerrainChanges},
    world::chunk::{HEIGHT, MIN_Y},
};

const TOP: i32 = MIN_Y + HEIGHT - 1;
const MAX_DROP: i32 = 3;
const CARDINAL: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

/// Most mobs that mean no harm. They won't walk over fire and keep further away
/// from it.
pub const FARM_GROUND: Ground = Ground {
    costs: Costs::TIMID,
    ..WILD_GROUND
};

/// Most monsters.
pub const WILD_GROUND: Ground = Ground {
    open_doors: false,
    float: true,
    costs: Costs::USUAL,
    wet: None,
    step_height: 0.6,
    level: false,
    afloat: None,
};

/// The undead and others that sink.
pub const HEAVY_GROUND: Ground = Ground {
    float: false,
    ..WILD_GROUND
};

pub const GOLEM_GROUND: Ground = Ground {
    step_height: 1.0,
    ..HEAVY_GROUND
};

/// Villagers walk through doors they can open by hand, opening them on the
/// way.
pub const VILLAGE_GROUND: Ground = Ground {
    open_doors: true,
    ..FARM_GROUND
};

pub struct Ground {
    /// Whether closed doors that open by hand count as open.
    pub open_doors: bool,
    /// Whether it paddles to the top of water and lava. The rest walk along
    /// the bottom.
    pub float: bool,
    pub costs: Costs,
    /// How it plans while it stands in water, if that changes anything.
    pub wet: Option<&'static Ground>,
    pub step_height: f64,
    /// Whether it counts only the ground it covers, not the climb.
    pub level: bool,
    /// How it gets about in water as well as on land, if it does.
    pub afloat: Option<Afloat>,
}

/// How a mob at home in water and on land plans over both at once.
pub struct Afloat {
    /// Won't walk over these, as if they were a drop.
    pub over: Option<TagKey>,
}

impl Afloat {
    /// It would sooner swim than hug the bed or walk, whatever it otherwise
    /// thinks of water.
    fn cost(surface: Surface) -> Option<f32> {
        match surface {
            Surface::Water => Some(0.0),
            Surface::WaterEdge => Some(4.0),
            Surface::Ground => Some(6.0),
            _ => None,
        }
    }
}

/// What a step onto each surface costs on top of its length. Below nought it is
/// as closed as a wall.
#[derive(Clone, Copy)]
pub struct Costs([i8; Surface::ALL]);

impl Costs {
    pub const USUAL: Self = {
        use Surface::*;
        Self([0; Surface::ALL])
            .with(
                &[
                    Solid,
                    Fence,
                    Leaves,
                    UnusableRail,
                    ClosedDoor,
                    IronDoor,
                    Powder,
                    Lava,
                    Harmful,
                ],
                -1,
            )
            .with(&[Water, WaterEdge, FireEdge, HarmfulEdge, Honey], 8)
            .with(&[Burning], 16)
            .with(&[NearDanger], 4)
    };
    pub const TIMID: Self = Self::USUAL
        .with(&[Surface::FireEdge], 16)
        .with(&[Surface::Burning], -1);

    pub const fn with(mut self, surfaces: &[Surface], cost: i8) -> Self {
        let mut i = 0;
        while i < surfaces.len() {
            self.0[surfaces[i] as usize] = cost;
            i += 1;
        }
        self
    }

    pub(crate) fn of(&self, surface: Surface) -> f32 {
        f32::from(self.0[surface as usize])
    }
}

/// In order: of the free ones a body takes up at once the last counts, and of
/// the closed ones the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Surface {
    Solid,
    Air,
    Ground,
    OpenDoor,
    Trapdoor,
    Powder,
    AbovePowder,
    Fence,
    Lava,
    Water,
    WaterEdge,
    Rail,
    UnusableRail,
    FireEdge,
    Burning,
    HarmfulEdge,
    Harmful,
    ClosedDoor,
    IronDoor,
    Leaves,
    Honey,
    Cocoa,
    Caution,
    AboveTrapdoor,
    /// Where only the far side of a wide body meets something it would avoid.
    NearDanger,
}

impl Surface {
    const ALL: usize = Self::NearDanger as usize + 1;
}

const CACHE_SIZE: usize = 2048;

#[derive(Clone, Copy)]
struct Cell {
    position: i64,
    raw: Surface,
    ground: Option<Surface>,
}

impl Cell {
    const EMPTY: Self = Self {
        position: i64::MIN,
        raw: Surface::Air,
        ground: None,
    };
}

/// A fixed-size world cache also serves adjacent mobs searching the same area.
#[derive(Default)]
pub(super) struct Cache {
    cells: Box<[Cell]>,
    revision: u64,
    #[cfg(test)]
    pub(super) full_clears: usize,
}

impl Cache {
    pub fn prepare(&mut self, terrain: &dyn Terrain) {
        let revision = terrain.surface_revision();
        if self.cells.is_empty() {
            // Initialise the surface table so every subsequent surface edit
            // in this dimension is classified and tracked for this cache.
            with_surfaces(|_| ());
            self.cells = vec![Cell::EMPTY; CACHE_SIZE].into_boxed_slice();
            self.revision = revision;
            return;
        }
        if self.revision == revision {
            return;
        }
        match terrain.surface_changes_since(self.revision) {
            TerrainChanges::None => {}
            TerrainChanges::Exact(head, tail) => {
                let mut blocks = 0usize;
                let mut chunks = 0usize;
                for &entry in head.iter().chain(tail.iter()) {
                    match entry.change() {
                        TerrainChange::Block(_) => blocks += 1,
                        TerrainChange::Chunk(_) => chunks += 1,
                    }
                }
                // Clearing the whole 2,048-entry table beats probing many 3x3x3
                // neighbourhoods or scanning the table repeatedly.
                if blocks > 32 || chunks > 4 {
                    self.clear();
                } else {
                    for &entry in head.iter().chain(tail.iter()) {
                        match entry.change() {
                            TerrainChange::Block(pos) => self.invalidate_block(pos),
                            TerrainChange::Chunk(chunk) => self.invalidate_chunk(chunk),
                        }
                    }
                }
            }
            TerrainChanges::Overflow => self.clear(),
        }
        self.revision = revision;
    }

    fn clear(&mut self) {
        self.cells.fill(Cell::EMPTY);
        #[cfg(test)]
        {
            self.full_clears += 1;
        }
    }

    fn invalidate_block(&mut self, pos: BlockPos) {
        // A cell's cached ground surface reads the block below and a 3x3x3
        // hazard neighbourhood, so any block edit only affects cells within 1.
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let position = shift(pos, dx, dy, dz).packed();
                    let cell = &mut self.cells[Self::index(position)];
                    if cell.position == position {
                        if dx == 0 && dy == 0 && dz == 0 {
                            *cell = Cell::EMPTY;
                        } else {
                            cell.ground = None;
                        }
                    }
                }
            }
        }
    }

    fn invalidate_chunk(&mut self, chunk: ChunkPos) {
        let min_x = chunk.x * 16 - 1;
        let max_x = chunk.x * 16 + 16;
        let min_z = chunk.z * 16 - 1;
        let max_z = chunk.z * 16 + 16;
        for cell in &mut self.cells {
            if cell.position == i64::MIN {
                continue;
            }
            let pos = BlockPos::from_packed(cell.position);
            if (min_x..=max_x).contains(&pos.x) && (min_z..=max_z).contains(&pos.z) {
                *cell = Cell::EMPTY;
            }
        }
    }

    fn index(position: i64) -> usize {
        let key = position as u64;
        let mixed = (key ^ (key >> 33)).wrapping_mul(0xff51afd7ed558ccd);
        ((mixed ^ (mixed >> 33)) as usize) & (CACHE_SIZE - 1)
    }

    fn get(&mut self, terrain: &dyn Terrain, pos: BlockPos) -> Cell {
        let position = pos.packed();
        let cell = &mut self.cells[Self::index(position)];
        if cell.position != position {
            *cell = Cell {
                position,
                raw: classify(terrain.block(pos)),
                ground: None,
            };
        }
        *cell
    }

    fn store_surface(&mut self, pos: BlockPos, raw: Surface, ground: Surface) {
        let position = pos.packed();
        self.cells[Self::index(position)] = Cell {
            position,
            raw,
            ground: Some(ground),
        };
    }
}

impl View<'_> {
    /// Whether water is open, or beside something solid.
    fn waters(&mut self, at: BlockPos) -> Surface {
        if let Some(known) = self.cells.get(self.terrain, at).ground {
            return known;
        }
        let beside = |face| self.raw(relative(at, face)) == Surface::Solid;
        let surface = if DIRECTIONS_3D.into_iter().any(beside) {
            Surface::WaterEdge
        } else {
            Surface::Water
        };
        self.cells.store_surface(at, Surface::Water, surface);
        surface
    }

    fn raw(&mut self, pos: BlockPos) -> Surface {
        self.cells.get(self.terrain, pos).raw
    }

    pub(super) fn surface(&mut self, pos: BlockPos) -> Surface {
        let Cell { raw, ground, .. } = self.cells.get(self.terrain, pos);
        if raw != Surface::Air || pos.y <= MIN_Y {
            return raw;
        }
        if let Some(ground) = ground {
            return ground;
        }
        let ground = match self.raw(shift(pos, 0, -1, 0)) {
            Surface::Air | Surface::Water | Surface::Lava => Surface::Air,
            Surface::Burning => Surface::Burning,
            Surface::Harmful => Surface::Harmful,
            Surface::Powder => Surface::AbovePowder,
            Surface::Trapdoor => Surface::AboveTrapdoor,
            Surface::Honey => Surface::Honey,
            Surface::Caution => Surface::Caution,
            _ => self.hazard_near(pos),
        };
        self.cells.store_surface(pos, raw, ground);
        ground
    }

    fn hazard_near(&mut self, pos: BlockPos) -> Surface {
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    if x == 0 && z == 0 {
                        continue;
                    }
                    match self.raw(shift(pos, x, y, z)) {
                        Surface::Harmful => return Surface::HarmfulEdge,
                        Surface::Burning | Surface::Lava => return Surface::FireEdge,
                        Surface::Water => return Surface::WaterEdge,
                        Surface::Caution => return Surface::Caution,
                        _ => {}
                    }
                }
            }
        }
        Surface::Ground
    }
}

thread_local! {
    // Only the game thread navigates. Keep one lazy table across dimensions
    // and release it when that thread swaps the tags.
    static SURFACES: RefCell<OnceCell<Box<[Surface]>>> = const { RefCell::new(OnceCell::new()) };
}

fn with_surfaces<T>(read: impl FnOnce(&[Surface]) -> T) -> T {
    SURFACES.with_borrow(|cell| read(cell.get_or_init(|| per_state(BLOCK_STATE_COUNT, work_out))))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn reset_surfaces() {
    SURFACES.with_borrow_mut(|cell| {
        cell.take();
    });
}

/// Whether `old` and `new` classify as different ground pathfinding surfaces.
///
/// Returns `false` until the first search builds the table, so worlds without
/// navigating mobs pay no heap for it.
pub fn surface_changed(old: BlockState, new: BlockState) -> bool {
    SURFACES.with_borrow(|cell| {
        cell.get()
            .is_some_and(|table| table[usize::from(old.0)] != table[usize::from(new.0)])
    })
}

/// One entry per state id below `count`. The count is a `u32` because the
/// registry may fill all 65,536 ids a `BlockState` holds, and that count
/// doesn't fit a `u16` itself.
fn per_state<T>(count: u32, f: impl FnMut(BlockState) -> T) -> Box<[T]> {
    (0..count)
        .map(|id| BlockState(u16::try_from(id).expect("block state ids fit a u16")))
        .map(f)
        .collect()
}

fn classify(state: BlockState) -> Surface {
    with_surfaces(|table| table[usize::from(state.0)])
}

fn work_out(state: BlockState) -> Surface {
    let tagged = |state: BlockState, tag: TagKey| tag.contains(state.block().0);
    let data = state.data();
    if tagged(state, tags::block::PATHFINDING_OPEN) {
        return Surface::Air;
    }
    if tagged(state, tags::block::PATHFINDING_LEAVES) {
        return Surface::Leaves;
    }
    let id = state.block();
    if tagged(state, tags::block::PATHFINDING_DAMAGING) {
        return Surface::Harmful;
    }
    if [
        block::FIRE,
        block::SOUL_FIRE,
        block::MAGMA_BLOCK,
        block::LAVA_CAULDRON,
    ]
    .iter()
    .any(|s| s.block() == id)
        || ([block::CAMPFIRE, block::SOUL_CAMPFIRE]
            .iter()
            .any(|s| s.block() == id)
            && state.get(property::LIT) == Some(true))
    {
        return Surface::Burning;
    }
    if tagged(state, tags::block::PATHFINDING_STICKY) {
        return Surface::Honey;
    }
    if physics::is_full_block(state) {
        return Surface::Solid;
    }
    if tagged(state, tags::block::PATHFINDING_POWDER_SNOW) {
        return Surface::Powder;
    }
    if tagged(state, tags::block::PATHFINDING_AVOID_IN_AIR) {
        return Surface::Cocoa;
    }
    if tagged(state, tags::block::PATHFINDING_DAMAGE_CAUTIOUS) {
        return Surface::Caution;
    }

    let fluid = data.fluid;
    if fluid.is_lava() {
        return Surface::Lava;
    }
    if tagged(state, tags::block::PATHFINDING_DROP_DOWN) {
        return Surface::Trapdoor;
    }
    if tagged(state, tags::block::DOORS) {
        return if state.get(property::OPEN) == Some(true) {
            Surface::OpenDoor
        } else if state.block().name().starts_with("minecraft:iron_") {
            Surface::IronDoor
        } else {
            Surface::ClosedDoor
        };
    }
    if tagged(state, tags::block::PATHFINDING_RAILS) {
        return Surface::Rail;
    }
    if tagged(state, tags::block::FENCES)
        || tagged(state, tags::block::WALLS)
        || (tagged(state, tags::block::FENCE_GATES) && state.get(property::OPEN) == Some(false))
    {
        return Surface::Fence;
    }
    if !data.is_land_passable() {
        Surface::Solid
    } else if !fluid.is_empty() {
        Surface::Water
    } else {
        Surface::Air
    }
}

/// Where a step to the side ends up.
#[derive(Clone, Copy)]
struct Landing {
    at: BlockPos,
    cost: f32,
    /// It takes a jump, so there is no cutting the corner past it.
    jumps: bool,
}

/// The height to stand at in a cell, which can hang over an edge.
fn floor(terrain: &dyn Terrain, pos: BlockPos) -> f64 {
    if terrain.block(shift(pos, 0, -1, 0)).data().is_air() {
        return f64::from(pos.y);
    }
    footing(terrain, pos)
}

/// The top of whatever is under a cell, or the bottom of the cell below it.
fn footing(terrain: &dyn Terrain, pos: BlockPos) -> f64 {
    let below = terrain.block(shift(pos, 0, -1, 0)).data().collision;
    let top = below.boxes().iter().map(|b| b.max[1]).fold(0.0, f64::max);
    f64::from(pos.y - 1) + top
}

impl Ground {
    /// What a step onto a surface costs while it plans.
    fn price(&self, surface: Surface) -> f32 {
        let special = self.afloat.as_ref().and_then(|_| Afloat::cost(surface));
        special.unwrap_or_else(|| self.costs.of(surface))
    }

    /// What it makes of one cell.
    fn cell(&self, view: &mut View<'_>, at: BlockPos) -> Surface {
        let surface = view.surface(at);
        let Some(afloat) = &self.afloat else {
            return surface;
        };
        if afloat
            .over
            .is_some_and(|tag| tag.contains(view.terrain.block(shift(at, 0, -1, 0)).block().0))
        {
            return Surface::Air;
        }
        if surface == Surface::Water {
            return view.waters(at);
        }
        surface
    }

    pub(super) fn surface(&self, view: &mut View<'_>, mob: &Mob, pos: BlockPos) -> Surface {
        if !(MIN_Y..=TOP).contains(&pos.y) || !view.loaded(pos) {
            return Surface::Solid;
        }
        let [width, height, _] = mob.dimensions();
        let width = (width + 1.0).floor() as i32;
        let height = (height + 1.0).floor() as i32;
        let own = self.cell(view, pos);
        let mut worst = own;
        let mut closed: Option<Surface> = None;
        let mut derails = false;
        for x in 0..width {
            for z in 0..width {
                for y in 0..height {
                    let part = shift(pos, x, y, z);
                    if (x != 0 || z != 0) && !view.loaded(part) {
                        return Surface::Solid;
                    }
                    let mut surface = if part == pos {
                        own
                    } else {
                        self.cell(view, part)
                    };
                    if surface == Surface::Fence {
                        return surface;
                    }
                    if surface == Surface::Rail {
                        let start = block_at(mob.pos);
                        derails |= view.raw(start) != Surface::Rail
                            && view.raw(shift(start, 0, -1, 0)) != Surface::Rail;
                    }
                    if surface == Surface::ClosedDoor
                        && (self.open_doors
                            || (mob.ty.hooks.breaks_doors && mob.flags.breaks_doors())
                            || mob.ty.hooks.opens_doors.is_some_and(|opens| opens(mob)))
                    {
                        surface = Surface::OpenDoor;
                    }
                    let cost = self.price(surface);
                    if cost < 0.0 {
                        closed = Some(closed.map_or(surface, |first| first.min(surface)));
                    } else if (cost, surface) > (self.price(worst), worst) {
                        worst = surface;
                    }
                }
            }
        }
        if derails {
            return Surface::UnusableRail;
        }
        if let Some(closed) = closed {
            return closed;
        }
        let cost = self.price(worst);
        if width > 1 && cost > self.price(own).max(self.price(Surface::NearDanger)) {
            Surface::NearDanger
        } else if width == 1 && own == Surface::Air && cost == 0.0 {
            Surface::Air
        } else {
            worst
        }
    }

    /// How high it is in a cell while it plans.
    fn height(&self, terrain: &dyn Terrain, at: BlockPos) -> f64 {
        if self.float && classify(terrain.block(at)) == Surface::Water {
            f64::from(at.y) + 0.5
        } else {
            footing(terrain, at)
        }
    }

    /// The lowest wet cell below one that is.
    fn sea_bed(&self, view: &mut View<'_>, mob: &Mob, mut at: BlockPos) -> BlockPos {
        while at.y > MIN_Y && self.surface(view, mob, shift(at, 0, -1, 0)) == Surface::Water {
            at.y -= 1;
        }
        at
    }

    /// Where a step to the side ends up. It can be somewhere the mob won't go,
    /// such as lava, which still leaves room to cut the corner. It gets no
    /// higher than `highest`, and the last leg of the way there goes `(dx, dz)`.
    fn landing(
        &self,
        view: &mut View<'_>,
        mob: &Mob,
        highest: f64,
        at: BlockPos,
        (dx, dz): (i32, i32),
        can_jump: bool,
    ) -> Option<Landing> {
        let walk = |at, surface| {
            Some(Landing {
                at,
                cost: self.price(surface),
                jumps: false,
            })
        };
        let height_of = |at| self.height(view.terrain, at);
        // Nothing underfoot reaches more than half a block into a cell.
        if f64::from(at.y) + 0.5 > highest && height_of(at) > highest {
            return None;
        }
        let surface = self.surface(view, mob, at);
        match surface {
            Surface::Air => {
                for drop in 1..=MAX_DROP {
                    let below = shift(at, 0, -drop, 0);
                    let surface = self.surface(view, mob, below);
                    if surface != Surface::Air {
                        return walk(below, surface);
                    }
                }
                None
            }
            Surface::Water if !self.float && self.price(surface) >= 0.0 => {
                walk(self.sea_bed(view, mob, at), surface)
            }
            _ if self.price(surface) >= 0.0 => walk(at, surface),
            Surface::Fence
            | Surface::Trapdoor
            | Surface::Powder
            | Surface::ClosedDoor
            | Surface::IronDoor
            | Surface::UnusableRail => None,
            _ if can_jump => {
                let above = shift(at, 0, 1, 0);
                let over = self.surface(view, mob, above);
                if over == Surface::Water && surface == over && !self.float {
                    // Two deep, and one that shuns water walks right in.
                    return (height_of(above) <= highest).then(|| Landing {
                        at: self.sea_bed(view, mob, at),
                        cost: 0.0,
                        jumps: false,
                    });
                }
                if self.price(over) < 0.0 || height_of(above) > highest {
                    return None;
                }
                if over == Surface::Air {
                    // A pool level with it, that only another already in it
                    // would step into.
                    return Some(Landing {
                        at,
                        cost: self.price(surface),
                        jumps: true,
                    });
                }
                let [width, height, _] = mob.dimensions();
                let before = shift(at, -dx, 0, -dz);
                let [x, _, z] = self.waypoint(view.terrain, mob, before);
                // It needs the room above the cell it jumps from, down to
                // whatever fills that cell. As in vanilla, a wide one doesn't
                // look and none does before anything but plain ground.
                let clearance = Aabb {
                    min: [
                        x - width / 2.0,
                        footing(view.terrain, shift(before, 0, 1, 0)) + 0.001,
                        z - width / 2.0,
                    ],
                    max: [
                        x + width / 2.0,
                        height_of(above) + height - 0.002,
                        z + width / 2.0,
                    ],
                };
                let looks = width < 1.0 && over == Surface::Ground;
                (!looks || !physics::is_stuck(view.terrain, &clearance)).then_some(Landing {
                    at: above,
                    cost: self.price(over),
                    jumps: true,
                })
            }
            Surface::Water if !self.float => {
                let bottom = self.sea_bed(view, mob, at);
                (bottom != at).then_some(Landing {
                    at: bottom,
                    cost: 0.0,
                    jumps: false,
                })
            }
            _ => None,
        }
    }

    fn random_point(
        &self,
        view: &mut View<'_>,
        mob: &Mob,
        at: BlockPos,
        avoid_water: bool,
    ) -> Option<BlockPos> {
        let at = self.project(view, at)?;
        let surface = self.surface(view, mob, at);
        (surface != Surface::Air
            && self.costs.of(surface) == 0.0
            && (!avoid_water
                || view.terrain.block(at).data().fluid.is_empty()
                || mob.ty.hooks.lava_walker && physics::is_lava(view.terrain.block(at))))
        .then_some(at)
    }
}

impl Navigation for Ground {
    fn can_plan(&self, terrain: &dyn Terrain, mob: &Mob) -> bool {
        mob.on_ground || physics::fluid_over(terrain, mob.pos).is_some()
    }

    fn start(&self, view: &mut View<'_>, mob: &Mob) -> Option<BlockPos> {
        let mut at = block_at([mob.pos[0], mob.pos[1] + 0.5, mob.pos[2]]);
        if self.float && physics::in_water(view.terrain, mob.pos) {
            at = block_at(mob.pos);
            while at.y < TOP && view.raw(shift(at, 0, 1, 0)) == Surface::Water {
                at.y += 1;
            }
        } else if !mob.on_ground {
            // Adrift, it sets off from the bed below. Lava counts as one.
            at = block_at(mob.pos);
            if view.terrain.block(at).data().is_land_passable() {
                while at.y > MIN_Y
                    && view
                        .terrain
                        .block(shift(at, 0, -1, 0))
                        .data()
                        .is_land_passable()
                {
                    at.y -= 1;
                }
            } else {
                at.y += 1;
            }
        }
        if mob.ty.hooks.lava_walker && view.raw(block_at(mob.pos)) == Surface::Lava {
            at = block_at(mob.pos);
            while at.y < TOP && view.raw(shift(at, 0, 1, 0)) == Surface::Lava {
                at.y += 1;
            }
        }
        if !view.loaded(at) || !(MIN_Y..=TOP).contains(&at.y) {
            return None;
        }
        let surface = self.surface(view, mob, at);
        if surface != Surface::Air && self.price(surface) >= 0.0 {
            return Some(at);
        }
        let bounds = mob.bbox();
        for x in [bounds.min[0], bounds.max[0]] {
            for z in [bounds.min[2], bounds.max[2]] {
                let corner = block_at([x, f64::from(at.y), z]);
                let surface = self.surface(view, mob, corner);
                if surface != Surface::Air && self.price(surface) >= 0.0 {
                    return Some(corner);
                }
            }
        }
        Some(at)
    }

    fn project(&self, view: &mut View<'_>, mut target: BlockPos) -> Option<BlockPos> {
        if !view.loaded(target) || !(MIN_Y..=TOP).contains(&target.y) {
            return None;
        }
        if view.terrain.block(target).data().is_air() {
            let start = target;
            while target.y > MIN_Y && view.terrain.block(shift(target, 0, -1, 0)).data().is_air() {
                target.y -= 1;
            }
            if target.y == MIN_Y && view.terrain.block(shift(target, 0, -1, 0)).data().is_air() {
                target = shift(start, 0, 1, 0);
                while target.y <= TOP && view.terrain.block(target).data().is_air() {
                    target.y += 1;
                }
            }
        }
        while target.y <= TOP && view.terrain.block(target).data().is_solid() {
            target.y += 1;
        }
        (target.y <= TOP).then_some(target)
    }

    fn length(&self, from: BlockPos, mut to: BlockPos) -> f32 {
        if self.level {
            to.y = from.y;
        }
        distance(from, to)
    }

    fn place_blocked(
        &self,
        view: &mut View<'_>,
        mob: &Mob,
        start: BlockPos,
        target: BlockPos,
    ) -> bool {
        // Sinking can waive the landing cost, swimming adds vertical edges
        // and a wet evaluator can use different prices altogether.
        if !self.float || self.afloat.is_some() || self.wet.is_some() {
            return false;
        }
        // Otherwise every landing (including jumps and drops) charges the
        // destination surface. Only a stranded mob can take a negative edge,
        // so one starting on an allowed surface can never become stranded.
        let mut blocked = |at| self.price(self.surface(view, mob, at)) < 0.0;
        blocked(target)
            && DIRECTIONS_3D
                .into_iter()
                .all(|face| blocked(relative(target, face)))
            && !blocked(start)
    }

    fn edges(&self, view: &mut View<'_>, mob: &Mob, from: BlockPos) -> Edges {
        if let Some(wet) = self.wet
            && physics::in_water(view.terrain, mob.pos)
        {
            return wet.edges(view, mob, from);
        }
        let mut edges = Edges::new();
        let own = self.surface(view, mob, from);
        let jump = self.price(self.surface(view, mob, shift(from, 0, 1, 0))) >= 0.0
            && own != Surface::Honey;
        let highest = self.height(view.terrain, from) + mob.step_height().max(1.125);
        // Somewhere it won't go is fine to one that is there already.
        let stranded = self.price(own) < 0.0;
        let sides = CARDINAL
            .map(|(x, z)| self.landing(view, mob, highest, shift(from, x, 0, z), (x, z), jump));
        edges.extend(
            sides
                .iter()
                .flatten()
                .map(|side| (side.at, side.cost))
                .filter(|&(_, cost)| cost >= 0.0 || stranded),
        );
        let width = mob.dimensions()[0];
        for i in 0..4 {
            let next = (i + 1) % 4;
            let (ax, az) = CARDINAL[i];
            let (bx, bz) = CARDINAL[next];
            let can_turn = match (sides[i], sides[next]) {
                (Some(a), Some(b)) => {
                    !a.jumps && !b.jumps && (width <= 1.0 || (a.cost <= 0.0 && b.cost <= 0.0))
                }
                // A drop too deep to land in still leaves space beside a
                // diagonal step. The destination must have its own landing.
                (Some(side), None) | (None, Some(side)) => {
                    let (dx, dz) = if sides[i].is_none() {
                        (ax, az)
                    } else {
                        (bx, bz)
                    };
                    !side.jumps
                        && (width <= 1.0 || side.cost <= 0.0)
                        && self.surface(view, mob, shift(from, dx, 0, dz)) == Surface::Air
                }
                (None, None) if width < 0.5 => {
                    self.surface(view, mob, shift(from, ax, 0, az)) == Surface::Fence
                        && self.surface(view, mob, shift(from, bx, 0, bz)) == Surface::Fence
                }
                _ => false,
            };
            if !can_turn {
                continue;
            }
            let at = shift(from, ax + bx, 0, az + bz);
            if let Some(corner) = self.landing(view, mob, highest, at, (ax, az), jump)
                && (corner.cost >= 0.0 || stranded)
            {
                edges.push((corner.at, corner.cost));
            }
        }
        if self.afloat.is_some() {
            // Up and down only through open water, and never down from a
            // trapdoor.
            let down = (own != Surface::Trapdoor).then_some(-1);
            for y in [1].into_iter().chain(down) {
                let at = shift(from, 0, y, 0);
                if let Some(next) = self.landing(view, mob, highest, at, (0, 0), jump)
                    && self.surface(view, mob, next.at) == Surface::Water
                {
                    edges.push((next.at, next.cost));
                }
            }
        }
        edges
    }

    fn waypoint(&self, terrain: &dyn Terrain, mob: &Mob, node: BlockPos) -> [f64; 3] {
        let offset = (mob.dimensions()[0] + 1.0).floor() / 2.0;
        let y = if mob.ty.hooks.lava_walker && physics::is_lava(terrain.block(node)) {
            f64::from(node.y) + physics::LAVA_FLOOR
        } else if self.float && classify(terrain.block(node)) == Surface::Water {
            f64::from(node.y) + 0.5
        } else {
            floor(terrain, node)
        };
        [f64::from(node.x) + offset, y, f64::from(node.z) + offset]
    }

    /// A wide mob aims for where its middle belongs but is there as soon as it
    /// is near the cell's own.
    fn passed(&self, mob: &Mob, node: BlockPos, _: [f64; 3]) -> bool {
        let node = [node.x, node.y, node.z].map(f64::from);
        mob.over_waypoint([node[0] + 0.5, node[1], node[2] + 0.5])
            && (mob.pos[1] - node[1]).abs() < 1.0
    }

    fn sample(&self, view: &mut View<'_>, mob: &Mob, rng: &mut Rng, panic: bool) -> Destinations {
        let mut water = Destinations::new();
        let start = block_at(mob.pos);
        if panic && mob.fire > 0 {
            'water: for distance in 1_i32..=11 {
                for y in -1_i32..=1 {
                    for x in -5_i32..=5 {
                        let z = distance - y.abs() - x.abs();
                        if !(0..=5).contains(&z) {
                            continue;
                        }
                        for dz in [z, -z] {
                            let at = shift(start, x, y, dz);
                            if view.raw(at) == Surface::Water && !water.contains(&at) {
                                water.push(at);
                                // Leave room for dry destinations if the water is cut off.
                                if water.len() == 4 {
                                    break 'water;
                                }
                            }
                        }
                    }
                }
            }
        }
        let wet = physics::in_water(view.terrain, mob.pos);
        let horizontal = if panic {
            5
        } else if wet {
            15
        } else {
            10
        };
        let vertical = if panic { 4 } else { 7 };
        let avoid_water = !panic && (wet || rng.next_f32() >= 0.001);
        let afloat = mob.ty.hooks.lava_walker && physics::is_lava(view.terrain.block(start));
        let ordinary = mob.ty.hooks.land_stroll != LandStroll::Other && !panic && !wet;
        let level = matches!(
            mob.ty.hooks.land_stroll,
            LandStroll::Level | LandStroll::RoamLevel
        ) || !avoid_water;
        let home = match mob.ty.hooks.comfort {
            Some(crate::entity::mob::Comfort::Home(block)) => Some(block),
            None if mob.ty.breeding.is_some() => Some(block::GRASS_BLOCK),
            _ => None,
        };
        let mut grass = Destinations::new();
        let mut other = Destinations::new();
        for _ in water.len()..10 {
            let at = shift(
                start,
                rng.between(-horizontal, horizontal) as i32,
                rng.between(-vertical, vertical) as i32,
                rng.between(-horizontal, horizontal) as i32,
            );
            if ordinary {
                if mob.ty.hooks.lava_walker {
                    // From land an air guess can drop onto exposed lava.
                    // Afloat, only guesses in the pool itself count.
                    let mut pool = at;
                    if !afloat && view.loaded(at) {
                        while pool.y > start.y - vertical as i32
                            && view.terrain.block(pool).data().is_air()
                        {
                            pool.y -= 1;
                        }
                    }
                    if pool != start
                        && physics::is_lava(view.terrain.block(pool))
                        && self.costs.of(self.surface(view, mob, pool)) == 0.0
                    {
                        return smallvec::smallvec![pool];
                    }
                    if afloat {
                        continue;
                    }
                }
                // A guess inside the floor can lead up to its surface. A
                // guess in mid-air cannot lead down to a platform below.
                let Some(surface) =
                    self.surfaces(view, mob, at, if level { 0 } else { vertical as i32 })
                else {
                    continue;
                };
                if !mob.ty.hooks.lava_walker
                    && home.is_none_or(|block| {
                        view.terrain.block(shift(surface, 0, -1, 0)).block() == block.block()
                    })
                {
                    return smallvec::smallvec![surface];
                }
                if other.is_empty() {
                    other.push(surface);
                }
                continue;
            }
            if let Some(at) = self.random_point(view, mob, at, avoid_water)
                && at != start
                && at.y.abs_diff(start.y) <= vertical as u32
            {
                if (mob.ty.hooks.lava_walker && physics::is_lava(view.terrain.block(at)))
                    || view.terrain.block(shift(at, 0, -1, 0)).block() == block::GRASS_BLOCK.block()
                {
                    grass.push(at);
                } else {
                    other.push(at);
                }
            }
        }
        water.extend(grass);
        water.extend(other);
        water
    }

    fn surfaces(
        &self,
        view: &mut View<'_>,
        mob: &Mob,
        guess: BlockPos,
        rise: i32,
    ) -> Option<BlockPos> {
        let start = block_at(mob.pos);
        let solid = |at| {
            let data = view.terrain.block(at).data();
            // Eight snow layers fill the cell but their collision stops one layer short.
            data.is_solid()
                || data.has_occlusion() && crate::block::is_full_block(data.occlusion.boxes())
        };
        if !view.loaded(guess)
            || !(MIN_Y..=TOP).contains(&guess.y)
            || (rise == 0 && solid(guess))
            || !solid(shift(guess, 0, -1, 0))
        {
            return None;
        }
        let mut at = guess;
        if rise > 0 {
            let top = TOP.min(start.y + rise);
            while solid(at) {
                if at.y >= top {
                    return None;
                }
                at.y += 1;
            }
        }
        let safe = at != start
            && self.costs.of(self.surface(view, mob, at)) == 0.0
            && view.terrain.block(at).data().fluid.is_empty();
        safe.then_some(at)
    }

    fn step_height(&self) -> f64 {
        self.step_height
    }

    fn floats(&self) -> bool {
        self.float
    }

    #[cfg(test)]
    fn ground(&self) -> Option<&Ground> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::physics::tests::Grid;

    #[test]
    fn surface_table_covers_a_full_state_registry() {
        // docs/extensibility.md allows mods to fill every u16 id.
        let table = per_state(1 << 16, |state| state.0);
        assert_eq!(table.len(), 1 << 16);
        assert_eq!(table.last(), Some(&u16::MAX));
    }

    #[test]
    fn path_costs_match_vanilla_hazards_and_partial_blocks() {
        use Surface::*;

        for (block, inside, above, beside) in [
            (block::STONE, Solid, Ground, Ground),
            (block::WATER, Water, Air, WaterEdge),
            (block::LAVA, Lava, Air, FireEdge),
            (block::FIRE, Burning, Burning, FireEdge),
            (block::MAGMA_BLOCK, Burning, Burning, FireEdge),
            (block::CACTUS, Harmful, Harmful, HarmfulEdge),
            (block::SWEET_BERRY_BUSH, Harmful, Harmful, HarmfulEdge),
            (block::POWDER_SNOW, Powder, AbovePowder, Ground),
            (block::WITHER_ROSE, Caution, Caution, Caution),
            (block::SULFUR_SPIKE, Caution, Caution, Caution),
            (block::ICICLE, Caution, Caution, Caution),
            (block::ICE_CRYSTAL, Ground, Air, Ground),
            (block::BRITTLE_ICE, Solid, Ground, Ground),
            (block::OAK_FENCE, Fence, Ground, Ground),
            (block::OAK_TRAPDOOR, Trapdoor, AboveTrapdoor, Ground),
            (block::OAK_LEAVES, Leaves, Ground, Ground),
            (block::HONEY_BLOCK, Honey, Honey, Ground),
            (block::OAK_SLAB, Solid, Ground, Ground),
            (block::RAIL, Rail, Ground, Ground),
        ] {
            let mut terrain = Grid::floor(block::STONE, 79);
            terrain.0.insert((1, 80, 0), block);
            let mut finder = SearchScratch::default();
            let mut view = finder.view(&terrain);
            assert_eq!(view.surface(BlockPos::new(1, 80, 0)), inside);
            assert_eq!(view.surface(BlockPos::new(1, 81, 0)), above);
            assert_eq!(view.surface(BlockPos::new(0, 80, 0)), beside);
        }
    }
}
