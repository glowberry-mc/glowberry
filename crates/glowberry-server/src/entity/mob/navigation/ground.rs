use std::sync::OnceLock;

use glowberry_data::{Aabb, BLOCK_STATE_COUNT, BlockState, TagKey, block, property, tags};

use super::*;
use crate::{
    entity::physics::{self, TerrainChange, TerrainChanges},
    world::chunk::{HEIGHT, MIN_Y},
};

const TOP: i32 = MIN_Y + HEIGHT - 1;
const CARDINAL: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

pub static FARM_GROUND: Ground = Ground {
    pass_open_doors: true,
    open_doors: false,
    float: true,
    avoids_water: false,
    max_drop: 3,
    step_height: 0.6,
};

pub static GOLEM_GROUND: Ground = Ground {
    step_height: 1.0,
    ..FARM_GROUND
};

/// Villagers walk through doors they can open by hand, opening them on the
/// way.
pub static VILLAGE_GROUND: Ground = Ground {
    pass_open_doors: true,
    open_doors: true,
    float: true,
    avoids_water: false,
    max_drop: 3,
    step_height: 0.6,
};

/// Endermen step up whole blocks and never plan a route through water.
pub static ENDER_GROUND: Ground = Ground {
    pass_open_doors: true,
    open_doors: false,
    float: true,
    avoids_water: true,
    max_drop: 3,
    step_height: 1.0,
};

pub struct Ground {
    pub pass_open_doors: bool,
    /// Whether closed doors that open by hand count as open.
    pub open_doors: bool,
    pub float: bool,
    /// Water is as closed to it as a wall, though it still floats if it
    /// ends up in some.
    pub avoids_water: bool,
    pub max_drop: i32,
    pub step_height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    Air,
    Ground,
    Solid,
    Fence,
    Leaves,
    Rail,
    UnusableRail,
    ClosedDoor,
    IronDoor,
    OpenDoor,
    Trapdoor,
    AboveTrapdoor,
    Powder,
    AbovePowder,
    Water,
    WaterEdge,
    Lava,
    Burning,
    FireEdge,
    Harmful,
    HarmfulEdge,
    Caution,
    Honey,
    Cocoa,
    /// Water to a mob that won't path through it.
    Shunned,
}

impl Surface {
    pub(super) fn penalty(self) -> f32 {
        match self {
            Self::Solid
            | Self::Fence
            | Self::Leaves
            | Self::UnusableRail
            | Self::ClosedDoor
            | Self::IronDoor
            | Self::Powder
            | Self::Lava
            | Self::Harmful
            | Self::Shunned => -1.0,
            Self::Water | Self::WaterEdge | Self::FireEdge | Self::HarmfulEdge | Self::Honey => 8.0,
            Self::Burning => 16.0,
            _ => 0.0,
        }
    }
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
            let _ = surfaces();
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

/// Every block state's surface, worked out on first use. A search reads
/// thousands of blocks, and a state's surface takes several tag lookups.
static SURFACES: OnceLock<Box<[Surface]>> = OnceLock::new();

fn surfaces() -> &'static [Surface] {
    SURFACES.get_or_init(|| per_state(BLOCK_STATE_COUNT, work_out))
}

