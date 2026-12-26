//! Per-chunk pending ticks, saved as delays relative to the current game time.
//! Only chunks with pending work appear in the world index.

use std::{cmp::Reverse, collections::BinaryHeap};

use glowberry_data::{BlockId, FluidId};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use std::collections::HashSet;
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub fn containing(x: f64, z: f64) -> Self {
        Self {
            x: (x.floor() as i32) >> 4,
            z: (z.floor() as i32) >> 4,
        }
    }

    #[inline]
    pub fn of_block(pos: BlockPos) -> Self {
        Self {
            x: pos.x >> 4,
            z: pos.z >> 4,
        }
    }
}

/// Chunk-local block position packed into 17 bits: `(local_y << 8) | (z << 4) | x`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalPos(u32);

impl LocalPos {
    pub fn from_index(index: u32) -> Self {
        debug_assert!(index < (HEIGHT as u32) << 8);
        Self(index)
    }

    #[inline]
    pub fn from_block(pos: BlockPos) -> Option<Self> {
        if !(MIN_Y..MIN_Y + HEIGHT).contains(&pos.y) {
            return None;
        }
        let local_y = (pos.y - MIN_Y) as u32;
        let x = (pos.x & 15) as u32;
        let z = (pos.z & 15) as u32;
        Some(Self((local_y << 8) | (z << 4) | x))
    }

    pub fn x(self) -> usize {
        (self.0 & 15) as usize
    }

    pub fn z(self) -> usize {
        ((self.0 >> 4) & 15) as usize
    }

    pub fn y(self) -> i32 {
        MIN_Y + (self.0 >> 8) as i32
    }

    pub fn world_pos(self, chunk: ChunkPos) -> BlockPos {
        BlockPos::new(
            chunk.x * 16 + self.x() as i32,
            self.y(),
            chunk.z * 16 + self.z() as i32,
        )
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Block = 0,
    Fluid = 1,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::Block, Self::Fluid];

