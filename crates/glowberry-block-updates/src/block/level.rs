use std::collections::{BTreeSet, HashMap};

use glowberry_data::{Aabb, BlockId, FluidId, SoundEventId};
use glowberry_data::{
    BlockState, block,
    property::{LEVEL, WATERLOGGED},
};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockPos, Hand, LevelEvent, Sound},
};

use super::{Behaviour, DirectionExt, NEIGHBOUR_ORDER, NeighbourChange, relative};
use super::{Host, fluid};
use crate::scheduled::{ChunkPos, HEIGHT, MIN_Y};
use glowberry_data::property::Direction;

use super::orientation::{Frame, Start};
use super::redstone;
use super::vanilla::redstone::Structure;

/// What a block write does besides changing the block. Values match
/// vanilla's, which decide what reaches neighbours.
pub mod flags {
    /// Vanilla's direct neighbour notification flag. Shape updates have their own flag.
    pub const NOTIFY: u32 = 1;
    /// Send the change to clients.
    pub const SEND: u32 = 2;
    /// Leave the neighbours' shapes alone.
    pub const NO_RESHAPE: u32 = 16;
    /// A neighbour that breaks because of this drops nothing.
    pub const NO_DROPS: u32 = 32;
    /// A piston is moving the block, so it keeps quiet about coming and going.
    pub const MOVED: u32 = 64;
    /// Redstone wire keeps its shape through the shape updates this causes.
    pub const KEEP_WIRE_SHAPE: u32 = 128;
    /// The new block's own reaction to being written doesn't run.
    pub const NO_ON_WRITE: u32 = 512;
    pub const DEFAULT: u32 = NOTIFY | SEND;
    /// The block goes in as it is and nothing reacts, as a strict command asks.
    pub const STRICT: u32 = SEND | NO_RESHAPE | NO_ON_WRITE;
}

/// How far one write may ripple through shape updates before it stops, as in vanilla.
pub const RIPPLE_BUDGET: u32 = 512;

/// How many neighbour and shape updates one change may set off, vanilla's
/// default for `max-chained-neighbor-updates`.
const MAX_CHAINED_UPDATES: u32 = 1_000_000;

/// One neighbour's turn to hear about a change.
#[derive(Clone, Copy)]
enum Update {
    /// The neighbours of `pos` hear that it changed, one per step, skipping
    /// `skip`. `next` indexes [`fluid::NOTIFY_ORDER`].
    Neighbours {
        pos: BlockPos,
        skip: Option<Direction>,
        frame: Option<Frame>,
        next: u8,
        source: BlockId,
    },
    /// `pos` alone hears that a neighbour changed.
    Neighbour {
        pos: BlockPos,
        source: BlockId,
        frame: Option<Frame>,
    },
    /// Dust captures the receiver while collecting the walk. Another arm
    /// may change it before this call runs (the probe's open_* trapdoor).
    Wire {
        pos: BlockPos,
        state: BlockState,
        frame: Frame,
        source: BlockId,
    },
    /// `pos` hears that its neighbour towards `direction` became `neighbour`.
    Shape {
        pos: BlockPos,
        direction: Direction,
        neighbour: BlockState,
        flags: u32,
        limit: u32,
    },
}

const _: () = assert!(size_of::<Update>() == 24);

impl Update {
    fn pos(&self) -> BlockPos {
        match *self {
            Self::Neighbours { pos, .. }
            | Self::Neighbour { pos, .. }
            | Self::Wire { pos, .. }
            | Self::Shape { pos, .. } => pos,
        }
    }
}

/// Vanilla's neighbour updater. A block reacting to an update finishes
/// before the updates it caused begin, and those run before anything queued
/// earlier: depth first, but never re-entrant. Redstone depends on exactly
/// this order.
struct Updates {
    stack: Vec<Update>,
    /// Queued by the update that is running, in the order they were asked for.
    added: Vec<Update>,
    /// Updates since the stack was last empty. Zero means nothing is running.
    count: u32,
    /// How many can run before the rest are dropped.
    limit: u32,
    /// Where the first one was dropped, until the host asks.
    dropped: Option<BlockPos>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            stack: Vec::new(),
            added: Vec::new(),
            count: 0,
            limit: MAX_CHAINED_UPDATES,
            dropped: None,
        }
    }
}

/// Block changes waiting for the end of the tick, which is when vanilla sends
/// them, by chunk.
#[derive(Default)]
pub struct Changes {
    /// Chunks with any change, so their light gets rebuilt, and the changes
    /// clients need to see, as section y then section-relative position.
    pub chunks: HashMap<ChunkPos, BTreeSet<(i32, u16)>>,
    /// Kept between changes so the queue's storage is reused.
    updates: Updates,
    /// A piston's working lists, kept for the same reason.
    structure: Structure,
    /// Which wires hold the level they should, so the many updates that
    /// reach a wire nothing has changed for cost almost nothing.
    wires: SettledWires,
    #[cfg(test)]
    pub(crate) fans: Vec<(BlockId, Frame)>,
    #[cfg(test)]
    pub(crate) wire_calls: Vec<BlockPos>,
}

/// A wire's level follows from the blocks around it. One that has just
/// worked its level out would get the same answer until something it reads
/// changes: any change at all, or another wire's level changing close enough
/// to feed it. This remembers which wires are in that position.
///
/// It only ever skips a recalculation whose answer is already known, so the
/// order and content of every update stays as it was.
struct SettledWires {
    /// Counts the changes any wire might read: every one that isn't just a
    /// wire changing level.
    epoch: u32,
    /// Counts wire level changes. The last few are kept in `recent`.
    writes: u32,
    recent: [BlockPos; RECENT_WRITES],
    /// The wire, and the two counts when it settled.
    settled: [(BlockPos, u32, u32); SETTLED_WIRES],
}

