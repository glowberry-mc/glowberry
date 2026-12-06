//! Generating chunks in stages, on the chunk IO thread.
//!
//! Vanilla 26.3 generates a chunk's terrain (noise, surface and carvers) on
//! its own, but its features write into the eight neighbours, so a chunk can
//! only be decorated once its neighbours have terrain, and is only finished
//! once its neighbours are decorated too: after that nothing writes into it
//! again. `tools/feature-probe pyramid` shows those dependencies.
//!
//! The pipeline works towards the chunks the game asked for, in the order
//! asked. Terrain and decoration run as jobs on the worldgen pool; a
//! decoration job borrows all nine chunks it may touch, so two jobs never
//! share a chunk. A finished chunk goes to the game and leaves the pipeline.
//!
//! Partial chunks are kept only while some wanted chunk still needs them.
//! Then one that nothing has written into since its terrain was made is
//! dropped, since terrain is cheap to make again and comes out the same.
//! The others are saved as vanilla saves them, at status `terrain` or
//! `features`, and read back if they are needed again, so vanilla can also
//! carry on generating them.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

use super::{
    chunk::{Chunk, ChunkPos},
    generation::{Done, Job, Pool},
};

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
    /// Whether decoration advanced its stage or changed its blocks since
    /// it was generated or read from storage.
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

/// How often partial chunks nothing needs any more are let go during a
/// burst. When the burst ends they all go at once.
const SWEEP: Duration = Duration::from_secs(1);

pub struct Pipeline {
    pool: Pool,
    slots: HashMap<ChunkPos, Slot>,
    /// Chunks whose terrain is being generated.
    queued: HashSet<ChunkPos>,
    /// Finished chunks met as neighbours.
    finished: HashSet<ChunkPos>,
    /// Handed to the game, with a full save still to land on disk.
    handed_off: HashSet<ChunkPos>,
    /// What the game asked for and hasn't had yet, oldest first.
    wanted: VecDeque<ChunkPos>,
    /// Decoration centres visited during the current pump.
    checked_centres: HashSet<ChunkPos>,
    jobs: usize,
    last_sweep: Instant,
}

fn around(pos: ChunkPos, radius: i32) -> impl Iterator<Item = ChunkPos> {
    (-radius..=radius).flat_map(move |dz| {
        (-radius..=radius).map(move |dx| ChunkPos {
            x: pos.x + dx,
            z: pos.z + dz,
        })
    })
}

impl Pipeline {
    pub fn new(pool: Pool) -> Self {
        Self {
            pool,
            slots: HashMap::new(),
            queued: HashSet::new(),
            finished: HashSet::new(),
            handed_off: HashSet::new(),
            wanted: VecDeque::new(),
            checked_centres: HashSet::new(),
            jobs: 0,
            last_sweep: Instant::now(),
        }
    }

    /// Forgets what the game asked for, so the pipeline goes idle once the
    /// jobs under way are back.
    pub fn abandon(&mut self) {
        self.wanted.clear();
    }

    /// Whether the pipeline has work under way.
    pub fn is_busy(&self) -> bool {
        !self.wanted.is_empty() || self.jobs > 0
    }

    /// Asks for the finished chunk at `pos`, maybe already partly made.
    pub fn want(&mut self, pos: ChunkPos, stored: Stored) {
        if !self.slots.contains_key(&pos) && !self.queued.contains(&pos) {
            self.accept_stored(pos, stored);
        }
        if !self.wanted.contains(&pos) {
            self.wanted.push_back(pos);
        }
    }

    pub fn handed_off(&self, pos: ChunkPos) -> bool {
        self.handed_off.contains(&pos)
    }

