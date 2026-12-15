//! Allocate only edited sections. Tick queues belong to columns, as on the server.
use super::Pos;
use crate::{
    MovingBlock,
    block::{
        Behaviour, BlockEntities, BlockWorld, Blocks, Bounds, Host, ItemPlacement, Registry, Sky,
        Support, SupportShape, flags, fluid, shape,
        vanilla::{self, redstone},
    },
    scheduled::{BlockEvents, ChunkPos, ChunkTicks, Kind, MIN_Y, TickRun, TickStorage},
    sky,
};
use glowberry_data::{BlockState, ItemId, StaticRegistry, block, property::Direction};
use glowberry_light::{Channel, ChunkLight, Height, LightWorld, LitChunk, Relighter};
use std::collections::{HashMap, HashSet};

pub(super) struct Rules {
    families: Vec<&'static Behaviour<Grid>>,
}
impl Rules {
    pub(super) fn new() -> Self {
        let blocks = StaticRegistry::get("minecraft:block").unwrap();
        let families = blocks
            .entries
            .iter()
            .map(|id| {
                let name = id.trim_start_matches("minecraft:");
                redstone::family(name).unwrap_or(match name {
                    "torch" | "soul_torch" | "copper_torch" => &Behaviour::TORCH,
                    "wall_torch" | "soul_wall_torch" | "copper_wall_torch" => {
                        &Behaviour::WALL_TORCH
                    }
                    _ if name.ends_with("_door") => &Behaviour::DOOR,
                    _ if name.ends_with("_trapdoor") => &Behaviour::TRAPDOOR,
                    _ if name.ends_with("_fence_gate") => &Behaviour::FENCE_GATE,
                    "sand" | "red_sand" | "gravel" | "suspicious_sand" | "suspicious_gravel"
                    | "anvil" | "chipped_anvil" | "damaged_anvil" => &Behaviour::GRAVITY,
                    _ if name.ends_with("_concrete_powder") => &Behaviour::CONCRETE_POWDER,
                    "hopper" => &Behaviour::HOPPER,
                    "rail" | "powered_rail" | "detector_rail" | "activator_rail" => {
                        &Behaviour::RAIL
                    }
                    "barrel" => &Behaviour::LOOKING_AWAY,
                    "end_rod" => &Behaviour::CLICKED_FACE,
                    _ => &Behaviour::DEFAULT,
                })
            })
            .collect();
        Self { families }
    }
}
impl Registry<Grid> for Rules {
    fn behaviour(&self, state: BlockState) -> &'static Behaviour<Grid> {
        self.families[usize::from(state.block().0)]
    }
    fn item(&self, item: ItemId) -> ItemPlacement {
        vanilla::item_placement(item, self.families.len())
    }
    fn is_door(&self, state: BlockState) -> bool {
        state.block().name().ends_with("_door")
    }
    fn is_fire(&self, state: BlockState) -> bool {
        matches!(
            state.block().name(),
            "minecraft:fire" | "minecraft:soul_fire"
        )
    }
    fn counts_as_solid(&self, state: BlockState) -> bool {
        vanilla::forced_solid(state.block().name().trim_start_matches("minecraft:"))
            .unwrap_or_else(|| shape::solid_by_shape(state))
    }
    fn face_supports(&self, state: BlockState, face: Direction, support: Support) -> bool {
        match vanilla::support(state.block().name().trim_start_matches("minecraft:"))
            .unwrap_or(SupportShape::Collision)
        {
            SupportShape::Collision => {
                shape::face_supports(state.data().collision.boxes(), face, support)
            }
            SupportShape::Full => true,
            SupportShape::Empty => false,
            SupportShape::Custom(boxes) => shape::face_supports(&boxes(state), face, support),
        }
    }
}
struct Column {
    sections: [Option<Box<[BlockState; 4096]>>; 24],
    light: ChunkLight,
    ticks: Option<Box<ChunkTicks>>,
}
impl LitChunk for Column {
    fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        self.sections[((y - MIN_Y) >> 4) as usize]
            .as_ref()
            .map_or(block::AIR, |states| {
                states[((y as usize & 15) << 8) | (z << 4) | x]
            })
    }
    fn is_section_empty(&self, section: usize) -> bool {
        self.sections[section].is_none()
    }
    fn may_emit_light(&self, section: usize) -> bool {
        self.sections[section].is_some()
    }
    fn light(&self) -> &ChunkLight {
        &self.light
    }
    fn light_mut(&mut self) -> &mut ChunkLight {
        &mut self.light
    }
}
#[derive(Default)]
struct Columns(HashMap<ChunkPos, Column>);
impl LightWorld for Columns {
    type Chunk = Column;
    fn chunk(&self, x: i32, z: i32) -> Option<&Column> {
        self.0.get(&ChunkPos { x, z })
    }
    fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Column> {
        self.0.get_mut(&ChunkPos { x, z })
    }
}