const RECENT_WRITES: usize = 16;
const SETTLED_WIRES: usize = 256;

impl Default for SettledWires {
    fn default() -> Self {
        let nowhere = BlockPos::new(0, 0, 0);
        Self {
            epoch: 1,
            writes: 0,
            recent: [nowhere; RECENT_WRITES],
            settled: [(nowhere, 0, 0); SETTLED_WIRES],
        }
    }
}

impl SettledWires {
    fn slot(pos: BlockPos) -> usize {
        let hash = pos.x.wrapping_mul(31).wrapping_add(pos.y);
        hash.wrapping_mul(31).wrapping_add(pos.z) as usize % SETTLED_WIRES
    }

    fn wire_changed(&mut self, pos: BlockPos) {
        self.recent[self.writes as usize % RECENT_WRITES] = pos;
        self.writes = self.writes.wrapping_add(1);
    }

    fn clock(&self) -> (u32, u32) {
        (self.epoch, self.writes)
    }

    /// Settles the wire at `pos` if all that happened since `before` is
    /// its own level changing, when `changed` says it did.
    fn settle(&mut self, pos: BlockPos, before: (u32, u32), changed: bool) {
        let expected = (before.0, before.1.wrapping_add(u32::from(changed)));
        if self.clock() == expected {
            self.settled[Self::slot(pos)] = (pos, self.epoch, self.writes);
        }
    }

    fn is_settled(&self, pos: BlockPos) -> bool {
        let (wire, epoch, writes) = self.settled[Self::slot(pos)];
        let since = self.writes.wrapping_sub(writes);
        wire == pos
            && epoch == self.epoch
            && since as usize <= RECENT_WRITES
            && (0..since).all(|back| {
                let write = self.writes.wrapping_sub(back + 1);
                !Self::feeds(self.recent[write as usize % RECENT_WRITES], pos)
            })
    }

    /// Whether the level of a wire at `from` goes into working out the level
    /// of the wire at `pos`: wire reads the wires beside it and those a step
    /// up or down from there, and nothing of its own level.
    fn feeds(from: BlockPos, pos: BlockPos) -> bool {
        let [dx, dy, dz] = [from.x - pos.x, from.y - pos.y, from.z - pos.z].map(i32::abs);
        // Its own level changing is no input, but means it has to settle again.
        from == pos || (dx + dz == 1 && dy <= 1)
    }
}

impl Changes {
    /// With a limit of its own on the updates one change may set off. A
    /// negative one is no limit.
    pub fn with_update_limit(limit: i32) -> Self {
        let mut changes = Self::default();
        changes.updates.limit = u32::try_from(limit).unwrap_or(u32::MAX);
        changes
    }

    /// Where the first update past the limit was dropped since the last ask.
    pub fn take_dropped(&mut self) -> Option<BlockPos> {
        self.updates.dropped.take()
    }

    #[inline]
    pub fn record(&mut self, pos: BlockPos, send: bool) {
        let changed = self.chunks.entry(ChunkPos::of_block(pos)).or_default();
        if send {
            let relative = ((pos.x & 15) << 8 | (pos.z & 15) << 4 | (pos.y & 15)) as u16;
            changed.insert((pos.y >> 4, relative));
        }
    }
}

/// The result of a block using a player's held item.
#[derive(Debug)]
pub enum HeldItemChange {
    /// Edit the held stack in place in all game modes.
    Replace(ItemStack),
    /// Add to the inventory without consuming the held item. Drop any excess.
    Give(ItemStack),
    /// Consume one held item and give back the result. Creative keeps its held stack.
    Exchange {
        result: ItemStack,
        duplicate_in_creative: bool,
    },
}

