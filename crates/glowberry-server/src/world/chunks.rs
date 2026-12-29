//! The loaded chunks of a dimension, and their way to the IO thread.
//!
//! A save shows the world as one tick left it. [`Chunks::begin_save`] marks
//! every changed chunk at the end of a tick and copies nothing. Each tick
//! after that, [`Chunks::continue_save`] copies a few marked chunks for the
//! IO thread, and [`Chunks::get_mut`], the only way to change a loaded
//! chunk, copies a marked chunk before it hands it out. Every copy is
//! therefore its chunk as it stood when the save began, so a block that
//! moves between two chunks during the save is in exactly one of them on
//! disk. The game never holds a second copy of the world to get there.
//!
//! A copy made before its turn is an early copy. Early copies come on top
//! of the save's pace, so code that only looks at a chunk takes it with
//! [`Chunks::get`], and the light engine's bookkeeping, which is never
//! saved, goes through [`Chunks::light_scratch`].
//!
//! The map is private to this module so that nothing can reach a chunk to
//! change it, or hand one to the IO thread, any other way.

use std::{
    collections::{HashMap, HashSet},
    hash::BuildHasherDefault,
    ops::Index,
};

use glowberry_light::ChunkLight;

use super::{
    ChunkHasher,
    chunk::{Chunk, ChunkPos, SaveState},
    io::Saves,
};

/// Chunks are boxed: a chunk is 1,680 B inline, and a hash table keeps up
/// to half its slots empty and holds two tables while it grows.
type LoadedChunkTable = HashMap<ChunkPos, Box<Chunk>, BuildHasherDefault<ChunkHasher>>;

/// How many chunk copies a save leaves waiting for the IO thread at its own
/// pace, about 350 KB. Each tick tops them up to this, so it also caps what
/// a tick spends copying. Chunks the game changes before their turn are
/// copied on top of it, as many as change.
pub(super) const SAVE_BACKLOG: usize = 8;

pub(super) struct Chunks {
    map: LoadedChunkTable,
    /// On disk but unreadable. Shown as empty and never saved, so the stored
    /// copy survives for repair.
    failed: HashSet<ChunkPos>,
    saves: Saves,
    /// Where the save under way marked chunks it has yet to copy, 8 B each.
    /// A chunk that was copied early, or left the world, has lost its mark
    /// and is skipped when its position comes up.
    waiting: Vec<ChunkPos>,
    /// The game time the save under way began at. Its copies are saved as of
    /// then, whenever they are made: pending ticks are stored as delays.
    save_time: i64,
    /// The chunks the save under way has copied so far, and how many of
    /// those copies were made early, for a chunk about to change.
    progress: Progress,
}

/// How a save's copying went, for the log.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Progress {
    pub copied: usize,
    pub early: usize,
    /// The most heap its copies held at once while they waited to be
    /// written, in bytes.
    pub most_waiting: usize,
}

impl Progress {
    /// Counts a copy that has just been handed to the IO thread.
    fn count(&mut self, saves: &Saves) {
        self.copied += 1;
        self.most_waiting = self.most_waiting.max(saves.copy_bytes());
    }
}

impl super::World {
    /// A visit alone never dirties the chunk. A pending save already
    /// holds the counter it must write, so no early copy is needed.
    pub(crate) fn inhabit(&mut self, pos: ChunkPos) -> bool {
        let Some(chunk) = self.chunks.map.get_mut(&pos) else {
            return false;
        };
        if self.chunks.failed.contains(&pos) {
            return false;
        }
        chunk.inhabited_time = chunk.inhabited_time.wrapping_add(1);
        true
    }
}

impl Chunks {
    pub fn new(saves: Saves) -> Self {
        Self {
            map: LoadedChunkTable::default(),
            failed: HashSet::new(),
            saves,
            waiting: Vec::new(),
            save_time: 0,
            progress: Progress::default(),
        }
    }

    pub fn get(&self, pos: &ChunkPos) -> Option<&Chunk> {
        self.map.get(pos).map(Box::as_ref)
    }

