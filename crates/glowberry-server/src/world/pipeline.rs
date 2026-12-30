//! Generating chunks in stages, on the chunk IO thread.
//!
//! Vanilla generates a chunk's terrain (noise, surface and carvers) on
//! its own, but its features write into the eight neighbours, so a chunk can
//! only be decorated once its neighbours have terrain, and is only finished
//! once its neighbours are decorated too: after that nothing writes into it
//! again. `tools/feature-probe pyramid` shows those dependencies.
//!
//! Terrain and decoration run on the worldgen pool. A decoration job
//! borrows all nine chunks it may touch, so two jobs never share a chunk.
//! A finished chunk goes to the game and leaves the pipeline.
//!
//! A small cache keeps recent partial chunks near player views. When a
//! partial leaves the cache, any feature writes or stage changes are
//! saved as vanilla saves them, at status `terrain` or `features`.

use crate::host::Instant;
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use glowberry_light::BorderFaces;

use super::{
    View,
    chunk::{Chunk, ChunkPos},
    generation::{Done, Job, Pool},
};

/// A 3x3 chunk region lent to decoration or pre-lighting, centred at slot 4.
pub(super) type ChunkRegion = Box<[Option<Box<Chunk>>; 9]>;

/// Outer-face snapshots for finished neighbours absent from a pre-lighting region.
pub(super) type BorderRegion = Box<[Option<Arc<BorderFaces>>; 9]>;

/// How far generation has got with a chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Terrain, surface and carvers.
    Terrain,
    /// Its own features placed. Neighbours may still write into it.
    Decorated,
}

/// What the world holds for a chunk the pipeline needs.
pub enum Stored {
    /// Nothing: it is generated.
    Absent,
    /// Vanilla saved metadata before generating the terrain.
    Early(Box<Chunk>),
    /// Finished. It can't be written to any more, so it stands in as air.
    Full,
    /// Saved part way through generation.
    Partial(Box<Chunk>, Stage),
}

struct Slot {
    /// `None` while a worker has it.
    chunk: Option<Box<Chunk>>,
    stage: Stage,
    /// Whether decoration advanced its stage or wrote to it since it was
    /// generated or read from storage. Writes include block entities and ticks.
    written: bool,
}

impl Slot {
    /// A partial chunk read back from disk or the write queue.
    fn stored(chunk: Box<Chunk>, stage: Stage) -> Self {
        Self {
            chunk: Some(chunk),
            stage,
            written: false,
        }
    }
}

/// Sweep periodically while busy, and immediately when a burst ends or
/// the views change.
const SWEEP: Duration = Duration::from_secs(1);
/// Global limit on partials retained solely for future requests.
const PARTIAL_CACHE: usize = 64;
/// How long an idle pipeline keeps cached partial chunks before saving or dropping them.
const PARTIAL_IDLE: Duration = Duration::from_secs(5);

/// Row priority and deterministic decoration are exclusive to offline benchmarks.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Order {
    #[default]
    Live,
    Rows,
    Ordered,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handoff {
    Fresh,
    Saved,
}

pub struct Pipeline {
    pool: Pool,
    slots: HashMap<ChunkPos, Slot>,
    /// Chunks whose terrain is queued or running.
    queued: HashSet<ChunkPos>,
    /// Finished chunks met as neighbours.
    finished: HashSet<ChunkPos>,
    /// Full chunks still with the game, including those it has saved.
    handed_off: HashMap<ChunkPos, Handoff>,
    /// Handed off chunks whose pre-light job has not yet returned its borders.
    prelighting: HashSet<ChunkPos>,
    /// Diagonal light during population. The game refreshes a snapshot
    /// on the next load beside an edited chunk. A full save supersedes it.
    borders: HashMap<ChunkPos, Arc<BorderFaces>>,
    wanted: HashSet<ChunkPos>,
    views: Vec<View>,
    /// Work to revisit when a request arrives or a job releases its chunks.
    check_centres: Vec<(u32, ChunkPos)>,
    check_finished: Vec<ChunkPos>,
    jobs: usize,
    last_sweep: Instant,
    idle_since: Option<Instant>,
    sweep_now: bool,
    was_busy: bool,
    pub(super) order: Order,
    pub(super) prelight: bool,
    /// Whether decoration and pre-light jobs may run concurrently on workers
    /// (native multi-worker pool, or an external embedded worldgen host once
    /// it holds more than one job in flight).
    pub(super) parallel_workers: bool,
}

pub(super) fn around(
    pos: ChunkPos,
    radius: i32,
) -> impl DoubleEndedIterator<Item = ChunkPos> + Clone {
    (-radius..=radius).flat_map(move |dz| {
        (-radius..=radius).map(move |dx| ChunkPos {
            x: pos.x + dx,
            z: pos.z + dz,
        })
    })
}

fn needed(wanted: &HashSet<ChunkPos>, pos: ChunkPos, margin: i32) -> bool {
    around(pos, margin).any(|target| wanted.contains(&target))
}