/// Something the game loop sends straight away rather than at the end of the tick.
#[derive(Debug)]
pub enum Effect<D> {
    AwardStat {
        entity_id: i32,
        family: u8,
        id: u16,
    },
    /// A game event that this player answers for, whoever is acting.
    CausedEvent {
        entity_id: i32,
        pos: BlockPos,
        event: u16,
    },
    /// A `level_event` for everyone within 64 blocks except `except`.
    Event {
        except: Option<i32>,
        event: LevelEvent,
    },
    /// A sound for everyone in earshot except `except`.
    Sound {
        except: Option<i32>,
        sound: Sound,
    },
    /// A sculk shrieker fell silent.
    Shrieked(BlockPos),
    /// A bucket of water went up in smoke.
    Evaporation(BlockPos),
    /// Dust particles released when a decorated pot accepts an item.
    PotInsert(BlockPos),
    /// A note block plays a sound the client's registry doesn't have.
    NamedNote {
        pos: BlockPos,
        name: Box<str>,
    },
    /// The block at `pos` wants its scheduled tick in `delay` ticks.
    ScheduleTick {
        pos: BlockPos,
        block: BlockId,
        delay: u32,
    },
    /// The fluid at `pos` wants a scheduled tick.
    ScheduleFluid {
        pos: BlockPos,
        fluid: FluidId,
        delay: u32,
    },
    /// A block broke on its own, as a torch does when its wall goes, and
    /// drops its loot with no tool.
    Drops {
        pos: BlockPos,
        state: BlockState,
    },
    /// A block was broken by an entity (such as a projectile) with no tool,
    /// satisfying loot conditions that require a breaker entity.
    EntityDrops {
        pos: BlockPos,
        state: BlockState,
    },
    /// An interaction produced a loose item without breaking the block.
    DropItem {
        pos: BlockPos,
        stack: ItemStack,
    },
    /// Loose items launched from a carved face can be collected immediately.
    CarvedDrop {
        pos: BlockPos,
        facing: Direction,
        stack: ItemStack,
    },
    /// A tool transformation pushes its loot out through the clicked face.
    FaceDrop {
        pos: BlockPos,
        facing: Direction,
        stack: ItemStack,
    },
    /// A rising surface pushes entities out of the space it filled.
    LiftEntities {
        area: Aabb,
    },
    EatCake {
        entity_id: i32,
    },
    /// A player right-clicked a block that opens a container screen.
    OpenMenu {
        entity_id: i32,
        pos: BlockPos,
    },
    SwapShelves {
        entity_id: i32,
        pos: BlockPos,
    },
    PutBook {
        entity_id: i32,
        pos: BlockPos,
        hand: Hand,
    },
    UseSign {
        entity_id: i32,
        pos: BlockPos,
        hand: Hand,
    },
    BuildWither {
        pos: BlockPos,
    },
    BuildDefender {
        pos: BlockPos,
    },
    /// Eggs or frogspawn at `pos` hatched. The game places the young.
    Hatch {
        pos: BlockPos,
        young: &'static str,
        count: u8,
        /// The way they face, unless they decide for themselves.
        yaw: Option<f32>,
    },
    /// Check the pumpkin or statue again before replacing it with a mob.
    CopperGolem {
        pos: BlockPos,
    },
    /// A player used a bed or charged anchor. The game owns their spawn point.
    UseRespawnBlock {
        entity_id: i32,
        pos: BlockPos,
    },
    HarvestHive {
        pos: BlockPos,
        actor: Option<(i32, Hand)>,
        shear: bool,
        smoked: bool,
    },
    ChangeHeldItem {
        entity_id: i32,
        hand: Hand,
        change: HeldItemChange,
    },
    FallingBlock {
        pos: BlockPos,
        state: BlockState,
        damage_per_block: f32,
        block_entity: Option<Box<Compound>>,
    },
    /// The TNT block that stood at `pos` was set off and becomes an entity.
    PrimeTnt {
        cause_id: Option<i32>,
        pos: BlockPos,
        angle: f64,
    },
    /// A dispenser or dropper at `pos` let an item out of its `facing` side.
    Dispense {
        pos: BlockPos,
        facing: Direction,
        item: D,
    },
    /// The command block at `pos` is due. The next scheduled tick waits for
    /// what its chain does.
    Command {
        pos: BlockPos,
    },
    /// Power reached the structure block at `pos`.
    Structure {
        pos: BlockPos,
    },
    /// A block took a block event, which the players near it hear about.
    BlockEvent(crate::scheduled::BlockEvent),
}

/// Which entities a block feels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Felt {
    Anything,
    /// Players, mobs and armour stands.
    Living,
    /// Arrows and tridents.
    Arrows,
}

/// What blocks may ask about the entities around them.
pub trait EntityView {
    /// A detector's search box can contain a cart with no analogue output.
    fn cart_signal(&self, area: &Aabb) -> Option<u8>;
    /// The signal of the only item frame in a cell that faces `face`.
    fn frame_signal(&self, at: BlockPos, face: Direction) -> Option<u8>;
    /// How many of those entities' boxes meet `area`.
    fn count_in(&self, area: &Aabb, felt: Felt) -> u32;
    /// A non-spectator strictly inside the radius from the block's lower corner.
    fn player_near(&self, pos: BlockPos, radius: i32) -> bool;
}

impl EntityView for () {
    fn cart_signal(&self, _: &Aabb) -> Option<u8> {
        None
    }
    fn frame_signal(&self, _: BlockPos, _: Direction) -> Option<u8> {
        None
    }
    fn count_in(&self, _: &Aabb, _: Felt) -> u32 {
        0
    }
    fn player_near(&self, _: BlockPos, _: i32) -> bool {
        false
    }
}

/// Somewhere blocks live: the world, or a scratch area in tests.
pub trait Blocks<W: Host> {
    /// The block at `pos`: void air outside the world or loaded chunks.
    fn block(&self, pos: BlockPos) -> BlockState;
    fn biome(&self, _pos: [i32; 3]) -> u16 {
        0
    }
    /// Light before any daylight or weather adjustment.
    fn brightness(&self, _pos: BlockPos) -> u8 {
        15
    }
    /// The brighter of block light and skylight after time and weather.
    fn ambient_brightness(&self, pos: BlockPos) -> u8 {
        self.brightness(pos)
    }
    fn block_entity_data(&self, _pos: BlockPos) -> Option<Box<Compound>> {
        None
    }
    /// Sets a block and returns the old one, or `None` where blocks can't be set.
    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState>;
    /// Live replacements may also release items held by the old block. A
    /// `quiet` one leaves fluids asleep, its own included.
    fn replace_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        _quiet: bool,
        _effects: &mut Vec<Effect<W::Dispense>>,
    ) -> Option<BlockState> {
        self.set_block(pos, state)
    }
    /// The default uses dynamic dispatch for scratch plots. Live worlds must return `Access::Live(self)`. A plot may borrow the host's
    /// clocks and random stream but must keep its own block storage.
    fn access(&mut self) -> Access<'_, W>
    where
        Self: Sized,
    {
        Access::Scratch(self)
    }
    /// The live world behind this, for scheduled ticks, block events and
    /// block entities. A scratch area has none.
    fn world(&self) -> Option<&W> {
        None
    }
    fn world_mut(&mut self) -> Option<&mut W> {
        None
    }
    /// Whether the environment evaporates water.
    fn water_evaporates(&self) -> bool {
        false
    }
    /// The lowest block y, which differs between dimensions.
    fn min_y(&self) -> i32 {
        MIN_Y
    }
    /// The highest block y, which differs between dimensions.
    fn max_y(&self) -> i32 {
        MIN_Y + HEIGHT - 1
    }
}