    pub fn key(self) -> &'static str {
        match self {
            Self::Block => "block_ticks",
            Self::Fluid => "fluid_ticks",
        }
    }

    fn id(self, name: &str) -> Option<u16> {
        match self {
            Self::Block => BlockId::from_name(name).map(|id| id.0),
            Self::Fluid => FluidId::from_name(name).map(|id| id.0),
        }
    }

    fn name(self, id: u16) -> &'static str {
        match self {
            Self::Block => BlockId(id).name(),
            Self::Fluid => FluidId(id).name(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Tick {
    due: i64,
    priority: i8,
    order: i64,
    pos: LocalPos,
    id: u16,
}

#[derive(Clone, Default)]
pub struct ChunkTicks {
    queues: [Vec<Tick>; 2],
    /// Relative delays until the chunk is installed on the game thread.
    live: bool,
    /// Game time when the pending delays last matched disk.
    saved_at: i64,
}

impl ChunkTicks {
    /// Heap bytes behind a boxed copy of these queues, for measurements.
    pub fn heap_bytes(&self) -> usize {
        size_of::<Self>()
            + self
                .queues
                .iter()
                .map(|q| size_of_val(&q[..]))
                .sum::<usize>()
    }

    /// Whether a tick for this block is waiting. Most queues are small
    /// enough that scanning for duplicates saves a separate index.
    #[inline]
    fn is_queued(&self, kind: Kind, pos: LocalPos, id: u16) -> bool {
        self.queues[kind as usize]
            .iter()
            .any(|other| other.pos == pos && other.id == id)
    }

    fn insert(&mut self, kind: Kind, tick: Tick) -> bool {
        if self.is_queued(kind, tick.pos, tick.id) {
            return false;
        }
        self.push(kind, tick);
        true
    }

    /// Queues a tick that [`Self::is_queued`] has ruled out as a duplicate.
    fn push(&mut self, kind: Kind, tick: Tick) {
        let queue = &mut self.queues[kind as usize];
        // Keep the earliest at the end for cheap removal.
        let index = queue.partition_point(|other| other > &tick);
        queue.insert(index, tick);
    }

    pub fn generated(ticks: &mut Option<Box<Self>>, kind: Kind, pos: LocalPos, id: u16) {
        let ticks = ticks.get_or_insert_with(Box::default);
        debug_assert!(!ticks.live);
        let order = ticks.queues[kind as usize].len() as i64;
        ticks.insert(
            kind,
            Tick {
                due: 0,
                priority: 0,
                order,
                pos,
                id,
            },
        );
    }

    pub fn activate(&mut self, now: i64) {
        debug_assert!(!self.live);
        for queue in &mut self.queues {
            let length = queue.len() as i64;
            for tick in queue {
                tick.due = now.saturating_add(tick.due);
                // Saved work precedes newly scheduled work at equal priority.
                tick.order -= length;
            }
        }
        self.live = true;
        self.saved_at = now;
    }

    /// Whether any pending tick had a positive delay left when last saved and
    /// has since counted down, so its delay on disk is stale. Ticks that were
    /// already due (such as on a view border waiting for an unloaded
    /// neighbour) stay due either way and don't dirty the chunk.
    pub fn has_elapsed(&self, now: i64) -> bool {
        self.live
            && self.saved_at != now
            && self
                .queues
                .iter()
                .flatten()
                .any(|tick| tick.due > self.saved_at)
    }

    /// Returns whether pending ticks counted down since the last save, and
    /// records `now` as the clock their next save uses.
    pub fn take_elapsed(&mut self, now: i64) -> bool {
        let elapsed = self.has_elapsed(now);
        if self.live {
            self.saved_at = now;
        }
        elapsed
    }

    /// Mirrors writing to disk when IO serves a chunk from its write queue.
    pub fn freeze_at(&mut self, now: i64) {
        if !self.live {
            return;
        }
        for queue in &mut self.queues {
            queue.sort_unstable_by_key(|tick| tick.order);
            for (order, tick) in queue.iter_mut().enumerate() {
                tick.due = tick.due.saturating_sub(now);
                tick.order = order as i64;
            }
            queue.sort_unstable_by_key(|tick| Reverse(*tick));
        }
        self.live = false;
    }

    fn is_empty(&self) -> bool {
        self.queues.iter().all(Vec::is_empty)
    }

    fn next(&self, kind: Kind) -> Option<&Tick> {
        self.queues[kind as usize].last()
    }

    pub fn load(at: ChunkPos, extra: &mut Compound) -> Option<Box<Self>> {
        const SMALL_QUEUE: usize = 64;
        let mut result = None;
        for kind in Kind::ALL {
            let Some(list) = extra.remove(kind.key()).and_then(Tag::into_list) else {
                continue;
            };
            let mut unrecognised = Vec::new();
            for entry in Vec::from(list) {
                let parse = || {
                    let entry = entry.as_compound()?;
                    let pos = BlockPos::new(entry.int("x")?, entry.int("y")?, entry.int("z")?);
                    Some((
                        pos,
                        Tick {
                            due: i64::from(entry.int("t")?),
                            priority: entry.int("p")?.clamp(-3, 3) as i8,
                            order: 0,
                            pos: LocalPos::from_block(pos)?,
                            id: kind.id(entry.str("i")?)?,
                        },
                    ))
                };
                if let Some((pos, mut tick)) = parse() {
                    if ChunkPos::of_block(pos) == at {
                        let ticks = result.get_or_insert_with(|| Box::new(Self::default()));
                        let queue = &mut ticks.queues[kind as usize];
                        tick.order = queue.len() as i64;
                        if queue.len() < SMALL_QUEUE {
                            ticks.insert(kind, tick);
                        } else {
                            queue.push(tick);
                        }
                    }
                } else {
                    unrecognised.push(entry);
                }
            }
            if let Some(ticks) = &mut result {
                let queue = &mut ticks.queues[kind as usize];
                if queue.len() > SMALL_QUEUE {
                    Self::sort_loaded(queue);
                }
            }
            if !unrecognised.is_empty() {
                extra.insert(kind.key(), Tag::list(unrecognised));
            }
        }
        result
    }

    fn sort_loaded(queue: &mut Vec<Tick>) {
        // Keep the first request for each key, even if a later one is due sooner.
        queue.sort_unstable_by_key(|t| (t.pos, t.id, t.order));
        let before = queue.len();
        queue.dedup_by_key(|t| (t.pos, t.id));
        if queue.len() != before {
            // Activation subtracts the unique count to put saved ticks before live ones.
            queue.sort_unstable_by_key(|t| t.order);
            for (order, tick) in queue.iter_mut().enumerate() {
                tick.order = order as i64;
            }
            queue.shrink_to_fit();
        }
        queue.sort_unstable_by_key(|t| Reverse(*t));
    }

    pub fn save(ticks: Option<&Self>, at: ChunkPos, now: i64, extra: &mut Compound) {
        for kind in Kind::ALL {
            let mut entries = extra
                .remove(kind.key())
                .and_then(Tag::into_list)
                .map_or_else(Vec::new, Vec::from);
            if let Some(ticks) = ticks {
                let now = if ticks.live { now } else { 0 };
                let mut sorted: Vec<_> = ticks.queues[kind as usize].iter().collect();
                sorted.sort_unstable_by_key(|tick| tick.order);
                entries.extend(sorted.into_iter().map(|tick| {
                    let pos = tick.pos.world_pos(at);
                    Tag::from(
                        Compound::new()
                            .with("i", kind.name(tick.id))
                            .with("x", pos.x)
                            .with("y", pos.y)
                            .with("z", pos.z)
                            .with(
                                "t",
                                tick.due
                                    .saturating_sub(now)
                                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                                    as i32,
                            )
                            .with("p", i32::from(tick.priority)),
                    )
                }));
            }
            extra.insert(kind.key(), Tag::list(entries));
        }
    }

    pub fn saved_len(&self, kind: Kind) -> usize {
        self.queues[kind as usize].len()
    }

    /// Visits saved ticks for `kind` in insertion order without building NBT compounds.
    pub fn for_each_saved(
        &self,
        kind: Kind,
        at: ChunkPos,
        now: i64,
        mut visit: impl FnMut(&'static str, BlockPos, i32, i32),
    ) {
        self.for_each_pending(kind, at, now, |id, pos, delay, priority| {
            visit(kind.name(id), pos, delay, i32::from(priority))
        });
    }

    /// Visits the ticks waiting for `kind` in the order they were asked for.
    pub fn for_each_pending(
        &self,
        kind: Kind,
        at: ChunkPos,
        now: i64,
        mut visit: impl FnMut(u16, BlockPos, i32, i8),
    ) {
        let queue = &self.queues[kind as usize];
        if queue.is_empty() {
            return;
        }
        let now = if self.live { now } else { 0 };
        let mut sorted: smallvec::SmallVec<[&Tick; 16]> = queue.iter().collect();
        sorted.sort_unstable_by_key(|tick| tick.order);
        for tick in sorted {
            let pos = tick.pos.world_pos(at);
            let delay = tick
                .due
                .saturating_sub(now)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            visit(tick.id, pos, delay, tick.priority);
        }
    }
}

/// The head of a chunk's due queue. Among chunks with due work, priority
/// and insertion order decide which head runs first, even when overdue.
fn ready(
    ticks: &ChunkTicks,
    kind: Kind,
    now: i64,
    at: ChunkPos,
) -> Option<Reverse<(i8, i64, i32, i32)>> {
    let tick = ticks.next(kind)?;
    (tick.due <= now).then_some(Reverse((tick.priority, tick.order, at.x, at.z)))
}

/// A block asking to hear back from the world during the block event phase,
/// as pistons and note blocks do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockEvent {
    pub pos: BlockPos,
    pub block: BlockId,
    pub kind: u8,
    pub data: u8,
}

/// Block events in the order they were queued. Those before `run` have run
/// this tick, the first `deferred` of them being kept for later.
#[derive(Default)]
pub struct BlockEvents {
    queue: Vec<BlockEvent>,
    run: usize,
    deferred: usize,
}

/// The block ticks being run this game tick, kept so a block can ask
/// whether its own is still to come.
#[derive(Default)]
pub struct TickRun {
    due: Vec<(BlockPos, u16)>,
    next: usize,
    /// A long run's ticks by place and block, each with its turn, so the
    /// question doesn't search the whole run. A short run leaves it empty.
    sorted: Vec<(i32, i32, i32, u16, u32)>,
}

impl TickRun {
    /// Past this many ticks a run is worth sorting.
    const SORT_FROM: usize = 32;
}

/// Access to loaded chunks. Only take a mutable queue after checking for duplicates.
pub trait TickStorage {
    /// Can a new queue be created here? Check without loading or mutating the chunk.
    fn tick_chunk_loaded(&self, at: ChunkPos) -> bool;
    /// Read pending work. Return None for empty or absent chunks without crossing the save barrier.
    fn ticks(&self, at: ChunkPos) -> Option<&ChunkTicks>;
    /// Only called for a real insertion or removal in a loaded chunk. Cross the save barrier before returning the slot and mark the chunk dirty.
    fn edit_ticks(&mut self, at: ChunkPos) -> &mut Option<Box<ChunkTicks>>;
    /// Index of loaded chunks with pending block or fluid ticks. Reads must leave it unchanged.
    fn ticking(&self) -> &HashSet<ChunkPos>;
    /// Update the same index on insertion and when the last entry leaves a queue.
    fn ticking_mut(&mut self) -> &mut HashSet<ChunkPos>;
    /// Can this chunk run due work with its neighbours now? A false result leaves it pending.
    fn ready(&self, at: ChunkPos) -> bool;
    /// Must block events here wait, although the chunk is loaded?
    fn events_wait(&self, _at: ChunkPos) -> bool {
        false
    }
    /// Allocate a dimension-wide tie breaker for a new tick, in insertion order.
    fn next_order(&mut self) -> i64;
    /// Current absolute game tick. It must remain fixed during a phase.
    fn game_time(&self) -> i64;
    /// Read the current block tick batch, including its cursor.
    fn run(&self) -> &TickRun;
    /// Reuse the current batch across pauses. Do not clear or reorder it on access.
    fn run_mut(&mut self) -> &mut TickRun;
    /// Return the shared event queue, retaining deferred events between ticks.
    fn events(&mut self) -> &mut BlockEvents;
    /// Optionally record a block event request without changing the queue.
    fn trace_event(&mut self, _event: BlockEvent) {}
    /// Optionally record an accepted block tick without changing the queue.
    fn trace_tick(&mut self, _pos: BlockPos, _id: u16, _delay: u32, _priority: i8) {}
    /// Schedule a normal-priority block tick relative to the current game time.
    fn schedule_block_tick(&mut self, pos: BlockPos, block: BlockId, delay: u32) {
        self.schedule_tick(Kind::Block, pos, block.0, delay, 0);
    }

    /// Schedules a block tick with one of vanilla's priorities, -3 to 3,
    /// lowest first among ticks due together.
    fn schedule_block_tick_at(&mut self, pos: BlockPos, block: BlockId, delay: u32, priority: i8) {
        self.schedule_tick(Kind::Block, pos, block.0, delay, priority);
    }

    /// Whether `block` has a tick waiting at `pos`. One taken for this game
    /// tick's run no longer counts.
    fn has_block_tick(&self, pos: BlockPos, block: BlockId) -> bool {
        let Some(local) = LocalPos::from_block(pos) else {
            return false;
        };
        self.ticks(ChunkPos::of_block(pos)).is_some_and(|ticks| {
            ticks.queues[Kind::Block as usize]
                .iter()
                .any(|tick| tick.pos == local && tick.id == block.0)
        })
    }

    /// Whether `block` at `pos` is among this game tick's block ticks and
    /// has yet to run.
    fn block_tick_runs_now(&self, pos: BlockPos, block: BlockId) -> bool {
        let run = self.run();
        if run.sorted.is_empty() {
            return run.due[run.next..].contains(&(pos, block.0));
        }
        // The first entry for this block whose turn is still to come.
        let wanted = (pos.x, pos.y, pos.z, block.0);
        let from = (pos.x, pos.y, pos.z, block.0, run.next as u32);
        let at = run.sorted.partition_point(|&entry| entry < from);
        run.sorted
            .get(at)
            .is_some_and(|&(x, y, z, block, _)| (x, y, z, block) == wanted)
    }

    /// Takes this game tick's block ticks. [`Self::next_block_tick`] hands
    /// them out one at a time.
    fn begin_block_ticks(&mut self) {
        let mut due = std::mem::take(&mut self.run_mut().due);
        due.clear();
        self.collect_due(Kind::Block, &mut due);
        let mut sorted = std::mem::take(&mut self.run_mut().sorted);
        sorted.clear();
        if due.len() >= TickRun::SORT_FROM {
            sorted.extend(
                due.iter()
                    .enumerate()
                    .map(|(turn, &(pos, block))| (pos.x, pos.y, pos.z, block, turn as u32)),
            );
            sorted.sort_unstable();
        }
        *self.run_mut() = TickRun {
            due,
            next: 0,
            sorted,
        };
    }

    fn next_block_tick(&mut self) -> Option<(BlockPos, u16)> {
        let tick = self.run().due.get(self.run().next).copied()?;
        self.run_mut().next += 1;
        Some(tick)
    }

    /// Queues a block event for this tick's block event phase. Asking twice
    /// for one that has yet to run is asking once.
    fn queue_block_event(&mut self, event: BlockEvent) {
        self.trace_event(event);
        let events = self.events();
        if !events.queue[events.run..].contains(&event) {
            events.queue.push(event);
        }
    }

    /// The next block event to run. Events queued while others run join the
    /// end of the same run.
    fn take_block_event(&mut self) -> Option<BlockEvent> {
        loop {
            let events = self.events();
            let event = events.queue.get(events.run).copied()?;
            events.run += 1;
            if !self.events_wait(ChunkPos::of_block(event.pos)) {
                return Some(event);
            }
            self.defer_block_event();
        }
    }

    /// Keeps the event just taken for a later tick: its chunk isn't there or
    /// isn't ticking.
    fn defer_block_event(&mut self) {
        let events = self.events();
        events.queue.swap(events.deferred, events.run - 1);
        events.deferred += 1;
    }

    /// Ends the block event phase, leaving only the deferred events queued.
    fn finish_block_events(&mut self) {
        let events = self.events();
        events.queue.truncate(events.deferred);
        events.run = 0;
        events.deferred = 0;
    }

    fn schedule_tick(&mut self, kind: Kind, pos: BlockPos, id: u16, delay: u32, priority: i8) {
        let Some(local) = LocalPos::from_block(pos) else {
            return;
        };
        let at = ChunkPos::of_block(pos);
        // A request for a tick that is already waiting changes nothing, and
        // blocks make many of those. The chunk is only looked at for it:
        // taking a chunk to change makes a save under way copy it first.
        match self.ticks(at) {
            Some(ticks) if ticks.is_queued(kind, local, id) => return,
            None if !self.tick_chunk_loaded(at) => return,
            _ => {}
        }
        let now = self.game_time();
        let order = self.next_order();
        let ticks = self.edit_ticks(at).get_or_insert_with(|| {
            Box::new(ChunkTicks {
                live: true,
                saved_at: now,
                ..ChunkTicks::default()
            })
        });
        ticks.push(
            kind,
            Tick {
                pos: local,
                id,
                due: now.saturating_add(i64::from(delay)),
                priority,
                order,
            },
        );
        if matches!(kind, Kind::Block) {
            self.trace_tick(pos, id, delay, priority);
        }
        self.ticking_mut().insert(at);
    }

    /// Takes a phase's work before it runs, so ticks scheduled by those
    /// callbacks are picked up during the next pass of this phase.
    fn due_ticks(&mut self, kind: Kind) -> Vec<(BlockPos, u16)> {
        let mut due = Vec::new();
        self.collect_due(kind, &mut due);
        due
    }

    fn collect_due(&mut self, kind: Kind, due: &mut Vec<(BlockPos, u16)>) {
        const MAX_TICKS: usize = 65_536;
        let now = self.game_time();
        let mut heads: BinaryHeap<_> = self
            .ticking()
            .iter()
            .filter_map(|&at| {
                let ticks = self.ticks(at)?;
                let head = ready(ticks, kind, now, at)?;
                self.ready(at).then_some(head)
            })
            .collect();

        while due.len() < MAX_TICKS {
            let Some(Reverse((_, _, x, z))) = heads.pop() else {
                break;
            };
            let at = ChunkPos { x, z };
            let slot = self.edit_ticks(at);
            let ticks = slot.as_mut().expect("indexed queue");
            let tick = ticks.queues[kind as usize].pop().expect("due tick");
            due.push((tick.pos.world_pos(at), tick.id));

            if let Some(head) = ready(ticks, kind, now, at) {
                heads.push(head);
            } else if ticks.is_empty() {
                *slot = None;
                self.ticking_mut().remove(&at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_repeated_ticks_matches_individual_insertion() {
        let at = ChunkPos { x: -1, z: 2 };
        let kind = Kind::Fluid;
        let mut expected = ChunkTicks::default();
        let mut entries = Vec::new();
        for i in 0..384 {
            let pos = LocalPos::from_index(i * 37 % 128);
            let name = if i % 3 == 0 {
                "minecraft:lava"
            } else {
                "minecraft:water"
            };
            let delay = 9 - (i % 17) as i32;
            let priority = (i % 9) as i32 - 4;
            let world = pos.world_pos(at);
            entries.push(Tag::compound(
                Compound::new()
                    .with("i", name)
                    .with("x", world.x)
                    .with("y", world.y)
                    .with("z", world.z)
                    .with("t", delay)
                    .with("p", priority),
            ));
            expected.insert(
                kind,
                Tick {
                    due: i64::from(delay),
                    priority: priority.clamp(-3, 3) as i8,
                    order: expected.saved_len(kind) as i64,
                    pos,
                    id: kind.id(name).unwrap(),
                },
            );
        }
        let mut extra = Compound::new().with(kind.key(), Tag::list(entries));
        let mut loaded = ChunkTicks::load(at, &mut extra).unwrap();
        loaded.activate(100);
        expected.activate(100);
        assert!(loaded.queues == expected.queues);
    }
}