fn priority(views: &[View], order: Order, pos: ChunkPos, margin: i32) -> u32 {
    // Dependencies inherit the priority of the closest target they can unblock.
    if order == Order::Rows && views.is_empty() {
        return (pos.z.saturating_sub(margin) as u32) ^ 0x8000_0000;
    }
    views
        .iter()
        .filter_map(|view| view.distance(pos, margin as u32))
        .min()
        .unwrap_or(0)
}

impl Pipeline {
    pub fn new(pool: Pool) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            prelight: pool.max_threads() > 0,
            #[cfg(target_arch = "wasm32")]
            prelight: false,
            #[cfg(not(target_arch = "wasm32"))]
            parallel_workers: pool.max_threads() > 1,
            #[cfg(target_arch = "wasm32")]
            parallel_workers: false,
            pool,
            slots: HashMap::new(),
            queued: HashSet::new(),
            finished: HashSet::new(),
            handed_off: HashMap::new(),
            prelighting: HashSet::new(),
            borders: HashMap::new(),
            wanted: HashSet::new(),
            views: Vec::new(),
            check_centres: Vec::new(),
            check_finished: Vec::new(),
            jobs: 0,
            last_sweep: Instant::now(),
            idle_since: None,
            sweep_now: false,
            was_busy: false,
            order: Order::Live,
        }
    }

    /// Drops queued work for views that have moved or gone away. Workers
    /// finish any jobs they have already claimed.
    pub fn set_views(&mut self, views: Vec<View>, mut cancelled: impl FnMut(ChunkPos)) {
        self.views = views;
        self.wanted.retain(|&pos| {
            let keep = self.views.iter().any(|view| view.contains(pos));
            if !keep {
                cancelled(pos);
            }
            keep
        });
        // Dropping a wanted chunk can release distance-2 decoration waits on
        // remaining wanted chunks.
        self.check_finished.extend(self.wanted.iter().copied());
        for job in self.pool.reprioritise(|job| {
            let (pos, margin) = job.target();
            self.needed(pos, margin)
                .then(|| priority(&self.views, self.order, pos, margin))
        }) {
            self.jobs -= 1;
            match job {
                Job::MapWork(_) => unreachable!("map searches survive view changes"),
                Job::Terrain(pos, _) => {
                    self.queued.remove(&pos);
                }
                Job::Decorate(centre, region) => {
                    self.return_region(centre, *region, None);
                }
                Job::Prelight(..) => unreachable!("lighting survives view changes"),
                #[cfg(not(target_arch = "wasm32"))]
                Job::EncodeSave(..) => {
                    unreachable!("non-worldgen jobs are never cancelled")
                }
            }
        }
        self.sweep_now = true;
    }

    pub(super) fn map_work(&self, search: super::maps::Work) {
        self.pool.submit(Job::MapWork(search), 0);
    }

    pub fn abandon(&mut self) {
        self.set_views(Vec::new(), |_| {});
    }

    /// Whether the pipeline has work under way.
    pub fn is_busy(&self) -> bool {
        !self.wanted.is_empty() || self.jobs > 0 || !self.prelighting.is_empty()
    }

    /// Whether the pipeline is idle but still holds cached partial chunks.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_idle_partials(&self) -> bool {
        !self.is_busy() && !self.slots.is_empty()
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn take_job(&self) -> Option<Job> {
        self.pool.take()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn max_threads(&self) -> usize {
        self.pool.max_threads()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn submit_save(&self, job: super::generation::SaveJob) {
        self.pool.submit_save(job);
    }

    /// Snapshot queued loans as well as chunks still in their slots.
    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn visit_partials(&self, mut save: impl FnMut(ChunkPos, &Chunk, Stage)) {
        for (&pos, slot) in &self.slots {
            if let Some(chunk) = &slot.chunk {
                save(pos, chunk, slot.stage);
            }
        }
        self.pool.visit_pending(|job| match job {
            Job::Decorate(centre, region) => {
                for (pos, chunk) in around(*centre, 1).zip(region.iter()) {
                    if let Some(chunk) = chunk {
                        save(pos, chunk, self.slots[&pos].stage);
                    }
                }
            }
            Job::Prelight(centre, _, region, _) => {
                for (pos, chunk) in around(*centre, 1).zip(region.iter()) {
                    if let Some(chunk) = chunk {
                        let stage = if pos == *centre {
                            Stage::Decorated
                        } else {
                            self.slots[&pos].stage
                        };
                        save(pos, chunk, stage);
                    }
                }
            }
            _ => {}
        });
    }

    pub fn submit_prelight(
        &self,
        pos: ChunkPos,
        seq: u64,
        region: ChunkRegion,
        borders: BorderRegion,
    ) {
        self.pool.submit_prelight(pos, seq, region, borders);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn pool_metrics(&self) -> super::generation::PoolSnapshot {
        self.pool.metrics()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn slots_len(&self) -> usize {
        self.slots.len()
    }

    pub fn has_partial(&self, pos: ChunkPos) -> bool {
        self.slots.contains_key(&pos) || self.queued.contains(&pos)
    }

    pub fn partial_chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.slots.get(&pos).and_then(|slot| slot.chunk.as_deref())
    }

    /// Asks for the finished chunk at `pos`, maybe already partly made.
    pub fn want(&mut self, pos: ChunkPos, stored: Stored) {
        if self.wanted.insert(pos) {
            if !self.has_partial(pos) {
                self.accept_stored(pos, stored);
            }
            self.check_centres_around(pos, 1);
            self.check_finished.push(pos);
        }
    }

    fn needed(&self, pos: ChunkPos, margin: i32) -> bool {
        needed(&self.wanted, pos, margin)
    }

    fn check_centres_around(&mut self, pos: ChunkPos, radius: i32) {
        let views = &self.views;
        let order = self.order;
        self.check_centres.extend(
            around(pos, radius)
                .rev()
                .map(|centre| (priority(views, order, centre, 1), centre)),
        );
    }

    pub fn handed_off(&self, pos: ChunkPos) -> bool {
        self.handed_off.contains_key(&pos)
    }

    pub fn loaded(&mut self, pos: ChunkPos) {
        self.handed_off.insert(pos, Handoff::Saved);
    }

    pub fn remember_border(&mut self, pos: ChunkPos, border: Arc<BorderFaces>) {
        if self.needed(pos, 2) {
            self.borders.insert(pos, border);
        }
    }

    /// A full save includes the game thread's light edits since promotion.
    /// Future loans can read it from the queue and then from disk.
    pub fn saving_full(&mut self, pos: ChunkPos) {
        self.borders.remove(&pos);
    }

    pub fn full_saved(&mut self, pos: ChunkPos) {
        if let Some(state) = self.handed_off.get_mut(&pos) {
            *state = Handoff::Saved;
        }
    }

    /// Until the first full save, the disk holds at most a partial.
    pub fn unsaved(&self, pos: ChunkPos) -> bool {
        self.handed_off.get(&pos) == Some(&Handoff::Fresh)
    }

    /// The chunk is on disk or in the write queue. A neighbour waiting on
    /// a distant job must still find it finished after the game drops it.
    pub fn released(&mut self, pos: ChunkPos) {
        if self.handed_off.remove(&pos).is_some() && self.needed(pos, 2) {
            self.finished.insert(pos);
        }
    }

    fn is_finished(&self, pos: ChunkPos) -> bool {
        self.handed_off(pos) || self.finished.contains(&pos)
    }

    /// Takes back a finished job.
    pub fn done(&mut self, done: Done) {
        self.jobs -= 1;
        match done {
            Done::Terrain(pos, chunk) => {
                self.queued.remove(&pos);
                let slot = Slot {
                    chunk: Some(chunk),
                    stage: Stage::Terrain,
                    written: false,
                };
                self.slots.insert(pos, slot);
                self.check_centres_around(pos, 1);
            }
            Done::Decorated {
                centre,
                region,
                decoration,
            } => {
                self.return_region(centre, *region, Some(decoration.written));
            }
        }
    }

    /// Restores a loan, including an untouched region from a cancelled job.
    fn return_region(
        &mut self,
        centre: ChunkPos,
        region: [Option<Box<Chunk>>; 9],
        written: Option<[bool; 9]>,
    ) {
        for (index, (pos, chunk)) in around(centre, 1).zip(region).enumerate() {
            let Some(mut chunk) = chunk else { continue };
            let slot = self
                .slots
                .get_mut(&pos)
                .expect("a lent chunk keeps its slot");
            if let Some(written) = written {
                if written[index] || pos == centre {
                    slot.written = true;
                    // Decoration changed blocks here, so any cached prelight is stale.
                    if chunk.light.has_levels() {
                        chunk.light = glowberry_light::ChunkLight::new(chunk.light.height());
                    }
                }
                if pos == centre {
                    slot.stage = Stage::Decorated;
                }
            }
            slot.chunk = Some(chunk);
        }
        self.check_centres_around(centre, 2);
        self.check_finished.extend(around(centre, 2).rev());
    }

    /// Returns neighbours borrowed for pre-lighting to their slots without
    /// marking them written, records the finished centre's outer faces while
    /// nearby chunks still want them, and hands back the finished centre chunk.
    pub fn return_prelight(
        &mut self,
        centre: ChunkPos,
        region: [Option<Box<Chunk>>; 9],
        border: Option<Arc<BorderFaces>>,
    ) -> Box<Chunk> {
        self.prelighting.remove(&centre);
        if let Some(border) = border {
            self.remember_border(centre, border);
        }
        let mut finished = None;
        for (pos, chunk) in around(centre, 1).zip(region) {
            let Some(mut chunk) = chunk else { continue };
            if pos == centre {
                finished = Some(chunk);
            } else {
                // Only keep cached isolated pre-light on neighbours that are
                // themselves wanted; outer-rim partials are never promoted and
                // would otherwise inflate peak and settled RAM.
                if !self.wanted.contains(&pos) && chunk.light.has_levels() {
                    chunk.light = glowberry_light::ChunkLight::new(chunk.light.height());
                }
                let slot = self
                    .slots
                    .get_mut(&pos)
                    .expect("a prelight neighbour keeps its slot");
                slot.chunk = Some(chunk);
            }
        }
        self.check_centres_around(centre, 2);
        self.check_finished.extend(around(centre, 2).rev());
        finished.expect("prelight region holds its centre chunk")
    }

    /// Starts work unblocked by the latest request or completion.
    ///
    /// Decoration runs before pre-light borrowing so finished chunks never
    /// steal partial neighbours out from under ready decoration jobs.
    pub fn pump(
        &mut self,
        stored: &mut impl FnMut(ChunkPos) -> Stored,
    ) -> Vec<(ChunkPos, ChunkRegion, BorderRegion)> {
        let mut out = Vec::new();
        // Neighbouring candidates compete for loans in the same region.
        self.check_centres
            .sort_by_key(|&(distance, _)| Reverse(distance));
        while let Some((distance, centre)) = self.check_centres.pop() {
            if self.needed(centre, 1) {
                self.try_decorate(centre, distance, stored);
            }
        }
        self.finish_ready(&mut out);
        out
    }

    fn finish_ready(&mut self, out: &mut Vec<(ChunkPos, ChunkRegion, BorderRegion)>) {
        while let Some(pos) = self.check_finished.pop() {
            if self.wanted.contains(&pos)
                && let Some((region, borders)) = self.take_if_finished(pos)
            {
                self.handed_off.insert(pos, Handoff::Fresh);
                self.prelighting.insert(pos);
                self.wanted.remove(&pos);
                out.push((pos, region, borders));
            }
        }
    }

    /// Keeps active dependencies and a bounded set of other partials near
    /// player views. Saves evicted partials whose terrain cannot be rebuilt.
    pub fn sweep(&mut self) -> Vec<(ChunkPos, Box<Chunk>, Stage)> {
        if self.order == Order::Rows {
            super::timing::partials(self.slots.len());
        }
        let busy = self.is_busy();
        let evict_idle = if busy {
            self.idle_since = None;
            false
        } else {
            let since = *self.idle_since.get_or_insert_with(Instant::now);
            !self.slots.is_empty() && since.elapsed() >= PARTIAL_IDLE
        };
        let became_idle = std::mem::replace(&mut self.was_busy, busy) && !busy;
        if !std::mem::take(&mut self.sweep_now)
            && !became_idle
            && !evict_idle
            && self.last_sweep.elapsed() < SWEEP
        {
            return Vec::new();
        }
        self.last_sweep = Instant::now();
        let mut keep = Vec::new();
        let mut discard = Vec::new();
        for (&pos, slot) in &self.slots {
            if slot.chunk.is_none() || self.needed(pos, 2) {
                continue;
            }
            if !evict_idle
                && let Some(distance) = self
                    .views
                    .iter()
                    .filter_map(|view| view.distance(pos, 2))
                    .min()
            {
                keep.push((distance, !slot.written, pos.x, pos.z));
            } else {
                discard.push(pos);
            }
        }
        if keep.len() > PARTIAL_CACHE {
            keep.select_nth_unstable(PARTIAL_CACHE);
            discard.extend(
                keep[PARTIAL_CACHE..]
                    .iter()
                    .map(|&(_, _, x, z)| ChunkPos { x, z }),
            );
        }
        self.finished.retain(|&pos| needed(&self.wanted, pos, 2));
        self.borders.retain(|&pos, _| needed(&self.wanted, pos, 2));
        if self.borders.is_empty() && self.borders.capacity() > 0 {
            self.borders = HashMap::new();
        }
        let mut out = Vec::new();
        for pos in discard {
            let slot = self.slots.remove(&pos).expect("listed above");
            if slot.written {
                out.push((pos, slot.chunk.expect("listed above"), slot.stage));
            }
        }
        if self.slots.is_empty() && self.slots.capacity() > 0 {
            self.slots = HashMap::new();
        }
        if self.finished.is_empty() && self.finished.capacity() > 64 {
            self.finished = HashSet::new();
        }
        if self.queued.is_empty() && self.queued.capacity() > 64 {
            self.queued = HashSet::new();
        }
        if self.check_centres.is_empty() && self.check_centres.capacity() > 64 {
            self.check_centres = Vec::new();
        }
        if self.check_finished.is_empty() && self.check_finished.capacity() > 64 {
            self.check_finished = Vec::new();
        }
        // Drop cached isolated pre-light on idle partials kept only in the
        // partial cache so settled memory matches main.
        for (&pos, slot) in &mut self.slots {
            if !needed(&self.wanted, pos, 2)
                && let Some(chunk) = &mut slot.chunk
                && chunk.light.has_levels()
            {
                chunk.light = glowberry_light::ChunkLight::new(chunk.light.height());
            }
        }
        out
    }

    fn is_decorated(&self, pos: ChunkPos) -> bool {
        self.is_finished(pos)
            || self
                .slots
                .get(&pos)
                .is_some_and(|slot| slot.stage == Stage::Decorated)
    }

    /// The chunk at `pos` together with any decorated neighbours currently in
    /// `slots` (and outer-face sky snapshots for already finished diagonal
    /// neighbours), once `pos` and its eight neighbours are decorated, free, no
    /// in-flight pre-light still owns an adjacent border, and no needed
    /// decoration still writes into any borrowed neighbour.
    fn take_if_finished(&mut self, pos: ChunkPos) -> Option<(ChunkRegion, BorderRegion)> {
        let ready = around(pos, 1).all(|n| {
            if self.prelighting.contains(&n) {
                return false;
            }
            if self.is_finished(n) {
                return true;
            }
            let Some(slot) = self.slots.get(&n) else {
                return false;
            };
            if slot.stage != Stage::Decorated || slot.chunk.is_none() {
                return false;
            }
            // With multiple workers (or external embedded worldgen workers), a
            // concurrent completion can try to decorate a distance-2 centre
            // while `n` is lent to an in-flight pre-light, scrambling
            // decoration order and invalidating cached pre-light. Wait for
            // needed distance-2 decorations before borrowing `n`. View-edge
            // neighbours have no needed decoration beyond the view, so
            // view-edge chunks still promote and populate straight away.
            !self.parallel_workers
                || n == pos
                || around(n, 1).all(|d| !self.needed(d, 1) || self.is_decorated(d))
        });
        if !ready {
            return None;
        }
        let mut centre = self.slots.remove(&pos)?.chunk?;
        centre.remember_support(pos, |other| self.partial_chunk(other));
        let mut region: Box<[Option<Box<Chunk>>; 9]> = Box::default();
        let mut borders: Box<[Option<Arc<BorderFaces>>; 9]> = Box::default();
        for (slot_idx, ((dst, border_dst), n)) in region
            .iter_mut()
            .zip(borders.iter_mut())
            .zip(around(pos, 1))
            .enumerate()
        {
            if let Some(slot) = self.slots.get_mut(&n) {
                *dst = slot.chunk.take();
                // This is the last loan that includes both chunks. The centre
                // may already have unloaded by the time its neighbour arrives.
                if matches!(slot_idx, 1 | 3 | 5 | 7)
                    && let Some(neighbour) = dst
                {
                    neighbour.remember_support(n, |other| (other == pos).then_some(&centre));
                }
            } else if matches!(slot_idx, 0 | 2 | 6 | 8) {
                // Only diagonal finished neighbours need outer-face snapshots:
                // cardinal finished neighbours are already in World and settle
                // directly on the game thread's drain before population.
                *border_dst = self.borders.get(&n).cloned();
            }
        }
        region[4] = Some(centre);
        Some((region, borders))
    }

    /// Decorates `pos` if it needs it and its neighbours are ready, asking
    /// for their terrain if they aren't.
    fn try_decorate(
        &mut self,
        pos: ChunkPos,
        distance: u32,
        stored: &mut impl FnMut(ChunkPos) -> Stored,
    ) {
        let mut ready = self.ensure_terrain(pos, stored);
        if self.is_finished(pos)
            || self
                .slots
                .get(&pos)
                .is_some_and(|slot| slot.stage == Stage::Decorated || slot.chunk.is_none())
        {
            return;
        }
        for neighbour in around(pos, 1).filter(|&neighbour| neighbour != pos) {
            ready &= self.ensure_terrain(neighbour, stored);
        }
        if !ready {
            return;
        }
        // Centres of the same colour have disjoint 3 by 3 loans. Only
        // overlapping jobs need to agree on an order. return_region revisits
        // all the centres waiting here when a predecessor finishes.
        if self.order == Order::Ordered {
            let colour = |p: ChunkPos| (p.z.rem_euclid(3), p.x.rem_euclid(3));
            if around(pos, 2).any(|other| {
                colour(other) < colour(pos)
                    && !self.is_finished(other)
                    && !self
                        .slots
                        .get(&other)
                        .is_some_and(|s| s.stage == Stage::Decorated)
                    && self.needed(other, 1)
            }) {
                return;
            }
        }
        let mut region: Box<[Option<Box<Chunk>>; 9]> = Box::default();
        for (slot, neighbour) in region.iter_mut().zip(around(pos, 1)) {
            *slot = self
                .slots
                .get_mut(&neighbour)
                .and_then(|slot| slot.chunk.take());
        }
        self.jobs += 1;
        self.pool.submit(Job::Decorate(pos, region), distance);
    }

    /// Whether the chunk at `pos` has its terrain and is free to lend, or
    /// is finished. Starts on its terrain if nothing is under way.
    fn ensure_terrain(
        &mut self,
        pos: ChunkPos,
        stored: &mut impl FnMut(ChunkPos) -> Stored,
    ) -> bool {
        if let Some(slot) = self.slots.get(&pos) {
            return slot.chunk.is_some();
        }
        if self.is_finished(pos) {
            return true;
        }
        if self.queued.contains(&pos) {
            return false;
        }
        self.accept_stored(pos, stored(pos))
    }

    fn accept_stored(&mut self, pos: ChunkPos, stored: Stored) -> bool {
        if self.order == Order::Ordered
            && matches!(stored, Stored::Full | Stored::Partial(_, Stage::Decorated))
        {
            // A predecessor on the previous strip can already be on disk.
            self.check_centres_around(pos, 2);
        }
        match stored {
            Stored::Absent => self.queue_terrain(pos, None),
            Stored::Early(chunk) => self.queue_terrain(pos, Some(chunk)),
            Stored::Full => {
                self.finished.insert(pos);
                self.check_finished.extend(around(pos, 2).rev());
                true
            }
            Stored::Partial(chunk, stage) => {
                self.slots.insert(pos, Slot::stored(chunk, stage));
                if stage == Stage::Decorated {
                    self.check_finished.extend(around(pos, 2).rev());
                }
                true
            }
        }
    }
    fn queue_terrain(&mut self, pos: ChunkPos, saved: Option<Box<Chunk>>) -> bool {
        self.queued.insert(pos);
        self.jobs += 1;
        self.pool.submit(
            Job::Terrain(pos, saved),
            priority(&self.views, self.order, pos, 2),
        );
        false
    }
}

#[cfg(test)]
mod tests {
    use crate::world::wait::HANG;
    use std::sync::{Arc, mpsc::channel};

    use super::*;
    use crate::world::{generation::Overworld, io::Request};

    const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };
    const FAR: ChunkPos = ChunkPos { x: 1250, z: 1250 };

    fn stopped_pool() -> Pipeline {
        let (done, _) = channel();
        // Leave every submission in the queue so the cancellation is deterministic.
        Pipeline::new(Pool::start(Arc::new(Overworld::new(42, true)), 0, done))
    }

    #[test]
    fn only_the_benchmark_orders_viewless_jobs_by_row() {
        let view = View {
            center: FAR,
            radius: 12,
        };
        for pos in view.chunks() {
            assert!(
                priority(&[view], Order::Live, ORIGIN, 2) <= priority(&[view], Order::Live, pos, 2)
            );
        }
        assert_eq!(priority(&[], Order::Live, FAR, 2), 0);
        assert_eq!(priority(&[], Order::Ordered, FAR, 2), 0);
        assert!(priority(&[], Order::Rows, ORIGIN, 2) < priority(&[], Order::Rows, FAR, 2));
    }

    #[test]
    fn moving_one_player_drops_only_jobs_outside_the_remaining_demand() {
        let mut pipeline = stopped_pool();
        let east = ChunkPos { x: 2, z: 0 };
        let views = |centre| {
            vec![
                View {
                    center: centre,
                    radius: 2,
                },
                View {
                    center: east,
                    radius: 2,
                },
            ]
        };
        pipeline.set_views(views(ORIGIN), |_| unreachable!());
        let west = ChunkPos { x: -2, z: 0 };
        pipeline.want(west, Stored::Absent);
        pipeline.want(east, Stored::Absent);
        pipeline.pump(&mut |_| Stored::Absent);
        assert!(pipeline.queued.contains(&west));

        let mut cancelled = Vec::new();
        pipeline.set_views(views(FAR), |pos| cancelled.push(pos));
        assert_eq!(cancelled, [west]);
        assert_eq!(pipeline.wanted, HashSet::from([east]));
        assert_eq!(pipeline.queued, around(east, 2).collect());
        assert_eq!(pipeline.jobs, 25);
        pipeline.abandon();
        assert!(!pipeline.is_busy());
        assert!(pipeline.queued.is_empty());
    }

    #[test]
    fn cancelling_queued_decoration_restores_loans_and_saves_existing_writes() {
        let mut pipeline = stopped_pool();
        pipeline.set_views(
            vec![View {
                center: ORIGIN,
                radius: 2,
            }],
            |_| unreachable!(),
        );
        let neighbour = ChunkPos { x: 1, z: 0 };
        for pos in around(ORIGIN, 1) {
            let stage = if pos == ORIGIN {
                Stage::Terrain
            } else {
                Stage::Decorated
            };
            pipeline.slots.insert(
                pos,
                Slot {
                    chunk: Some(Box::new(Chunk::empty())),
                    stage,
                    written: pos == neighbour,
                },
            );
        }
        pipeline.want(ORIGIN, Stored::Absent);
        pipeline.pump(&mut |_| Stored::Full);
        assert_eq!(pipeline.jobs, 1);
        assert!(pipeline.slots.values().all(|slot| slot.chunk.is_none()));

        pipeline.abandon();
        assert!(!pipeline.is_busy());
        assert_eq!(pipeline.slots[&ORIGIN].stage, Stage::Terrain);
        assert!(pipeline.slots.values().all(|slot| slot.chunk.is_some()));
        let saved = pipeline.sweep();
        assert!(matches!(saved.as_slice(), [(pos, _, Stage::Decorated)] if *pos == neighbour));
    }

    #[test]
    fn abandoning_keeps_writes_from_a_claimed_decoration() {
        let (sender, results) = channel();
        let pool = Pool::start(Arc::new(Overworld::new(42, true)), 1, sender);
        let mut pipeline = Pipeline::new(pool);
        for pos in around(ORIGIN, 1) {
            pipeline.slots.insert(
                pos,
                Slot::stored(
                    Box::new(Chunk::empty()),
                    if pos == ORIGIN {
                        Stage::Terrain
                    } else {
                        Stage::Decorated
                    },
                ),
            );
        }
        pipeline.want(ORIGIN, Stored::Absent);
        pipeline.pump(&mut |_| Stored::Full);
        let Request::Generated(done) = results.recv_timeout(HANG).unwrap() else {
            panic!("worker should return its decoration");
        };
        pipeline.abandon();
        assert!(pipeline.is_busy(), "the claimed job still owns its region");
        pipeline.done(done);
        assert!(!pipeline.is_busy());
        assert!(
            pipeline
                .sweep()
                .iter()
                .any(|(pos, _, stage)| *pos == ORIGIN && *stage == Stage::Decorated)
        );
    }

    #[test]
    fn a_neighbour_saved_during_a_wait_does_not_strand_the_chunk_beside_it() {
        let mut pipeline = stopped_pool();
        let at = |x| ChunkPos { x, z: 0 };
        for pos in around(at(2), 2).filter(|&pos| pos != ORIGIN) {
            let slot = Slot::stored(Box::new(Chunk::empty()), Stage::Decorated);
            pipeline.slots.insert(pos, slot);
        }
        // The game has the origin, and a job three chunks from it still
        // holds a chunk that its neighbour needs.
        pipeline.loaded(ORIGIN);
        let lent = pipeline.slots.get_mut(&at(2)).unwrap().chunk.take();
        pipeline.want(at(1), Stored::Absent);
        assert!(pipeline.pump(&mut |_| Stored::Full).is_empty());

        pipeline.released(ORIGIN);
        let mut region: [Option<Box<Chunk>>; 9] = std::array::from_fn(|_| None);
        region[3] = lent;
        pipeline.return_region(at(3), region, None);
        let ready = pipeline.pump(&mut |_| Stored::Full);
        assert_eq!(ready.first().map(|(pos, ..)| *pos), Some(at(1)));
    }

    #[test]
    fn partial_cache_holds_at_most_its_limit_and_releases_chunks_when_the_view_moves() {
        let mut pipeline = stopped_pool();
        for pos in around(ORIGIN, 6) {
            pipeline.slots.insert(
                pos,
                Slot {
                    chunk: Some(Box::new(Chunk::empty())),
                    stage: Stage::Terrain,
                    written: true,
                },
            );
        }
        pipeline.set_views(
            vec![View {
                center: ORIGIN,
                radius: 2,
            }],
            |_| unreachable!(),
        );
        let saved = pipeline.sweep();
        assert_eq!(saved.len() + pipeline.slots.len(), 13 * 13);
        assert_eq!(pipeline.slots.len(), PARTIAL_CACHE);
        assert!(
            pipeline
                .slots
                .keys()
                .all(|&pos| pipeline.views[0].distance(pos, 2).is_some())
        );

        pipeline.set_views(
            vec![View {
                center: FAR,
                radius: 2,
            }],
            |_| unreachable!(),
        );
        assert_eq!(pipeline.sweep().len(), PARTIAL_CACHE);
        assert!(pipeline.slots.is_empty());
    }

    #[test]
    fn decoration_write_clears_cached_prelight_on_affected_neighbour() {
        let mut pipeline = stopped_pool();
        let written_pos = ChunkPos { x: 1, z: 0 };
        let clean_pos = ChunkPos { x: -1, z: 0 };
        let mut relighter = glowberry_light::Relighter::new(glowberry_light::Height::OVERWORLD);
        for pos in around(ORIGIN, 1) {
            let mut chunk = Box::new(Chunk::empty());
            if pos == written_pos || pos == clean_pos {
                relighter.prelight(&mut *chunk);
                assert!(chunk.light.is_prelit());
            }
            pipeline.slots.insert(
                pos,
                Slot {
                    chunk: Some(chunk),
                    stage: Stage::Terrain,
                    written: false,
                },
            );
        }
        let mut region: [Option<Box<Chunk>>; 9] = std::array::from_fn(|_| None);
        for (slot, pos) in region.iter_mut().zip(around(ORIGIN, 1)) {
            *slot = pipeline.slots.get_mut(&pos).unwrap().chunk.take();
        }
        let mut written = [false; 9];
        // Slot 5 is (+1, 0), slot 3 is (-1, 0).
        written[5] = true;
        pipeline.return_region(ORIGIN, region, Some(written));
        assert!(
            !pipeline.slots[&written_pos]
                .chunk
                .as_ref()
                .unwrap()
                .light
                .has_levels(),
            "written neighbour must drop stale cached prelight"
        );
        assert!(
            pipeline.slots[&clean_pos]
                .chunk
                .as_ref()
                .unwrap()
                .light
                .is_prelit(),
            "untouched neighbour keeps cached prelight"
        );
    }

    #[test]
    fn unloaded_wall_still_supports_a_waiting_vein_before_the_first_save() {
        use crate::block_entity::LocalPos;
        use glowberry_data::block;
        use glowberry_protocol::packets::block::BlockPos;

        let mut pipeline = stopped_pool();
        let west = ChunkPos {
            x: FAR.x - 1,
            ..FAR
        };
        let mut wall = Chunk::empty();
        wall.set_block(0, -14, 0, block::DEEPSLATE);
        let vein = block::SCULK_VEIN.with_str("east", "true").unwrap();
        pipeline.want(FAR, Stored::Partial(Box::new(wall), Stage::Decorated));
        let mut ready = pipeline.pump(&mut |pos| {
            let mut chunk = Chunk::empty();
            if pos == west {
                chunk.freeze_worldgen_heightmaps();
                chunk.set_block(15, -14, 0, vein);
                chunk
                    .generation
                    .as_mut()
                    .unwrap()
                    .post_processing
                    .push(LocalPos::from_block(BlockPos::new(15, -14, 0)).unwrap());
            }
            Stored::Partial(Box::new(chunk), Stage::Decorated)
        });
        let (pos, region, _) = ready.pop().unwrap();
        drop(pipeline.return_prelight(pos, *region, None));
        assert!(pipeline.handed_off(FAR));

        pipeline.want(west, Stored::Absent);
        let mut ready =
            pipeline.pump(&mut |_| Stored::Partial(Box::new(Chunk::empty()), Stage::Decorated));
        let (pos, region, _) = ready.pop().unwrap();
        let chunk = pipeline.return_prelight(pos, *region, None);
        super::super::tests::scratch_world("edge-unload", |world| {
            world.chunks.insert(west, chunk);
            world.finish_generated_shapes(west);
            assert_eq!(world.chunks[&west].block(15, -14, 0), vein);
        });
    }

    #[test]
    fn edge_growth_checks_both_walls_at_a_corner() {
        use crate::block_entity::LocalPos;
        use glowberry_data::block;
        use glowberry_protocol::packets::block::BlockPos;
        let mut pipeline = stopped_pool();
        let mut centre = Chunk::empty();
        centre.freeze_worldgen_heightmaps();
        let vein = block::SCULK_VEIN.with_str("north", "true").unwrap();
        let corner = vein.with_str("east", "true").unwrap();
        let wet = block::GLOW_LICHEN
            .with_str("east", "true")
            .unwrap()
            .with_str("waterlogged", "true")
            .unwrap();
        for (y, state) in [(-20, corner), (-19, wet)] {
            centre.set_block(15, y, 0, state);
            centre
                .generation
                .as_mut()
                .unwrap()
                .post_processing
                .push(LocalPos::from_block(BlockPos::new(15, y, 0)).unwrap());
        }
        pipeline.want(FAR, Stored::Partial(Box::new(centre), Stage::Decorated));
        let mut ready = pipeline.pump(&mut |pos| {
            let mut chunk = Chunk::empty();
            if pos.z < FAR.z {
                chunk.set_block(15, -20, 15, block::STONE);
            }
            Stored::Partial(Box::new(chunk), Stage::Decorated)
        });
        let (pos, region, _) = ready.pop().unwrap();
        let chunk = pipeline.return_prelight(pos, *region, None);
        super::super::tests::scratch_world("edge-corner", |world| {
            world.chunks.insert(pos, chunk);
            world.finish_generated_shapes(pos);
            assert_eq!(world.chunks[&pos].block(15, -20, 0), vein);
            assert_eq!(world.chunks[&pos].block(15, -19, 0), block::WATER);
        });
    }

    #[test]
    fn sweep_after_final_prelight_clears_cached_lights_and_borders() {
        let mut pipeline = stopped_pool();
        pipeline.set_views(
            vec![View {
                center: ORIGIN,
                radius: 2,
            }],
            |_| unreachable!(),
        );
        let mut relighter = glowberry_light::Relighter::new(glowberry_light::Height::OVERWORLD);
        for pos in around(ORIGIN, 1) {
            let mut chunk = Box::new(Chunk::empty());
            relighter.prelight(&mut *chunk);
            pipeline.slots.insert(
                pos,
                Slot {
                    chunk: Some(chunk),
                    stage: Stage::Decorated,
                    written: true,
                },
            );
        }
        pipeline.want(ORIGIN, Stored::Absent);
        let ready = pipeline.pump(&mut |_| Stored::Full);
        assert_eq!(ready.len(), 1);
        let (pos, region, _) = ready.into_iter().next().unwrap();
        assert_eq!(pos, ORIGIN);
        // Pipeline remains busy while pre-lighting holds neighbour loans, so a
        // sweep right now must not treat the burst as idle yet.
        assert!(pipeline.is_busy());
        assert!(pipeline.sweep().is_empty());

        let border = Arc::new(BorderFaces::extract(
            region[4].as_deref().unwrap(),
            glowberry_light::Height::OVERWORLD,
        ));
        let _ = pipeline.return_prelight(ORIGIN, *region, Some(border));
        assert!(!pipeline.is_busy());
        let _ = pipeline.sweep();
        assert!(pipeline.borders.is_empty());
        assert!(
            pipeline
                .slots
                .values()
                .all(|slot| slot.chunk.as_ref().is_none_or(|c| !c.light.has_levels())),
            "idle cached partials must drop cached pre-light on sweep"
        );
    }
}