/// Whether `old` and `new` classify as different ground pathfinding surfaces.
///
/// Returns `false` until the first search builds the table, so worlds without
/// navigating mobs pay no heap for it.
pub fn surface_changed(old: BlockState, new: BlockState) -> bool {
    let Some(table) = SURFACES.get() else {
        return false;
    };
    table[usize::from(old.0)] != table[usize::from(new.0)]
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
    surfaces()[usize::from(state.0)]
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

fn floor(terrain: &dyn Terrain, pos: BlockPos) -> f64 {
    let below = terrain.block(shift(pos, 0, -1, 0));
    if below.data().is_air() {
        return f64::from(pos.y);
    }
    let top = below
        .data()
        .collision
        .boxes()
        .iter()
        .map(|b| b.max[1])
        .fold(0.0, f64::max);
    f64::from(pos.y - 1) + top
}

impl Ground {
    fn surface(&self, view: &mut View<'_>, mob: &Mob, pos: BlockPos) -> Surface {
        if !(MIN_Y..=TOP).contains(&pos.y) || !view.loaded(pos) {
            return Surface::Solid;
        }
        let feet = self.surface_at(view, mob, pos);
        if feet == Surface::Rail {
            let start = block_at(mob.pos);
            if view.raw(start) != Surface::Rail && view.raw(shift(start, 0, -1, 0)) != Surface::Rail
            {
                return Surface::UnusableRail;
            }
        }
        let [width, height, _] = mob.dimensions();
        let width = (width + 1.0).floor() as i32;
        let height = (height + 1.0).floor() as i32;
        let mut worst = feet;
        let mut footing = Surface::Air;
        for x in 0..width {
            for z in 0..width {
                for y in 0..height {
                    let part = shift(pos, x, y, z);
                    if (x != 0 || z != 0) && !view.loaded(part) {
                        return Surface::Solid;
                    }
                    let mut surface = self.surface_at(view, mob, part);
                    if surface == Surface::ClosedDoor
                        && (self.open_doors
                            || (mob.ty.hooks.breaks_doors && mob.flags.breaks_doors())
                            || mob.ty.hooks.opens_doors.is_some_and(|opens| opens(mob)))
                    {
                        surface = Surface::OpenDoor;
                    }
                    if surface == Surface::OpenDoor && !self.pass_open_doors {
                        return Surface::Solid;
                    }
                    if surface == Surface::Water && self.avoids_water {
                        surface = Surface::Shunned;
                    }
                    if surface.penalty() < 0.0 {
                        return surface;
                    }
                    if surface.penalty() > worst.penalty() {
                        worst = surface;
                    }
                    if y == 0 && surface != Surface::Air {
                        footing = surface;
                    }
                }
            }
        }
        // Anything wide can stand on a ledge with the rest of it over the edge.
        if worst == Surface::Air {
            footing
        } else {
            worst
        }
    }

    fn surface_at(&self, view: &mut View<'_>, mob: &Mob, pos: BlockPos) -> Surface {
        let surface = view.surface(pos);
        if matches!(surface, Surface::Powder | Surface::AbovePowder)
            && mob.type_id.name() == crate::entity::mob::vanilla::frostbite::NAME
        {
            return Surface::Ground;
        }
        if mob.ty.hooks.ignores_bushes && matches!(surface, Surface::Harmful | Surface::HarmfulEdge)
        {
            return Surface::Ground;
        }
        if !mob.ty.hooks.lava_walker {
            return surface;
        }
        match surface {
            Surface::Lava if view.raw(shift(pos, 0, 1, 0)) != Surface::Lava => Surface::Ground,
            Surface::Water => Surface::Solid,
            Surface::FireEdge | Surface::Burning => Surface::Ground,
            _ => surface,
        }
    }

    fn landing(
        &self,
        view: &mut View<'_>,
        mob: &Mob,
        from: BlockPos,
        at: BlockPos,
        can_jump: bool,
    ) -> Option<(BlockPos, Surface)> {
        let surface = self.surface(view, mob, at);
        match surface {
            Surface::Air => {
                for drop in 1..=self.max_drop {
                    let below = shift(at, 0, -drop, 0);
                    let surface = self.surface(view, mob, below);
                    if surface != Surface::Air {
                        return (surface.penalty() >= 0.0).then_some((below, surface));
                    }
                }
                None
            }
            Surface::Water if !self.float => {
                let mut bottom = at;
                while bottom.y > MIN_Y
                    && self.surface(view, mob, shift(bottom, 0, -1, 0)) == Surface::Water
                {
                    bottom.y -= 1;
                }
                Some((bottom, surface))
            }
            _ if surface.penalty() >= 0.0 => Some((at, surface)),
            Surface::Fence
            | Surface::Powder
            | Surface::ClosedDoor
            | Surface::IronDoor
            | Surface::UnusableRail => None,
            _ if can_jump => {
                let above = shift(at, 0, 1, 0);
                let surface = self.surface(view, mob, above);
                let floor_height = |at| {
                    if mob.ty.hooks.lava_walker {
                        self.waypoint(view.terrain, mob, at)[1]
                    } else {
                        floor(view.terrain, at)
                    }
                };
                let rise = floor_height(above) - floor_height(from);
                if surface.penalty() < 0.0
                    || surface == Surface::Air
                    || rise > self.step_height.max(1.125)
                {
                    return None;
                }
                let [width, height, _] = mob.dimensions();
                let [x, y, z] = self.waypoint(view.terrain, mob, from);
                let clearance = Aabb {
                    min: [x - width / 2.0, y + 0.001, z - width / 2.0],
                    max: [x + width / 2.0, y + height + rise - 0.002, z + width / 2.0],
                };
                (!physics::is_stuck(view.terrain, &clearance)).then_some((above, surface))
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
            && surface.penalty() == 0.0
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
        if surface != Surface::Air && surface.penalty() >= 0.0 {
            return Some(at);
        }
        let bounds = mob.bbox();
        for x in [bounds.min[0], bounds.max[0]] {
            for z in [bounds.min[2], bounds.max[2]] {
                let corner = block_at([x, f64::from(at.y), z]);
                let surface = self.surface(view, mob, corner);
                if surface != Surface::Air && surface.penalty() >= 0.0 {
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

    fn edges(&self, view: &mut View<'_>, mob: &Mob, from: BlockPos) -> Edges {
        let mut edges = Edges::new();
        let jump = self.surface(view, mob, shift(from, 0, 1, 0)).penalty() >= 0.0
            && self.surface(view, mob, from) != Surface::Honey;
        let sides =
            CARDINAL.map(|(x, z)| self.landing(view, mob, from, shift(from, x, 0, z), jump));
        edges.extend(
            sides
                .iter()
                .flatten()
                .map(|&(pos, surface)| (pos, surface.penalty())),
        );
        let width = mob.dimensions()[0];
        for i in 0..4 {
            let next = (i + 1) % 4;
            let (ax, az) = CARDINAL[i];
            let (bx, bz) = CARDINAL[next];
            let can_turn = match (sides[i], sides[next]) {
                (Some((a, a_surface)), Some((b, b_surface))) => {
                    a.y <= from.y
                        && b.y <= from.y
                        && (width <= 1.0
                            || (a_surface.penalty() == 0.0 && b_surface.penalty() == 0.0))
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
            if let Some((pos, surface)) =
                self.landing(view, mob, from, shift(from, ax + bx, 0, az + bz), jump)
            {
                edges.push((pos, surface.penalty()));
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
    fn passed(&self, mob: &Mob, node: BlockPos, [_, y, _]: [f64; 3]) -> bool {
        mob.at_waypoint([f64::from(node.x) + 0.5, y, f64::from(node.z) + 0.5])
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
        let mut grass = Destinations::new();
        let mut other = Destinations::new();
        for _ in water.len()..10 {
            let at = shift(
                start,
                rng.between(-horizontal, horizontal) as i32,
                rng.between(-vertical, vertical) as i32,
                rng.between(-horizontal, horizontal) as i32,
            );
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

    fn surfaces(&self, view: &mut View<'_>, guess: BlockPos) -> Option<BlockPos> {
        let solid = |at| view.terrain.block(at).data().is_solid();
        if !view.loaded(guess)
            || !(MIN_Y..=TOP).contains(&guess.y)
            || !solid(shift(guess, 0, -1, 0))
        {
            return None;
        }
        let up = (0..=TOP - guess.y).find(|&up| !solid(shift(guess, 0, up, 0)))?;
        let at = shift(guess, 0, up, 0);
        let safe =
            view.surface(at).penalty() == 0.0 && view.terrain.block(at).data().fluid.is_empty();
        safe.then_some(at)
    }

    fn step_height(&self) -> f64 {
        self.step_height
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