    pub fn full_saved(&mut self, pos: ChunkPos) {
        self.handed_off.remove(&pos);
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
            }
            Done::Decorated {
                centre,
                region,
                written,
            } => {
                for ((pos, chunk), written) in around(centre, 1).zip(*region).zip(written) {
                    let Some(chunk) = chunk else { continue };
                    let slot = self
                        .slots
                        .get_mut(&pos)
                        .expect("a lent chunk keeps its slot");
                    slot.chunk = Some(chunk);
                    slot.written |= written || pos == centre;
                    if pos == centre {
                        slot.stage = Stage::Decorated;
                    }
                }
            }
        }
    }

    /// Starts whatever work the wanted chunks are waiting for, and returns
    /// the ones that are finished. `stored` says what the world holds for
    /// a chunk.
    pub fn pump(
        &mut self,
        stored: &mut impl FnMut(ChunkPos) -> Stored,
    ) -> Vec<(ChunkPos, Box<Chunk>)> {
        let mut finished = Vec::new();
        self.checked_centres.clear();
        let mut index = 0;
        while index < self.wanted.len() {
            let pos = self.wanted[index];
            if let Some(chunk) = self.take_if_finished(pos) {
                self.handed_off.insert(pos);
                finished.push((pos, chunk));
                self.wanted.remove(index);
                continue;
            }
            for neighbour in around(pos, 1) {
                // Adjacent wanted chunks share most of their dependencies.
                // Completions are handled between pumps, so each centre
                // only needs one visit.
                if self.checked_centres.insert(neighbour) {
                    self.try_decorate(neighbour, stored);
                }
            }
            index += 1;
        }
        finished
    }

    /// The partial chunks to let go of, and whether each must be saved.
    /// Frees everything once the pipeline is idle, and otherwise, at most
    /// once a [`SWEEP`], whatever no wanted chunk is near.
    pub fn sweep(&mut self) -> Vec<(ChunkPos, Box<Chunk>, Stage)> {
        let idle = !self.is_busy();
        if !idle && self.last_sweep.elapsed() < SWEEP {
            return Vec::new();
        }
        self.last_sweep = Instant::now();
        let needed: HashSet<ChunkPos> =
            self.wanted.iter().flat_map(|&pos| around(pos, 2)).collect();
        let mut out = Vec::new();
        self.slots.retain(|pos, slot| {
            if slot.chunk.is_none() || needed.contains(pos) {
                return true;
            }
            if slot.written {
                out.push((*pos, slot.chunk.take().expect("checked above"), slot.stage));
            }
            false
        });
        if idle {
            self.finished.clear();
            self.checked_centres = HashSet::new();
        }
        out
    }

    /// The chunk at `pos`, if it and its neighbours are decorated.
    fn take_if_finished(&mut self, pos: ChunkPos) -> Option<Box<Chunk>> {
        let ready = around(pos, 1).all(|n| {
            self.is_finished(n)
                || self
                    .slots
                    .get(&n)
                    .is_some_and(|slot| slot.stage == Stage::Decorated)
        });
        if !ready || self.slots.get(&pos)?.chunk.is_none() {
            return None;
        }
        self.slots.remove(&pos)?.chunk
    }

    /// Decorates `pos` if it needs it and its neighbours are ready, asking
    /// for their terrain if they aren't.
    fn try_decorate(&mut self, pos: ChunkPos, stored: &mut impl FnMut(ChunkPos) -> Stored) {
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
        let mut region: Box<[Option<Box<Chunk>>; 9]> = Box::default();
        for (slot, neighbour) in region.iter_mut().zip(around(pos, 1)) {
            *slot = self
                .slots
                .get_mut(&neighbour)
                .and_then(|slot| slot.chunk.take());
        }
        self.jobs += 1;
        self.pool.submit(Job::Decorate(pos, region));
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
        match stored {
            Stored::Absent => self.queue_terrain(pos, None),
            Stored::Early(chunk) => self.queue_terrain(pos, Some(chunk)),
            Stored::Full => {
                self.finished.insert(pos);
                true
            }
            Stored::Partial(chunk, stage) => {
                self.slots.insert(pos, Slot::stored(chunk, stage));
                true
            }
        }
    }
    fn queue_terrain(&mut self, pos: ChunkPos, saved: Option<Box<Chunk>>) -> bool {
        self.queued.insert(pos);
        self.jobs += 1;
        self.pool.submit(Job::Terrain(pos, saved));
        false
    }
}
