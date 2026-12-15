//! Per-chunk pending ticks, saved as delays relative to the current game time.
//! Only chunks with pending work appear in the world index.

use std::{cmp::Reverse, collections::BinaryHeap};

use glowberry_data::{BlockId, FluidId};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use crate::block_entity::LocalPos;

use super::{
    World,
    chunk::{Chunk, ChunkPos},
};

#[derive(Clone, Copy)]
pub enum Kind {
    Block = 0,
    Fluid = 1,
}

impl Kind {
    pub(super) const ALL: [Self; 2] = [Self::Block, Self::Fluid];

    pub(super) fn key(self) -> &'static str {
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
    pub(super) fn freeze_at(&mut self, now: i64) {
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
                        tick.order = ticks.queues[kind as usize].len() as i64;
                        ticks.insert(kind, tick);
                    }
                } else {
                    unrecognised.push(entry);
                }
            }
            if !unrecognised.is_empty() {
                extra.insert(kind.key(), Tag::list(unrecognised));
            }
        }
        result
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

    pub(super) fn saved_len(&self, kind: Kind) -> usize {
        self.queues[kind as usize].len()
    }

    /// Visits saved ticks for `kind` in insertion order without building NBT compounds.
    pub(super) fn for_each_saved(
        &self,
        kind: Kind,
        at: ChunkPos,
        now: i64,
        mut visit: impl FnMut(&'static str, BlockPos, i32, i32),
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
            visit(kind.name(tick.id), pos, delay, i32::from(tick.priority));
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
pub(super) struct BlockEvents {
    queue: Vec<BlockEvent>,
    run: usize,
    deferred: usize,
}

/// The block ticks being run this game tick, kept so a block can ask
/// whether its own is still to come.
#[derive(Default)]
pub(super) struct TickRun {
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

impl World {
    pub fn schedule_block_tick(&mut self, pos: BlockPos, block: BlockId, delay: u32) {
        self.schedule_tick(Kind::Block, pos, block.0, delay, 0);
    }

    /// Schedules a block tick with one of vanilla's priorities, -3 to 3,
    /// lowest first among ticks due together.
    pub fn schedule_block_tick_at(
        &mut self,
        pos: BlockPos,
        block: BlockId,
        delay: u32,
        priority: i8,
    ) {
        self.schedule_tick(Kind::Block, pos, block.0, delay, priority);
    }

    /// Whether `block` has a tick waiting at `pos`. One taken for this game
    /// tick's run no longer counts.
    pub fn has_block_tick(&self, pos: BlockPos, block: BlockId) -> bool {
        let Some(local) = LocalPos::from_block(pos) else {
            return false;
        };
        self.chunks
            .get(&ChunkPos::of_block(pos))
            .and_then(|chunk| chunk.ticks.as_deref())
            .is_some_and(|ticks| {
                ticks.queues[Kind::Block as usize]
                    .iter()
                    .any(|tick| tick.pos == local && tick.id == block.0)
            })
    }

    /// Whether `block` at `pos` is among this game tick's block ticks and
    /// has yet to run.
    pub fn block_tick_runs_now(&self, pos: BlockPos, block: BlockId) -> bool {
        let run = &self.tick_run;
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
    pub fn begin_block_ticks(&mut self) {
        let mut due = std::mem::take(&mut self.tick_run.due);
        due.clear();
        self.collect_due(Kind::Block, &mut due);
        let mut sorted = std::mem::take(&mut self.tick_run.sorted);
        sorted.clear();
        if due.len() >= TickRun::SORT_FROM {
            sorted.extend(
                due.iter()
                    .enumerate()
                    .map(|(turn, &(pos, block))| (pos.x, pos.y, pos.z, block, turn as u32)),
            );
            sorted.sort_unstable();
        }
        self.tick_run = TickRun {
            due,
            next: 0,
            sorted,
        };
    }

    pub fn next_block_tick(&mut self) -> Option<(BlockPos, u16)> {
        let tick = self.tick_run.due.get(self.tick_run.next).copied()?;
        self.tick_run.next += 1;
        Some(tick)
    }

    /// Queues a block event for this tick's block event phase. Asking twice
    /// for one that has yet to run is asking once.
    pub fn queue_block_event(&mut self, event: BlockEvent) {
        #[cfg(test)]
        if let Some(trace) = &mut self.trace {
            trace.push(super::Traced::Event(event));
        }
        if !self.block_events.queue[self.block_events.run..].contains(&event) {
            self.block_events.queue.push(event);
        }
    }

    /// The next block event to run. Events queued while others run join the
    /// end of the same run.
    pub fn take_block_event(&mut self) -> Option<BlockEvent> {
        let events = &mut self.block_events;
        let event = events.queue.get(events.run).copied()?;
        events.run += 1;
        Some(event)
    }

    /// Keeps the event just taken for a later tick: its chunk isn't there.
    pub fn defer_block_event(&mut self) {
        let events = &mut self.block_events;
        events.queue.swap(events.deferred, events.run - 1);
        events.deferred += 1;
    }

    /// Ends the block event phase, leaving only the deferred events queued.
    pub fn finish_block_events(&mut self) {
        let events = &mut self.block_events;
        events.queue.truncate(events.deferred);
        events.run = 0;
        events.deferred = 0;
    }

    pub(crate) fn schedule_tick(
        &mut self,
        kind: Kind,
        pos: BlockPos,
        id: u16,
        delay: u32,
        priority: i8,
    ) {
        let Some(local) = LocalPos::from_block(pos) else {
            return;
        };
        let at = ChunkPos::of_block(pos);
        // A request for a tick that is already waiting changes nothing, and
        // blocks make many of those. The chunk is only looked at for it:
        // taking a chunk to change makes a save under way copy it first.
        let queued = |chunk: &Chunk| {
            chunk
                .ticks
                .as_ref()
                .is_some_and(|ticks| ticks.is_queued(kind, local, id))
        };
        if self.chunks.get(&at).is_none_or(queued) {
            return;
        }
        let Some(chunk) = self.chunks.get_mut(&at) else {
            return;
        };
        let ticks = chunk.ticks.get_or_insert_with(|| {
            Box::new(ChunkTicks {
                live: true,
                saved_at: self.time,
                ..ChunkTicks::default()
            })
        });
        ticks.push(
            kind,
            Tick {
                pos: local,
                id,
                due: self.time.saturating_add(i64::from(delay)),
                priority,
                order: self.next_tick_order,
            },
        );
        #[cfg(test)]
        if matches!(kind, Kind::Block)
            && let Some(trace) = &mut self.trace
        {
            trace.push(super::Traced::Scheduled(pos, id, delay, priority));
        }
        self.next_tick_order += 1;
        self.ticking.insert(at);
        chunk.dirty = true;
    }

    /// Takes a phase's work before it runs, so ticks scheduled by those
    /// callbacks are picked up during the next pass of this phase.
    pub fn due_ticks(&mut self, kind: Kind) -> Vec<(BlockPos, u16)> {
        let mut due = Vec::new();
        self.collect_due(kind, &mut due);
        due
    }

    fn collect_due(&mut self, kind: Kind, due: &mut Vec<(BlockPos, u16)>) {
        const MAX_TICKS: usize = 65_536;
        let now = self.time;
        let mut heads: BinaryHeap<_> = self
            .ticking
            .iter()
            .filter_map(|&at| {
                let ticks = self.chunks.get(&at)?.ticks.as_deref()?;
                let head = ready(ticks, kind, now, at)?;
                // A bounded simulation has no more chunks to wait for.
                #[cfg(feature = "block-updates")]
                if self.bounds.is_some() {
                    return Some(head);
                }
                // Glowberry loads only the player's view. Keep due work pending
                // until its one-chunk neighbourhood is present, as at a vanilla
                // ticking boundary. The flow search never reaches further.
                (-1..=1)
                    .all(|dz| {
                        (-1..=1).all(|dx| {
                            self.chunks.contains_key(&ChunkPos {
                                x: at.x + dx,
                                z: at.z + dz,
                            })
                        })
                    })
                    .then_some(head)
            })
            .collect();

        while due.len() < MAX_TICKS {
            let Some(Reverse((_, _, x, z))) = heads.pop() else {
                break;
            };
            let at = ChunkPos { x, z };
            let chunk = self.chunks.get_mut(&at).expect("indexed chunk");
            let ticks = chunk.ticks.as_mut().expect("indexed queue");
            let tick = ticks.queues[kind as usize].pop().expect("due tick");
            due.push((tick.pos.world_pos(at), tick.id));
            chunk.dirty = true;
            if let Some(head) = ready(ticks, kind, now, at) {
                heads.push(head);
            } else if ticks.is_empty() {
                chunk.ticks = None;
                self.ticking.remove(&at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::block;

    use super::*;
    use crate::world::{storage, tests::scratch_world};

    fn saved_tick(name: &str, pos: BlockPos, delay: i32, priority: i32) -> Tag {
        Compound::new()
            .with("i", name)
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("t", delay)
            .with("p", priority)
            .into()
    }

    #[test]
    fn vanilla_tick_delays_and_priority_survive_the_write_queue() {
        scratch_world("scheduled-save", |world| {
            let at = ChunkPos { x: 0, z: 0 };
            let stone = block::STONE.block();
            let water = block::WATER.data().fluid.kind().0;
            let west = BlockPos::new(4, 0, 4);
            let centre = BlockPos::new(5, 0, 4);
            let east = BlockPos::new(6, 0, 4);
            let mut data = storage::save(at, &Chunk::empty(), 80);
            data.extra.insert(
                "block_ticks",
                Tag::list(vec![
                    saved_tick(stone.name(), west, 8, 0),
                    saved_tick(stone.name(), centre, 8, -2),
                ]),
            );
            data.extra.insert(
                "fluid_ticks",
                Tag::list(vec![
                    saved_tick("minecraft:water", east, 12, 0),
                    saved_tick("mod:custom_fluid", centre, 7, 0),
                ]),
            );

            let mut chunk = storage::load(data, glowberry_light::Height::OVERWORLD).unwrap();
            chunk.ticks.as_mut().unwrap().activate(100);
            world.time = 105;
            world.chunks.insert(at, Box::new(chunk));
            world.ticking.insert(at);

            // A duplicate request leaves the earlier request and its priority alone.
            world.schedule_block_tick(centre, stone, 0);
            assert!(world.due_ticks(Kind::Block).is_empty());

            let queued = world.chunks.get_mut(&at).unwrap();
            let nbt = storage::save(at, queued, 105);
            assert_eq!(
                nbt.extra.list("block_ticks").unwrap(),
                &[
                    saved_tick(stone.name(), west, 3, 0),
                    saved_tick(stone.name(), centre, 3, -2),
                ]
            );
            assert_eq!(
                nbt.extra.list("fluid_ticks").unwrap(),
                &[
                    saved_tick("mod:custom_fluid", centre, 7, 0),
                    saved_tick("minecraft:water", east, 7, 0),
                ]
            );

            // The same chunk can be requested before it reaches the region file.
            let pending = queued.ticks.as_mut().unwrap();
            pending.freeze_at(105);
            pending.activate(200);
            world.time = 202;
            assert!(world.due_ticks(Kind::Block).is_empty());
            world.time = 203;
            assert_eq!(
                world.due_ticks(Kind::Block),
                [(centre, stone.0), (west, stone.0)]
            );
            assert!(world.due_ticks(Kind::Fluid).is_empty());
            world.time = 207;
            assert_eq!(world.due_ticks(Kind::Fluid), [(east, water)]);
            assert!(world.chunks[&at].ticks.is_none());
        });
    }
}
