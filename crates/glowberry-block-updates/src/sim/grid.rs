//! Allocate only edited sections. Tick queues belong to columns, as on the server.
use super::Pos;
use crate::{
    MovingBlock,
    block::{BlockEntities, Blocks, Bounds, Host, Policy, Sky, fluid, vanilla::redstone},
    rng::Rng,
    scheduled::{BlockEvents, ChunkPos, ChunkTicks, Kind, MIN_Y, TickRun, TickStorage},
    sky,
};
use glowberry_data::{BlockState, block};
use glowberry_light::{Channel, ChunkLight, Height, LightWorld, LitChunk, Relighter};
use std::collections::{HashMap, HashSet};

pub(super) type Rules = &'static crate::block::Table<Grid>;
enum Section {
    Uniform(BlockState),
    Mixed {
        cells: Box<[BlockState; 4096]>,
        boundaries: u16,
    },
}

impl Default for Section {
    fn default() -> Self {
        Self::Uniform(block::AIR)
    }
}

impl Section {
    fn get(&self, index: usize) -> BlockState {
        match self {
            Self::Uniform(state) => *state,
            Self::Mixed { cells, .. } => cells[index],
        }
    }

    // Count changes between consecutive cells. A write touches at most two
    // boundaries, so even an out-of-order fill can release the array cheaply.
    fn set(&mut self, index: usize, state: BlockState) {
        if let Self::Uniform(previous) = *self {
            *self = Self::Mixed {
                cells: Box::new([previous; 4096]),
                boundaries: 0,
            };
        }
        let Self::Mixed { cells, boundaries } = self else {
            unreachable!()
        };
        for neighbour in [index.wrapping_sub(1), index + 1] {
            if let Some(&other) = cells.get(neighbour) {
                *boundaries -= u16::from(other != cells[index]);
                *boundaries += u16::from(other != state);
            }
        }
        cells[index] = state;
        if *boundaries == 0 {
            *self = Self::Uniform(state);
        }
    }
}

struct Column {
    sections: [Section; 24],
    light: ChunkLight,
    ticks: Option<Box<ChunkTicks>>,
}
impl LitChunk for Column {
    fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        self.sections[((y - MIN_Y) >> 4) as usize].get(((y as usize & 15) << 8) | (z << 4) | x)
    }
    fn is_section_empty(&self, section: usize) -> bool {
        matches!(self.sections[section], Section::Uniform(block::AIR))
    }
    fn may_emit_light(&self, section: usize) -> bool {
        !self.is_section_empty(section)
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
    pub rules: Rules,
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
    random: Rng,
    block_random: u64,
}
impl Grid {
    pub(super) fn new(bounds: Bounds, experimental: bool) -> Self {
        // Preserve the embedded world's seed order. The gameplay stream
        // drives coral and dripleaf, the 48-bit stream drives block actions.
        let mut seeds = Rng::seeded(42);
        Self {
            rules: {
                static TABLES: [std::sync::OnceLock<crate::block::Table<Grid>>; 2] =
                    [const { std::sync::OnceLock::new() }; 2];
                TABLES[usize::from(experimental)].get_or_init(|| {
                    let mut table =
                        crate::block::Table::vanilla(crate::block::vanilla::Family::behaviour);
                    if experimental {
                        table.enable_experimental_redstone();
                    }
                    table
                })
            },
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
            random: Rng::seeded(seeds.next_u64()),
            block_random: seeds.next_u64() ^ 0x5_deec_e66d,
        }
    }
    fn local_brightness(&self, pos: Pos, darken: u8) -> u8 {
        let Some(column) = self.columns.0.get(&ChunkPos::of_block(pos)) else {
            return 15_u8.saturating_sub(darken);
        };
        let x = (pos.x & 15) as usize;
        let z = (pos.z & 15) as usize;
        column
            .light
            .level(Channel::Sky, x, pos.y, z)
            .saturating_sub(darken)
            .max(column.light.level(Channel::Block, x, pos.y, z))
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
    fn brightness(&self, pos: Pos) -> u8 {
        self.local_brightness(pos, 0)
    }
    fn ambient_brightness(&self, pos: Pos) -> u8 {
        self.local_brightness(pos, self.sky_darken())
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
        let index = ((pos.y & 15) << 8) | ((pos.z & 15) << 4) | (pos.x & 15);
        column.sections[((pos.y - MIN_Y) >> 4) as usize].set(index as usize, state);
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
    fn tick_chunk_loaded(&self, at: ChunkPos) -> bool {
        self.columns.0.contains_key(&at)
    }
    fn ticks(&self, at: ChunkPos) -> Option<&ChunkTicks> {
        self.columns.0.get(&at)?.ticks.as_deref()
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
    fn block_rules(&self) -> &Self::Rules {
        &self.rules
    }
    type Random = ();
    type BlockRandom = u64;
    fn tip_age() -> u8 {
        thread_local! {
            static GROWTH: std::cell::RefCell<Rng> = {
                let mut seeds = Rng::seeded(42);
                // The world takes two seeds and the game takes one.
                for _ in 0..3 {
                    seeds.next_u64();
                }
                std::cell::RefCell::new(Rng::seeded(seeds.next_u64()))
            };
        }
        GROWTH.with_borrow_mut(|random| random.below(25) as u8)
    }
    fn block_roll(rng: &mut u64, n: i32) -> i32 {
        // The world's legacy generator takes high bits for powers of two
        // and rejects an incomplete final range for all other bounds.
        let bound = n as u64;
        loop {
            *rng = rng.wrapping_mul(0x5_deec_e66d).wrapping_add(11) & ((1 << 48) - 1);
            let bits = *rng >> 17;
            if bound.is_power_of_two() {
                return ((bits * bound) >> 31) as i32;
            }
            if bits < (1_u64 << 31) / bound * bound {
                return (bits % bound) as i32;
            }
        }
    }
    fn block_pitch_draw(rng: &mut u64) -> f32 {
        Self::block_roll(rng, 1 << 24) as f32 / (1 << 24) as f32
    }
    fn sound_pitch_draw(&mut self) -> f32 {
        self.random.next_f32()
    }
    fn coral_delay(&mut self) -> u32 {
        self.random.below(40)
    }
    fn block_random(&mut self) -> &mut u64 {
        &mut self.block_random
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
}

impl Policy for Grid {
    type Dispense = ();
}