// Scratch plots can have different storage. The live path calls the concrete host directly.
pub enum Access<'a, W: Host> {
    Live(&'a mut W),
    Scratch(&'a mut dyn Blocks<W>),
}
/// The world as block logic sees it: reads, and writes that let the
/// neighbours react and record what clients need to hear about.
pub struct BlockWorld<'a, W: Host> {
    world: Access<'a, W>,
    pub rules: &'a W::Rules,
    changes: &'a mut Changes,
    generating: bool,
    source: BlockId,
    pub(crate) incoming: Option<Frame>,
    pub(super) entities: Option<W::Entities<'a>>,
    pub effects: Vec<Effect<W::Dispense>>,
}

impl<'a, W: Host> BlockWorld<'a, W> {
    pub fn new(
        world: &'a mut impl Blocks<W>,
        rules: &'a W::Rules,
        changes: &'a mut Changes,
    ) -> Self {
        // Anything may have happened since the last one of these.
        changes.wires.epoch = changes.wires.epoch.wrapping_add(1);
        Self {
            world: world.access(),
            rules,
            changes,
            generating: false,
            source: BlockId(0),
            incoming: None,
            entities: None,
            effects: Vec::new(),
        }
    }

    /// Lets blocks that react to entities, such as pressure plates, see them.
    pub fn with_entities(mut self, entities: W::Entities<'a>) -> Self {
        self.entities = Some(entities);
        self
    }

    /// Notes that something a wire might read has changed, other than
    /// another wire's level.
    pub(super) fn touch(&mut self) {
        self.changes.wires.epoch = self.changes.wires.epoch.wrapping_add(1);
    }

    /// Whether the wire at `pos` holds the level it should and nothing it
    /// reads has changed since: an update would find nothing to do.
    pub fn wire_settled(&self, pos: BlockPos) -> bool {
        self.changes.wires.is_settled(pos)
    }

    /// A mark to hand back to [`settle_wire`](Self::settle_wire).
    pub fn wire_clock(&self) -> (u32, u32) {
        self.changes.wires.clock()
    }

    /// Remembers that the wire at `pos` holds the level it should. `before`
    /// is the mark from before it worked that out and `changed` whether it
    /// then took a new level; had anything else happened meanwhile, this
    /// remembers nothing.
    pub fn settle_wire(&mut self, pos: BlockPos, before: (u32, u32), changed: bool) {
        self.changes.wires.settle(pos, before, changed);
    }

    pub fn block_random(&mut self) -> Option<&mut W::BlockRandom> {
        self.live_mut().map(W::block_random)
    }
    pub fn can_spread_fire(&self, pos: BlockPos) -> bool {
        let radius = self.world().map_or(0, W::fire_radius);
        radius < 0
            || radius > 0
                && self
                    .entities
                    .as_ref()
                    .is_some_and(|view| view.player_near(pos, radius))
    }

    pub fn cart_signal(&self, at: BlockPos) -> Option<u8> {
        let [x, y, z] = [at.x, at.y, at.z].map(f64::from);
        self.entities.as_ref()?.cart_signal(&Aabb {
            min: [x + 0.2, y, z + 0.2],
            max: [x + 0.8, y + 0.8, z + 0.8],
        })
    }

    /// What a comparator facing `face` reads from the frame that hangs in
    /// this cell and faces the same way. Two of them come to nothing.
    pub fn frame_signal(&self, at: BlockPos, face: Direction) -> Option<u8> {
        self.entities.as_ref()?.frame_signal(at, face)
    }

    pub fn entities_in(&self, area: &Aabb, felt: Felt) -> u32 {
        self.entities
            .as_ref()
            .map_or(0, |entities| entities.count_in(area, felt))
    }

    pub fn for_generation(
        world: &'a mut impl Blocks<W>,
        rules: &'a W::Rules,
        changes: &'a mut Changes,
    ) -> Self {
        let mut level = Self::new(world, rules, changes);
        level.generating = true;
        level
    }