pub(super) struct Grid {
    pub bounds: Bounds,
    columns: Columns,
    light: Relighter,
    pub time: i64,
    order: i64,
    pub handling: bool,
    run: TickRun,
    events: BlockEvents,
    ticking: HashSet<ChunkPos>,
    toggles: Vec<(Pos, i64)>,
    comparators: HashMap<Pos, u8>,
    carriers: HashMap<Pos, MovingBlock>,
    pub moving: Vec<Pos>,
    pub detectors: Vec<Pos>,
    pub writes: Vec<(u64, Pos, BlockState)>,
    random: (),
}
impl Grid {
    pub(super) fn new(bounds: Bounds) -> Self {
        Self {
            bounds,
            columns: Columns::default(),
            light: Relighter::new(Height::OVERWORLD),
            time: 0,
            order: 0,
            handling: false,
            run: TickRun::default(),
            events: BlockEvents::default(),
            ticking: HashSet::new(),
            toggles: Vec::new(),
            comparators: HashMap::new(),
            carriers: HashMap::new(),
            moving: Vec::new(),
            detectors: Vec::new(),
            writes: Vec::new(),
            random: (),
        }
    }
    #[cfg(test)]
    pub(super) fn chunk_count(&self) -> usize {
        self.columns.0.len()
    }
    pub(super) fn settle_light(&mut self) {
        self.light.drain(&mut self.columns);
        for [x, z] in self.light.changed_chunks() {
            if let Some(column) = self.columns.chunk_mut(x, z) {
                column.light.take_changed();
            }
        }
    }
}
impl Blocks<Grid> for Grid {
    fn access(&mut self) -> crate::block::level::Access<'_, Self> {
        crate::block::level::Access::Live(self)
    }
    fn world(&self) -> Option<&Grid> {
        Some(self)
    }
    fn world_mut(&mut self) -> Option<&mut Grid> {
        Some(self)
    }
    fn block(&self, pos: Pos) -> BlockState {
        if !self.bounds.contains(pos) {
            return block::VOID_AIR;
        }
        self.columns
            .0
            .get(&ChunkPos::of_block(pos))
            .map_or(block::AIR, |c| {
                c.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
            })
    }
    fn set_block(&mut self, pos: Pos, state: BlockState) -> Option<BlockState> {
        if !self.bounds.contains(pos) {
            return None;
        }
        let old = self.block(pos);
        if old == state {
            return Some(old);
        }
        let at = ChunkPos::of_block(pos);
        let column = self.columns.0.entry(at).or_insert_with(|| {
            self.light.chunk_loaded(at.x, at.z);
            Column {
                sections: Default::default(),
                light: ChunkLight::new(Height::OVERWORLD),
                ticks: None,
            }
        });
        let section = column.sections[((pos.y - MIN_Y) >> 4) as usize]
            .get_or_insert_with(|| Box::new([block::AIR; 4096]));
        section[(((pos.y & 15) << 8) | ((pos.z & 15) << 4) | (pos.x & 15)) as usize] = state;
        self.writes.push((self.time as u64, pos, state));
        if !glowberry_light::lights_alike(old, state) {
            self.light.block_changed(pos.x, pos.y, pos.z);
        }
        if old.block() != state.block() {
            if old.block() == block::COMPARATOR.block() {
                self.comparators.remove(&pos);
            }
            if old.block() == block::MOVING_PISTON.block() {
                self.carriers.remove(&pos);
            }
            if redstone::is_daylight_detector(state) && !self.detectors.contains(&pos) {
                self.detectors.push(pos);
            }
        }
        fluid::changed(self, pos, old, state);
        Some(old)
    }
}
impl Sky for Grid {
    fn sky_light(&self, pos: Pos) -> u8 {
        self.columns.0.get(&ChunkPos::of_block(pos)).map_or(0, |c| {
            c.light.level(
                Channel::Sky,
                (pos.x & 15) as usize,
                pos.y,
                (pos.z & 15) as usize,
            )
        })
    }
    fn sun_angle(&self) -> f32 {
        sky::sun_angle(self.time)
    }
    fn sky_darken(&self) -> u8 {
        sky::darken((self.time - 1).max(0), 0., 0.)
    }
}
impl TickStorage for Grid {
    fn ticks(&self, at: ChunkPos) -> Option<&Option<Box<ChunkTicks>>> {
        Some(&self.columns.0.get(&at)?.ticks)
    }
    fn edit_ticks(&mut self, at: ChunkPos) -> &mut Option<Box<ChunkTicks>> {
        &mut self.columns.0.get_mut(&at).unwrap().ticks
    }
    fn ticking(&self) -> &HashSet<ChunkPos> {
        &self.ticking
    }
    fn ticking_mut(&mut self) -> &mut HashSet<ChunkPos> {
        &mut self.ticking
    }
    fn ready(&self, _at: ChunkPos) -> bool {
        true
    }
    fn next_order(&mut self) -> i64 {
        let order = self.order;
        self.order += 1;
        order
    }
    fn game_time(&self) -> i64 {
        self.time
    }
    fn run(&self) -> &TickRun {
        &self.run
    }
    fn run_mut(&mut self) -> &mut TickRun {
        &mut self.run
    }
    fn events(&mut self) -> &mut BlockEvents {
        &mut self.events
    }
}
impl BlockEntities for Grid {
    fn comparator(&self, pos: Pos) -> Option<u8> {
        self.comparators.get(&pos).copied()
    }
    fn set_comparator(&mut self, pos: Pos, signal: u8) {
        self.comparators.insert(pos, signal);
    }
    fn moving_block(&self, pos: Pos) -> Option<MovingBlock> {
        self.carriers.get(&pos).copied()
    }
    fn start_moving(&mut self, pos: Pos, moving: MovingBlock) {
        self.carriers.insert(pos, moving);
        self.moving.push(pos);
    }
    fn advance_moving(&mut self, pos: Pos, moving: MovingBlock) {
        self.carriers.insert(pos, moving);
    }
    fn remove_moving(&mut self, pos: Pos) {
        self.carriers.remove(&pos);
    }
}
impl Host for Grid {
    type Entities<'a> = ();
    type Rules = Rules;
    type Random = ();
    type BlockRandom = ();
    type Dispense = ();
    fn block_random(&mut self) -> &mut () {
        &mut self.random
    }
    fn torch_toggles(&mut self) -> &mut Vec<(Pos, i64)> {
        &mut self.toggles
    }
    fn handling_tick(&self) -> bool {
        self.handling
    }
    fn bounds(&self) -> Option<Bounds> {
        Some(self.bounds)
    }
    fn schedule_fluid(&mut self, pos: Pos, state: BlockState) {
        let fluid = state.data().fluid;
        if fluid.is_water() || fluid.is_lava() {
            self.schedule_tick(
                Kind::Fluid,
                pos,
                fluid.kind().0,
                if fluid.is_water() { 5 } else { 30 },
                0,
            )
        }
    }
    fn waterlog(level: &mut BlockWorld<'_, Self>, pos: Pos, wet: BlockState) {
        level.set_block(
            pos,
            wet.with(glowberry_data::property::LIT, false)
                .unwrap_or(wet),
            flags::DEFAULT,
        );
    }
}