    /// A chunk to change. If the save under way hasn't copied it yet, it is
    /// copied first.
    pub fn get_mut(&mut self, pos: &ChunkPos) -> Option<&mut Chunk> {
        let chunk = self.map.get_mut(pos)?;
        if chunk.awaits_save() {
            copy(&self.saves, &self.failed, self.save_time, *pos, chunk);
            self.progress.count(&self.saves);
            self.progress.early += 1;
        }
        Some(chunk)
    }

    /// A chunk to change, unless the save under way has yet to copy it.
    /// The light engine asks this way first: a chunk it gets `None` for it
    /// reads, and takes with [`Self::get_mut`] only if a level changes.
    pub fn get_mut_ready(&mut self, pos: &ChunkPos) -> Option<&mut Chunk> {
        self.map
            .get_mut(pos)
            .map(Box::as_mut)
            .filter(|chunk| !chunk.awaits_save())
    }

    /// A chunk's light, for what the light engine keeps beside the levels
    /// and never saves: its work area, which layers are stored or concrete
    /// and the sections to send. The levels can't be changed through this,
    /// so a marked chunk isn't copied for it.
    pub fn light_scratch(&mut self, pos: &ChunkPos) -> Option<&mut ChunkLight> {
        self.map.get_mut(pos).map(|chunk| &mut chunk.light)
    }