    pub fn behaviour(&self, state: BlockState) -> &'static Behaviour<W> {
        let behaviour = self.rules.behaviour(state);
        if self.generating {
            behaviour.generation.unwrap_or(behaviour)
        } else {
            behaviour
        }
    }

    pub fn block(&self, pos: BlockPos) -> BlockState {
        match &self.world {
            Access::Live(world) => world.block(pos),
            Access::Scratch(plot) => plot.block(pos),
        }
    }

    pub fn world(&self) -> Option<&W> {
        match &self.world {
            Access::Live(w) => Some(w),
            Access::Scratch(p) => p.world(),
        }
    }

    pub(crate) fn live_mut(&mut self) -> Option<&mut W> {
        match &mut self.world {
            Access::Live(w) => Some(w),
            Access::Scratch(p) => p.world_mut(),
        }
    }

    pub fn world_mut(&mut self) -> Option<&mut W> {
        // Whoever asks may change what other blocks read.
        self.touch();
        self.live_mut()
    }

    pub fn blocks(&self) -> &dyn Blocks<W> {
        match &self.world {
            Access::Live(w) => &**w,
            Access::Scratch(p) => &**p,
        }
    }

    pub fn blocks_mut(&mut self) -> &mut dyn Blocks<W> {
        match &mut self.world {
            Access::Live(w) => &mut **w,
            Access::Scratch(p) => &mut **p,
        }
    }

    pub fn brightness(&self, pos: BlockPos) -> u8 {
        match &self.world {
            Access::Live(world) => world.brightness(pos),
            Access::Scratch(plot) => plot.brightness(pos),
        }
    }

    pub fn ambient_brightness(&self, pos: BlockPos) -> u8 {
        match &self.world {
            Access::Live(world) => world.ambient_brightness(pos),
            Access::Scratch(plot) => plot.ambient_brightness(pos),
        }
    }

    pub fn min_y(&self) -> i32 {
        match &self.world {
            Access::Live(world) => world.min_y(),
            Access::Scratch(plot) => plot.min_y(),
        }
    }

    pub fn max_y(&self) -> i32 {
        match &self.world {
            Access::Live(world) => world.max_y(),
            Access::Scratch(plot) => plot.max_y(),
        }
    }

    /// Whether `pos` holds still water, the only water placement fills from.
    pub fn is_water_source(&self, pos: BlockPos) -> bool {
        let fluid = self.block(pos).data().fluid;
        fluid.is_source() && fluid.is_water()
    }

    /// Whether `pos` holds any water, still or flowing.
    pub fn is_water(&self, pos: BlockPos) -> bool {
        self.block(pos).data().fluid.is_water()
    }

    /// Writes a block, then lets the neighbours react. Returns whether
    /// anything changed: not if the chunk isn't loaded or the block was
    /// already there.
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool {
        self.write(pos, state, flags, RIPPLE_BUDGET)
    }

    /// Writes a block as [`Self::set_block`] does, with a limit on how far
    /// the shape updates may ripple.
    pub fn write(&mut self, pos: BlockPos, state: BlockState, flags: u32, budget: u32) -> bool {
        let quiet = flags & flags::NO_ON_WRITE != 0;
        let Some(old) = match &mut self.world {
            Access::Live(w) => w.replace_block(pos, state, quiet, &mut self.effects),
            Access::Scratch(p) => p.replace_block(pos, state, quiet, &mut self.effects),
        }
        .filter(|&old| old != state) else {
            return false;
        };
        if redstone::only_wire_level_differs(old, state) {
            self.changes.wires.wire_changed(pos);
        } else {
            self.touch();
        }
        self.changes.record(pos, flags & flags::SEND != 0);
        let reacts = !quiet;
        if reacts && self.quench_lava(pos, state, budget) {
            return true;
        }
        if reacts && budget > 0 && !state.data().fluid.is_empty() && flags & flags::NOTIFY == 0 {
            for direction in fluid::NOTIFY_ORDER {
                let at = relative(pos, direction);
                self.quench_lava(at, self.block(at), budget - 1);
            }
        }
        let moved = flags & flags::MOVED != 0;
        if old.block() != state.block() {
            (self.behaviour(old).gone)(self, pos);
        }
        if old.block() != state.block() && (flags & flags::NOTIFY != 0 || moved) {
            (self.behaviour(old).after_replacement)(self, pos, old, moved);
        }
        if reacts {
            (self.behaviour(state).on_write)(self, pos, state, old);
        }
        // A block that changed itself again has told its neighbours already.
        if self.block(pos) != state {
            return true;
        }
        if flags & flags::NOTIFY != 0 {
            self.notify_neighbours(pos, old.block());
            if state.block().data().has_analog_output() {
                redstone::notify_comparators(self, pos);
            }
        }
        if budget > 0 && (flags & flags::NO_RESHAPE == 0 || flags & flags::NOTIFY != 0) {
            // Neighbours always send their changes and drop their items.
            let flags = flags & !(flags::NOTIFY | flags::NO_DROPS);
            let reshapes = flags & flags::NO_RESHAPE == 0;
            if reshapes {
                (self.behaviour(old).reshape_diagonals)(self, pos, old, flags, budget - 1);
            }
            for direction in NEIGHBOUR_ORDER {
                self.queue(Update::Shape {
                    pos: relative(pos, direction),
                    direction: direction.opposite(),
                    neighbour: state,
                    flags,
                    limit: budget - 1,
                });
            }
            if reshapes {
                (self.behaviour(state).reshape_diagonals)(self, pos, state, flags, budget - 1);
            }
        }
        true
    }

    /// Puts a barrier where a block is about to go, so nothing around reacts
    /// to a half finished edit. What was there is lost, contents and all,
    /// and nobody is told.
    pub fn set_aside(&mut self, pos: BlockPos) {
        self.set_block(pos, block::BARRIER, flags::STRICT & !flags::SEND);
    }

    /// Tells the six neighbours of `pos` that it changed, in vanilla's
    /// order. `source` is the block that says so: the one that was there,
    /// or the one whose power changed.
    pub fn notify_neighbours(&mut self, pos: BlockPos, source: BlockId) {
        let frame = self.initial_frame(None, None);
        self.fan(pos, source, None, frame);
    }

    pub(crate) fn draw_frame(&mut self, start: Start) -> Frame {
        Frame::from_roll(self.live_mut().map_or(0, |w| w.orientation_roll(start)))
    }

    pub(crate) fn initial_frame(
        &mut self,
        front: Option<Direction>,
        up: Option<Direction>,
    ) -> Option<Frame> {
        self.rules.experimental.then(|| {
            let frame = self.draw_frame(Start::Fan(front, up));
            match (front, up) {
                (Some(front), Some(up)) => Frame { front, up },
                (Some(front), None) => frame.turn(front),
                (None, Some(Direction::Up)) => frame.flat(),
                (None, Some(_)) => unreachable!(),
                (None, None) => frame,
            }
        })
    }

    /// A horizontal block powers its support using the same frame as its own fan.
    pub fn notify_support(&mut self, pos: BlockPos, state: BlockState, include_self: bool) {
        let front = state
            .get(glowberry_data::property::FACING)
            .map(DirectionExt::opposite);
        let frame = self.initial_frame(front, Some(Direction::Up));
        if include_self {
            self.fan(pos, state.block(), None, frame);
        }
        self.fan(relative(pos, Direction::Down), state.block(), None, frame);
    }

    pub(crate) fn fan(
        &mut self,
        pos: BlockPos,
        source: BlockId,
        skip: Option<Direction>,
        frame: Option<Frame>,
    ) {
        debug_assert_eq!(frame.is_some(), self.rules.experimental);
        #[cfg(test)]
        if let Some(f) = frame {
            self.changes.fans.push((source, f));
        }
        let next = u8::from(Some(fluid::NOTIFY_ORDER[0]) == skip);
        self.queue(Update::Neighbours {
            pos,
            skip,
            next,
            source,
            frame,
        });
    }

    pub(crate) fn notify_from_wire(&mut self, pos: BlockPos, source: BlockId, frame: Frame) {
        #[cfg(test)]
        self.changes.wire_calls.push(pos);
        self.queue(Update::Wire {
            pos,
            source,
            frame,
            state: self.block(pos),
        });
    }

    pub(crate) fn directed(&mut self, pos: BlockPos, source: BlockId, frame: Option<Frame>) {
        self.queue(Update::Neighbour { pos, source, frame });
    }

    /// The block behind the neighbour update being handled. Rails and doors
    /// only answer to some.
    pub fn source(&self) -> BlockId {
        self.source
    }

    /// Tells the neighbours of `pos` that it changed, all but the one
    /// towards `skip`.
    pub fn notify_neighbours_except(&mut self, pos: BlockPos, skip: Direction, source: BlockId) {
        let frame = self.initial_frame(None, None);
        self.fan(pos, source, Some(skip), frame);
    }

    /// Tells the block at `pos` alone that a neighbour changed.
    pub fn notify(&mut self, pos: BlockPos, source: BlockId) {
        self.directed(pos, source, None);
    }

    /// Tells `pos` that its neighbour towards `direction` is now `neighbour`,
    /// so it can reshape.
    pub fn notify_shape(
        &mut self,
        pos: BlockPos,
        direction: Direction,
        neighbour: BlockState,
        flags: u32,
        limit: u32,
    ) {
        self.queue(Update::Shape {
            pos,
            direction,
            neighbour,
            flags,
            limit,
        });
    }

    /// Lets every neighbour of `pos` reshape around `state` there, without
    /// notifying them otherwise.
    pub fn reshape_around(&mut self, pos: BlockPos, state: BlockState, flags: u32) {
        for direction in NEIGHBOUR_ORDER {
            self.notify_shape(
                relative(pos, direction),
                direction.opposite(),
                state,
                flags,
                RIPPLE_BUDGET - 1,
            );
        }
    }

    /// A piston's working lists, to be handed back with
    /// [`Self::keep_structure`] so their storage is reused.
    pub fn take_structure(&mut self) -> Structure {
        std::mem::take(&mut self.changes.structure)
    }

    pub fn keep_structure(&mut self, structure: Structure) {
        self.changes.structure = structure;
    }

    /// The state `state` would take at `pos` once every neighbour had
    /// given it a shape update, as a block placed by a structure gets.
    pub fn shaped_by_neighbours(&self, pos: BlockPos, mut state: BlockState) -> BlockState {
        for direction in NEIGHBOUR_ORDER {
            let change = NeighbourChange {
                pos,
                state,
                direction,
                neighbour: self.block(relative(pos, direction)),
            };
            state = (self.behaviour(state).reshape)(self, change);
        }
        state
    }

    /// As [`Self::shaped_by_neighbours`], with the ticks that asks for. A
    /// plant put down on nothing breaks on one of them, and an observer set
    /// down by a piston starts its pulse with one.
    pub fn settled_by_neighbours(&mut self, pos: BlockPos, mut state: BlockState) -> BlockState {
        for direction in NEIGHBOUR_ORDER {
            state = self.reshaped(NeighbourChange {
                pos,
                state,
                direction,
                neighbour: self.block(relative(pos, direction)),
            });
        }
        state
    }

    /// What a block becomes on hearing of one neighbour, with any tick it
    /// asks for. The caller decides whether to write it.
    pub fn reshaped(&mut self, change: NeighbourChange) -> BlockState {
        let behaviour = self.behaviour(change.state);
        (behaviour.schedule_neighbour_ticks)(self, change);
        (behaviour.reshape)(self, change)
    }

    fn queue(&mut self, update: Update) {
        let updates = &mut self.changes.updates;
        let running = updates.count > 0;
        updates.count += 1;
        if updates.count <= updates.limit {
            if running {
                updates.added.push(update);
            } else {
                updates.stack.push(update);
            }
        } else if updates.dropped.is_none() {
            updates.dropped = Some(update.pos());
        }
        if !running {
            // Select the walk once per chain. Plain worlds never rotate frames.
            if self.rules.experimental {
                self.run_updates::<true>();
            } else {
                self.run_updates::<false>();
            }
        }
    }

    fn run_updates<const ORIENTED: bool>(&mut self) {
        loop {
            let updates = &mut self.changes.updates;
            // The first one asked for runs first, so it goes on top.
            while let Some(update) = updates.added.pop() {
                updates.stack.push(update);
            }
            if updates.stack.is_empty() {
                break;
            }
            // The update on top steps until it finishes or causes others.
            while self.changes.updates.added.is_empty() {
                if !self.step::<ORIENTED>() {
                    break;
                }
            }
        }
        self.changes.updates.count = 0;
    }

    /// Runs one step of the update on top of the stack, popping it once it
    /// has no more. Returns whether it stays.
    fn step<const ORIENTED: bool>(&mut self) -> bool {
        let top = self.changes.updates.stack.len() - 1;
        match self.changes.updates.stack[top] {
            Update::Neighbours {
                pos,
                skip,
                next,
                source,
                frame,
            } => {
                let side = fluid::NOTIFY_ORDER[usize::from(next)];
                let mut following = next + 1;
                if fluid::NOTIFY_ORDER.get(usize::from(following)).copied() == skip
                    && skip.is_some()
                {
                    following += 1;
                }
                let more = usize::from(following) < fluid::NOTIFY_ORDER.len();
                if more {
                    self.changes.updates.stack[top] = Update::Neighbours {
                        pos,
                        skip,
                        next: following,
                        frame,
                        source,
                    };
                } else {
                    self.changes.updates.stack.pop();
                }
                let at = relative(pos, side);
                self.neighbour_changed::<ORIENTED>(
                    at,
                    source,
                    if ORIENTED {
                        frame.map(|f| f.turn(side))
                    } else {
                        None
                    },
                    self.block(at),
                );
                more
            }
            Update::Neighbour { pos, source, frame } => {
                self.changes.updates.stack.pop();
                self.neighbour_changed::<ORIENTED>(pos, source, frame, self.block(pos));
                false
            }
            Update::Wire {
                pos,
                source,
                frame,
                state,
            } => {
                self.changes.updates.stack.pop();
                self.neighbour_changed::<ORIENTED>(pos, source, Some(frame), state);
                false
            }
            Update::Shape {
                pos,
                direction,
                neighbour,
                flags,
                limit,
            } => {
                self.changes.updates.stack.pop();
                self.reshape(pos, direction, neighbour, flags, limit);
                false
            }
        }
    }

    fn neighbour_changed<const ORIENTED: bool>(
        &mut self,
        at: BlockPos,
        source: BlockId,
        frame: Option<Frame>,
        state: BlockState,
    ) {
        if ORIENTED {
            self.incoming = frame;
        }
        if let Access::Live(world) = &mut self.world {
            world.debug_neighbour(at);
            if ORIENTED {
                world.oriented_neighbour(at, source, frame);
            }
        }
        self.source = source;
        // A solidifying block notifies lava further along the seam.
        if self.quench_lava(at, state, RIPPLE_BUDGET - 1) {
            return;
        }
        (self.behaviour(state).neighbour_changed)(self, at, state);
    }

    fn quench_lava(&mut self, pos: BlockPos, state: BlockState, budget: u32) -> bool {
        let Some(solid) = fluid::quenched(|p| self.block(p), pos, state) else {
            return false;
        };
        self.write(pos, solid, flags::DEFAULT, budget);
        self.level_event(None, fluid::LAVA_EXTINGUISH, pos, 0);
        true
    }

    /// Lets the block at `at` react to `neighbour` arriving towards
    /// `direction`. A block that turns to air breaks.
    fn reshape(
        &mut self,
        at: BlockPos,
        direction: Direction,
        neighbour: BlockState,
        flags: u32,
        budget: u32,
    ) {
        if let Access::Live(world) = &mut self.world {
            world.debug_neighbour(at);
        }
        let before = self.block(at);
        if flags & flags::KEEP_WIRE_SHAPE != 0 && before.block() == block::REDSTONE_WIRE.block() {
            return;
        }
        let change = NeighbourChange {
            pos: at,
            state: before,
            direction,
            neighbour,
        };
        if flags & flags::NO_RESHAPE != 0 {
            (self.behaviour(before).schedule_neighbour_ticks)(self, change);
            return;
        }
        let after = self.reshaped(change);
        if after == before {
            return;
        }
        if after.data().is_air() {
            self.break_at(at, budget);
        } else {
            self.write(at, after, flags, budget);
        }
    }

    /// Breaks a block that lost its support: everyone sees it break, it
    /// drops its loot, and any water it held stays.
    pub fn break_unsupported(&mut self, pos: BlockPos) {
        self.break_at(pos, RIPPLE_BUDGET);
    }

    /// Direct neighbour notifications can drop a block without a break event.
    pub fn remove_unsupported(&mut self, pos: BlockPos) {
        let state = self.block(pos);
        self.effects.push(Effect::Drops { pos, state });
        let remains = self.fluid_left_behind(state);
        self.set_block(pos, remains, flags::SEND);
    }

    fn break_at(&mut self, pos: BlockPos, budget: u32) -> bool {
        let state = self.block(pos);
        if state.data().is_air() {
            return false;
        }
        self.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
        self.effects.push(Effect::Drops { pos, state });
        let remains = self.fluid_left_behind(state);
        let broken = self.write(pos, remains, flags::DEFAULT, budget);
        if broken {
            self.emit_break(pos, state);
        }
        broken
    }

    /// Takes a block away, leaving whatever fluid it held.
    pub fn clear_block(&mut self, pos: BlockPos) -> bool {
        let remains = self.fluid_left_behind(self.block(pos));
        self.set_block(pos, remains, flags::DEFAULT)
    }

    /// Replaces the block with its fluid and lets the game thread spawn its entity.
    pub fn start_fall(&mut self, pos: BlockPos, state: BlockState, damage_per_block: f32) {
        let block_entity = self.blocks().block_entity_data(pos);
        if self.clear_block(pos) {
            self.effects.push(Effect::FallingBlock {
                pos,
                state: state.with(WATERLOGGED, false).unwrap_or(state),
                damage_per_block,
                block_entity,
            });
        }
    }

    /// The fluid a block holds, as a block: air, or water or lava at the
    /// matching `level`.
    pub fn fluid_left_behind(&self, state: BlockState) -> BlockState {
        let fluid = state.data().fluid;
        if fluid.is_empty() {
            return block::AIR;
        }
        let base = if fluid.is_water() {
            block::WATER
        } else {
            block::LAVA
        };
        // Sources are level 0. Flowing fluid counts down from 8 as it
        // spreads, and falling fluid adds 8.
        let level = match fluid.is_source() {
            true => 0,
            false => 8 - fluid.amount().min(8) + 8 * u8::from(fluid.is_falling()),
        };
        base.with(LEVEL, level).unwrap_or(base)
    }

    /// Remember where the request occurred among the writes. The game
    /// delivers the queued sounds and level events after block updates.
    pub fn emit(&mut self, effect: Effect<W::Dispense>) {
        let index = self.effects.len();
        // A queued build writes its blocks when the game drains the queue.
        // Record the following placement sound at delivery too.
        if !matches!(self.effects.last(), Some(Effect::BuildWither { .. }))
            && let Some(w) = self.live_mut()
        {
            w.trace_effect(index);
        }
        self.effects.push(effect);
    }

    /// A block sound at the centre of `pos`, for everyone but `except`, who
    /// plays it themselves.
    pub fn play_sound(
        &mut self,
        except: Option<i32>,
        pos: BlockPos,
        sound: &str,
        volume: f32,
        pitch: f32,
    ) {
        let Some(sound) = SoundEventId::from_name(sound) else {
            return;
        };
        let position = [pos.x, pos.y, pos.z].map(|c| f64::from(c) + 0.5);
        self.play_sound_at(except, position, sound, Sound::BLOCKS, volume, pitch);
    }

    /// A sound at the centre of `pos` from one of the client's sound
    /// sources, for everyone in earshot.
    pub fn play_sound_as(
        &mut self,
        pos: BlockPos,
        sound: SoundEventId,
        source: i32,
        volume: f32,
        pitch: f32,
    ) {
        let position = [pos.x, pos.y, pos.z].map(|c| f64::from(c) + 0.5);
        self.play_sound_at(None, position, sound, source, volume, pitch);
    }

    pub fn play_sound_at(
        &mut self,
        except: Option<i32>,
        position: [f64; 3],
        sound: SoundEventId,
        source: i32,
        volume: f32,
        pitch: f32,
    ) {
        self.emit(Effect::Sound {
            except,
            sound: Sound {
                sound,
                source,
                position,
                volume,
                pitch,
                seed: 0,
            },
        });
    }

    /// Asks for the block's scheduled tick after `delay` ticks.
    pub fn schedule_tick(&mut self, pos: BlockPos, delay: u32) {
        self.schedule_tick_at(pos, delay, 0);
    }

    /// Asks for the block's scheduled tick with one of vanilla's priorities.
    /// The world queues it at once, so later questions about pending ticks
    /// see it; a scratch area leaves it to its caller.
    pub fn schedule_tick_at(&mut self, pos: BlockPos, delay: u32, priority: i8) {
        let block = self.block(pos).block();
        self.schedule_tick_as(pos, block, delay, priority);
    }

    /// Asks for a tick for `block` at `pos`, whatever is there just now.
    pub fn schedule_tick_as(&mut self, pos: BlockPos, block: BlockId, delay: u32, priority: i8) {
        self.touch();
        match self.live_mut() {
            Some(world) => world.schedule_block_tick_at(pos, block, delay, priority),
            None => self
                .effects
                .push(Effect::ScheduleTick { pos, block, delay }),
        }
    }

    /// Asks for a tick for the block that hears of `change`, which may not
    /// be in the world yet.
    pub fn schedule_shape_tick(&mut self, change: NeighbourChange, delay: u32) {
        self.schedule_tick_as(change.pos, change.state.block(), delay, 0);
    }

    pub fn schedule_fluid(&mut self, pos: BlockPos, fluid: FluidId, delay: u32) {
        self.effects
            .push(Effect::ScheduleFluid { pos, fluid, delay });
    }

    /// Queue a client update when only the block entity's contents have changed.
    pub fn sync_block_entity(&mut self, pos: BlockPos) {
        self.changes.record(pos, true);
    }

    pub fn open_menu(&mut self, entity_id: i32, pos: BlockPos) {
        self.effects.push(Effect::OpenMenu { entity_id, pos });
    }

    /// A `level_event` for players within 64 blocks.
    pub fn level_event(&mut self, except: Option<i32>, event: i32, pos: BlockPos, data: i32) {
        self.emit(Effect::Event {
            except,
            event: LevelEvent {
                event,
                pos,
                data,
                global: false,
            },
        });
    }
}

#[test]
fn wires_settle_on_both_sides_of_the_world() {
    let mut wires = SettledWires::default();
    for x in [-29_999_999, -1, 0, 1, 29_999_999] {
        let pos = BlockPos::new(x, -60, 17);
        let hash = (i64::from(x) * 31 - 60) * 31 + 17;
        assert_eq!(SettledWires::slot(pos), hash.rem_euclid(256) as usize);
        wires.settle(pos, wires.clock(), false);
        assert!(wires.is_settled(pos));
    }
}