    /// Has every furnace look its recipe up again after a reload. A copy for
    /// a save holds no recipes, so a marked chunk isn't copied for this.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn refresh_recipes(&mut self) {
        for chunk in self.map.values_mut() {
            chunk.refresh_recipes();
        }
    }

    pub fn contains_key(&self, pos: &ChunkPos) -> bool {
        self.map.contains_key(pos)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        self.map.keys().copied()
    }

    /// Adds a chunk that has arrived from the IO thread.
    pub fn insert(&mut self, pos: ChunkPos, chunk: Box<Chunk>) {
        self.map.insert(pos, chunk);
    }

    /// The chunk at `pos`, which starts out empty if it isn't loaded.
    #[cfg(test)]
    pub fn or_empty(&mut self, pos: ChunkPos) -> &mut Chunk {
        self.map
            .entry(pos)
            .or_insert_with(|| Box::new(Chunk::empty()))
    }

    /// Shows `empty` where the stored chunk can't be read. Nothing saves it,
    /// whatever happens to it while it is loaded.
    pub fn insert_failed(&mut self, pos: ChunkPos, empty: Box<Chunk>) {
        self.failed.insert(pos);
        self.map.insert(pos, empty);
    }

    pub fn is_failed(&self, pos: &ChunkPos) -> bool {
        self.failed.contains(pos)
    }

    /// How many loaded chunks failed to load.
    pub fn failed(&self) -> usize {
        self.failed.len()
    }

    /// Applies the save byte budget to unloads in an offline benchmark.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn limit_unloads(&mut self, enabled: bool) {
        self.saves.limit_unloads = enabled;
    }

    /// Takes a chunk out of the world, saving it as it is now if it changed.
    pub fn unload(&mut self, pos: ChunkPos, time: i64) {
        if let Some(mut chunk) = self.map.remove(&pos) {
            // A chunk the save has yet to copy is still as the save's tick
            // left it, and leaves as the copy the save would have made: on
            // the save's clock, the one the level's files hold. Counted
            // from now, its pending ticks would come due that much too
            // early in a world reopened after a crash. Vanilla has copied
            // the chunk by now and writes nothing when an unchanged chunk
            // unloads, which leaves the same file.
            let time = if let SaveState::Pending { inhabited } = chunk.save_state {
                chunk.inhabited_time = inhabited;
                self.save_time
            } else {
                time
            };
            leave(&self.saves, self.failed.remove(&pos), pos, chunk, time);
        }
    }

    /// Empties the world for a shutdown. Returns how many chunks it saved.
    /// The shutdown saves the level's files as they stand now, so a chunk
    /// an earlier save has yet to copy is saved on the current clock too.
    pub fn unload_all(&mut self, time: i64) -> usize {
        self.waiting = Vec::new();
        let mut saved = 0;
        for (pos, chunk) in self.map.drain() {
            saved += usize::from(leave(
                &self.saves,
                self.failed.contains(&pos),
                pos,
                chunk,
                time,
            ));
        }
        saved
    }

    /// Begins a save of the world as it stands at `time`, and returns how
    /// many chunks it will write. Chunks an earlier save has yet to copy
    /// haven't changed since, so they are part of this one as they are.
    pub fn begin_save(&mut self, time: i64) -> usize {
        self.save_time = time;
        self.progress = Progress::default();
        let mut marked = 0;
        for (&pos, chunk) in &mut self.map {
            if chunk.is_unsaved(time) && !self.failed.contains(&pos) {
                if !chunk.awaits_save() {
                    self.waiting.push(pos);
                }
                chunk.save_state = SaveState::Pending {
                    inhabited: chunk.inhabited_time,
                };
                marked += 1;
            }
        }
        marked
    }

    /// Hands the IO thread the next chunks of the save under way, leaving it
    /// no more than [`SAVE_BACKLOG`] copies to write. Returns how the
    /// copying went once the last chunk has been handed over.
    pub fn continue_save(&mut self) -> Option<Progress> {
        self.copy_waiting(|saves| saves.copies() < SAVE_BACKLOG)
    }

    /// Hands the IO thread every chunk the save under way has yet to copy,
    /// for a save that has to be on disk before the game goes on. The game
    /// thread waits for the IO thread whenever the copies pass
    /// `io::COPY_BYTES`, so this takes as long as the writes do.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn finish_save(&mut self) -> Option<Progress> {
        self.copy_waiting(|saves| {
            saves.wait_for_room();
            true
        })
    }

    /// Copies marked chunks for as long as there is `room` for another.
    fn copy_waiting(&mut self, mut room: impl FnMut(&Saves) -> bool) -> Option<Progress> {
        if self.waiting.is_empty() {
            return None;
        }
        while room(&self.saves)
            && let Some(pos) = self.waiting.pop()
        {
            if let Some(chunk) = self.map.get_mut(&pos)
                && chunk.awaits_save()
            {
                copy(&self.saves, &self.failed, self.save_time, pos, chunk);
                self.progress.count(&self.saves);
            }
        }
        if !self.waiting.is_empty() {
            return None;
        }
        // Let go of the list's memory too.
        self.waiting = Vec::new();
        Some(self.progress)
    }

    /// Whether the save under way still has chunks to copy.
    pub fn is_saving(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// How many chunks the save under way has copied before their turn.
    #[cfg(test)]
    pub fn early_copies(&self) -> usize {
        self.progress.early
    }
}

impl Index<&ChunkPos> for Chunks {
    type Output = Chunk;

    fn index(&self, pos: &ChunkPos) -> &Chunk {
        &self.map[pos]
    }
}

/// Hands the IO thread a copy of a marked chunk, which is still as the
/// save's tick left it. A chunk that failed to load is checked for again
/// here: its stored copy must never be written over.
fn copy(saves: &Saves, failed: &HashSet<ChunkPos>, time: i64, pos: ChunkPos, chunk: &mut Chunk) {
    let SaveState::Pending { inhabited } = chunk.save_state else {
        return;
    };
    if failed.contains(&pos) {
        chunk.save_state = SaveState::Clean;
    } else if chunk.needs_saving(time) {
        saves.send_copy(pos, chunk, time, inhabited);
    }
}

/// Hands the IO thread a chunk that has left the world, if it has changes
/// and didn't fail to load. Returns whether it did.
fn leave(saves: &Saves, failed: bool, pos: ChunkPos, mut chunk: Box<Chunk>, time: i64) -> bool {
    let save = !failed && chunk.needs_saving(time);
    if save {
        // The IO thread serves a read from its write queue by copying this.
        saves.send(pos, chunk, time);
    }
    save
}
