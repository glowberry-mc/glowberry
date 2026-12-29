//! The chunk IO thread's access to its dimension's separate entity regions.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[cfg(target_arch = "wasm32")]
use super::io::write_region;
use super::{entity_homes::Homes, io::RegionStorage, timing};
#[cfg(not(target_arch = "wasm32"))]
use glowberry_anvil::Compressor;
use glowberry_anvil::{EntityChunk, PlayerData};
use glowberry_data::{VERSION_NAME, WORLD_VERSION, spawns::Counts};
use glowberry_nbt::{Compound, Tag};
use tracing::error;

use super::chunk::ChunkPos;
use crate::entity::{
    mob::MobRegistry,
    saved::{StoredEntity, read_uuid},
};

pub struct EntityRead {
    pub entries: Vec<StoredEntity>,
    pub extra: Option<Arc<Compound>>,
    pub raw_counts: Option<Box<Counts>>,
}

pub struct EntityWrite {
    /// Network ids give the insertion order across the separate pools.
    pub entries: Vec<(i32, StoredEntity)>,
    pub extra: Option<Arc<Compound>>,
    pub mode: WriteMode,
}

/// An entity can be in a chunk the game hasn't loaded, or hasn't read yet.
/// Whatever that chunk already stores stays, bar older copies of the same
/// entities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// The game has the whole chunk, so this is all of it.
    Whole,
    /// Adds copies of entities the game keeps, in case it is killed.
    Spare,
    /// A single player's trees, leaving other spare copies alone.
    Mounts,
    /// Adds entities the game is letting go of.
    HandOver,
}

/// Adds the UUIDs in a stored chunk, riders included.
fn uuids_in(entities: &[Compound], into: &mut Vec<u128>) {
    fn walk(entity: &Compound, into: &mut Vec<u128>) {
        into.extend(read_uuid(entity, "UUID"));
        riders(entity).for_each(|rider| walk(rider, into));
    }
    entities.iter().for_each(|entity| walk(entity, into));
}

fn riders(entity: &Compound) -> impl Iterator<Item = &Compound> {
    let riders = entity.list("Passengers").into_iter().flatten();
    riders.filter_map(Tag::as_compound)
}

/// Mounts and passengers, including riders of player pearls. The pearl
/// itself can disappear on landing without needing a new home.
pub(crate) fn player_entities(player: &PlayerData) -> Vec<u128> {
    let mut ids = Vec::new();
    if let Some(root) = player
        .data
        .compound("RootVehicle")
        .and_then(|tree| tree.compound("Entity"))
    {
        uuids_in(std::slice::from_ref(root), &mut ids);
    }
    for pearl in player
        .data
        .list("ender_pearls")
        .into_iter()
        .flatten()
        .filter_map(Tag::as_compound)
    {
        for rider in riders(pearl) {
            uuids_in(std::slice::from_ref(rider), &mut ids);
        }
    }
    ids
}

pub(crate) struct PlayerWrite {
    pub data: PlayerData,
    pub ids: Vec<u128>,
    pub pass: u64,
    pub leaving: bool,
    /// Other dimensions must attempt these passes before this file replaces its predecessor.
    #[cfg(not(target_arch = "wasm32"))]
    pub waits: smallvec::SmallVec<[u64; 3]>,
    #[cfg(not(target_arch = "wasm32"))]
    pub pending: Option<super::entity_homes::PendingPlayer>,
}

/// Takes the entities whose UUID is `gone` out of a stored chunk. Riders
/// that aren't among them stay, without the vehicle they had. Nothing is
/// rebuilt if there is nothing to take.
fn take_out(entities: &mut Vec<Compound>, gone: &dyn Fn(Option<u128>) -> bool) {
    fn affected(entity: &Compound, gone: &dyn Fn(Option<u128>) -> bool) -> bool {
        gone(read_uuid(entity, "UUID")) || riders(entity).any(|rider| affected(rider, gone))
    }
    /// Returns the entity if it stays. Riders left behind go in `kept`.
    fn part(
        mut entity: Compound,
        gone: &dyn Fn(Option<u128>) -> bool,
        kept: &mut Vec<Compound>,
    ) -> Option<Compound> {
        if !affected(&entity, gone) {
            return Some(entity);
        }
        let stays = !gone(read_uuid(&entity, "UUID"));
        let mut seated = Vec::new();
        for rider in entity
            .remove("Passengers")
            .and_then(Tag::into_list)
            .into_iter()
            .flatten()
        {
            let rider = rider.into_compound().and_then(|r| part(r, gone, kept));
            if stays {
                seated.extend(rider.map(Tag::compound));
            } else {
                kept.extend(rider);
            }
        }
        if !seated.is_empty() {
            entity.insert("Passengers", seated);
        }
        stays.then_some(entity)
    }
    if !entities.iter().any(|entity| affected(entity, gone)) {
        return;
    }
    let mut kept = Vec::with_capacity(entities.len());
    for entity in std::mem::take(entities) {
        let entity = part(entity, gone, &mut kept);
        kept.extend(entity);
    }
    *entities = kept;
}

/// Stored copies that a load leaves out, because the game has or had newer
/// ones. Both lists are sorted by UUID.
#[derive(Default)]
struct Hidden {
    /// [`WriteMode::Spare`] copies of entities last seen in this chunk.
    spares: Box<[u128]>,
    /// Copies of entities that are somewhere else now, each with the pass
    /// that left it. The next full save stores it there at the latest.
    left: Vec<(u128, u64)>,
}

impl Hidden {
    fn left(&self, uuid: u128) -> Option<u64> {
        let at = self.left.binary_search_by_key(&uuid, |&(uuid, _)| uuid);
        at.ok().map(|at| self.left[at].1)
    }

    fn contains(&self, uuid: u128) -> bool {
        self.spares.binary_search(&uuid).is_ok() || self.left(uuid).is_some()
    }
}

/// The writes of one save or unload.
struct Pass {
    /// Sorted UUIDs of everything that is still about, in any dimension.
    live: Vec<u128>,
    written: HashSet<u128>,
    /// Chunks an entity has left. Its new home may be later in this pass.
    waiting: Vec<(ChunkPos, EntityWrite)>,
}

/// What a chunk has yet to store. However it failed, what it was given stays
/// here until its bytes are on disk.
enum Unwritten {
    /// The disk didn't take this. Loads read it instead.
    Chunk(Tag, HashMap<u128, u64>),
    /// The stored chunk can't be read, so it is left alone and these wait to
    /// be merged into it, in order.
    Writes(Vec<(u64, EntityWrite)>),
}

impl Unwritten {
    /// Adds a write to those that wait. The game's own list of what a chunk
    /// holds replaces the one before it.
    fn wait(writes: &mut Vec<(u64, EntityWrite)>, number: u64, write: EntityWrite) {
        match write.mode {
            WriteMode::Whole => writes.clear(),
            WriteMode::Spare => {
                writes.retain(|(_, w)| !matches!(w.mode, WriteMode::Spare | WriteMode::Mounts))
            }
            WriteMode::Mounts => {
                // Several players can leave while the chunk is unreadable.
                // Replace only the UUIDs supplied, including individual riders.
                let mut ids = Vec::new();
                for (_, entry) in &write.entries {
                    entry.uuids(&mut ids);
                }
                ids.sort_unstable();
                writes.retain_mut(|(_, older)| {
                    if !matches!(older.mode, WriteMode::Spare | WriteMode::Mounts) {
                        return true;
                    }
                    let mut kept = Vec::new();
                    for (order, entry) in std::mem::take(&mut older.entries) {
                        entry.keep(&mut |id| ids.binary_search(&id).is_err(), &mut kept);
                        older.entries.extend(kept.drain(..).map(|e| (order, e)));
                    }
                    older.mode == WriteMode::Spare || !older.entries.is_empty()
                });
            }
            WriteMode::HandOver => {}
        }
        writes.push((number, write));
    }
}

/// Stores a dimension's entities and never drops the last copy of one that
/// is still about. A write that leaves an entity out keeps the stored copy,
/// hidden from loads, until a write that has the entity succeeds or the
/// game no longer knows it.
pub struct EntityStorage {
    regions: RegionStorage,
    #[cfg(not(target_arch = "wasm32"))]
    compressor: Compressor,
    mobs: Arc<MobRegistry>,
    homes: Homes,
    hidden: HashMap<ChunkPos, Hidden>,
    /// Grows by each chunk that fails for as long as the disk is broken.
    /// Nothing holds the game back meanwhile.
    unwritten: HashMap<ChunkPos, Unwritten>,
    /// Chunks whose failure is logged. Trying them again says nothing.
    failing: HashSet<ChunkPos>,
    pass: Option<Pass>,
    /// The last pass begun here.
    seen: u64,
    /// The last full save whose writes have all been handled here.
    handled: u64,
}

impl EntityStorage {
    /// Entity regions under a dimension's folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(dimension: &Path, mobs: Arc<MobRegistry>, homes: Homes) -> Self {
        let regions = RegionStorage::new(dimension.join("entities"), homes.regions, 4);
        Self::with_regions(regions, mobs, homes)
    }

    pub(super) fn with_regions(
        regions: RegionStorage,
        mobs: Arc<MobRegistry>,
        homes: Homes,
    ) -> Self {
        Self {
            regions,
            #[cfg(not(target_arch = "wasm32"))]
            compressor: Compressor::new(homes.regions.compression),
            mobs,
            homes,
            hidden: HashMap::new(),
            unwritten: HashMap::new(),
            failing: HashSet::new(),
            pass: None,
            seen: 0,
            handled: 0,
        }
    }

    /// The chunk and the bytes on disk it came from.
    fn read_chunk(&mut self, pos: ChunkPos) -> Result<Option<(EntityChunk, Vec<u8>)>, String> {
        let (chunk, bytes) = match self.unwritten.get(&pos) {
            Some(Unwritten::Chunk(nbt, _)) => {
                let nbt = nbt.as_compound().cloned().unwrap_or_default();
                (EntityChunk::from_nbt(nbt), Vec::new())
            }
            Some(Unwritten::Writes(_)) => return Err("it still can't be read".into()),
            None => match self.read_bytes(pos)? {
                Some(bytes) => (EntityChunk::from_bytes(&bytes), bytes),
                None => return Ok(None),
            },
        };
        let chunk = chunk.map_err(|e| e.to_string())?;
        if chunk.position != [pos.x, pos.z] {
            return Err(format!(
                "entity chunk is misplaced, with Position {:?}",
                chunk.position
            ));
        }
        if chunk.data_version != WORLD_VERSION {
            return Err(format!(
                "entity chunk has data version {}, expected {WORLD_VERSION}. \
                 Open the world in vanilla {VERSION_NAME} once to upgrade it",
                chunk.data_version
            ));
        }
        Ok(Some((chunk, bytes)))
    }

    pub fn readable(&mut self, pos: ChunkPos) -> bool {
        if self.unwritten.contains_key(&pos) && !self.retry_for_read(pos) {
            return false;
        }
        self.read_chunk(pos).is_ok()
    }

    pub fn load(
        &mut self,
        pos: ChunkPos,
        saved_ids: Option<&mut Vec<u128>>,
    ) -> Result<Option<Box<EntityRead>>, ()> {
        // A finished chunk can come back between a pass's writes.
        if let Some(pass) = &mut self.pass
            && let Some(at) = pass.waiting.iter().position(|&(p, _)| p == pos)
        {
            let (_, write) = pass.waiting.swap_remove(at);
            let result = self.write(pos, write, true, self.seen);
            self.check(pos, result.map(drop));
        }
        if let Some(Unwritten::Writes(_)) = self.unwritten.get(&pos) {
            self.retry_for_read(pos);
        }
        let result = self.read_chunk(pos).and_then(|chunk| {
            let Some((mut chunk, _)) = chunk else {
                return Ok(None);
            };
            if let Some(hidden) = self.hidden.get(&pos) {
                take_out(&mut chunk.entities, &|uuid| {
                    uuid.is_some_and(|uuid| hidden.contains(uuid))
                });
            }
            if chunk.entities.is_empty() && chunk.extra.is_empty() {
                return Ok(None);
            }
            // Dormant entities no longer expose their UUID after decoding.
            if let Some(ids) = saved_ids {
                uuids_in(&chunk.entities, ids);
            }
            let mut raw_counts = Counts::default();
            let entries = chunk
                .entities
                .into_iter()
                .map(|nbt| StoredEntity::read_counting(nbt, &self.mobs, &mut raw_counts))
                .collect::<glowberry_anvil::Result<_>>()
                .map_err(|e| e.to_string())?;
            Ok(Some(Box::new(EntityRead {
                entries,
                raw_counts: (raw_counts != Counts::default()).then(|| Box::new(raw_counts)),
                extra: (!chunk.extra.is_empty()).then(|| Arc::new(chunk.extra)),
            })))
        });
        result.map_err(|e| {
            error!(
                x = pos.x,
                z = pos.z,
                "ENTITY CHUNK FAILED TO LOAD: {e}. Its data is left on disk"
            );
        })
    }

    /// Starts pass `number`. `live` has every UUID the game still has or has
    /// let go of without it being on disk yet, in any dimension.
    pub fn begin(&mut self, mut live: Vec<u128>, number: u64) {
        live.sort_unstable();
        self.seen = number;
        self.pass = Some(Pass {
            live,
            written: HashSet::new(),
            waiting: Vec::new(),
        });
    }

    pub fn save(&mut self, pos: ChunkPos, write: EntityWrite) -> bool {
        let result = self.write(pos, write, false, self.seen).map(|waits| {
            if let (Some(write), Some(pass)) = (waits, &mut self.pass) {
                pass.waiting.push((pos, write));
            }
        });
        self.check(pos, result)
    }

    /// Ends the pass. Everything that arrived somewhere is stored by now, so
    /// what is still left behind is for another thread or a later save.
    pub fn end(&mut self) -> bool {
        let waiting = self
            .pass
            .as_mut()
            .map(|pass| std::mem::take(&mut pass.waiting));
        let mut ok = true;
        for (pos, write) in waiting.into_iter().flatten() {
            let result = self.write(pos, write, true, self.seen);
            ok &= self.check(pos, result.map(drop));
        }
        ok &= self.drop_left_copies();
        self.pass = None;
        self.report(true);
        ok
    }

    /// Every write of full save `save` has been handled here. The save counts
    /// as stored once nothing here is unwritten.
    pub fn reached(&mut self, save: u64) {
        self.handled = save;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn sync(&mut self) -> glowberry_anvil::Result<()> {
        self.regions.sync()
    }

    /// Tries what failed again.
    pub fn retry(&mut self) -> bool {
        let mut ok = true;
        for pos in self.unwritten.keys().copied().collect::<Vec<_>>() {
            ok &= self.retry_chunk(pos);
        }
        self.finish_if_stored();
        ok &= self.drop_left_copies();
        self.report(false);
        ok
    }

    /// A load or probe can settle the last handover without another pass
    /// or flush to tell the game the dimension can close.
    fn retry_for_read(&mut self, pos: ChunkPos) -> bool {
        let ok = self.retry_chunk(pos);
        self.finish_if_stored();
        self.report(false);
        ok
    }

    fn finish_if_stored(&self) {
        if self.unwritten.is_empty() {
            self.homes.finished(self.handled);
        }
    }

    fn retry_chunk(&mut self, pos: ChunkPos) -> bool {
        let result = if let Some(Unwritten::Writes(writes)) = self.unwritten.get_mut(&pos) {
            let writes = std::mem::take(writes);
            self.unwritten.remove(&pos);
            // If the first can't be merged yet, the rest go back behind it.
            let mut result = Ok(());
            for (number, write) in writes {
                result = self.write(pos, write, true, number).map(drop);
            }
            result
        } else {
            self.read_chunk(pos).and_then(|chunk| match chunk {
                Some((chunk, _)) => self.store(pos, chunk, &[], Vec::new(), self.seen),
                None => Ok(()),
            })
        };
        self.check(pos, result)
    }

    /// Says whether a chunk is stored as it should be. A failure is logged
    /// once until it is.
    fn check(&mut self, pos: ChunkPos, result: Result<(), String>) -> bool {
        match result {
            Ok(()) => {
                // A write that waits for the end of its pass proves nothing.
                if !self.unwritten.contains_key(&pos) {
                    self.failing.remove(&pos);
                }
                true
            }
            Err(error) => {
                if self.failing.insert(pos) {
                    error!(
                        x = pos.x,
                        z = pos.z,
                        "saving entity chunk: {error}. Every save tries it again"
                    );
                }
                false
            }
        }
    }

    fn report(&mut self, ended_pass: bool) {
        if self.hidden.is_empty() {
            self.hidden.shrink_to_fit();
        }
        if self.unwritten.is_empty() {
            self.unwritten.shrink_to_fit();
        }
        if self.failing.is_empty() {
            self.failing.shrink_to_fit();
        }
        let left = self.hidden.values().map(|hidden| hidden.left.len()).sum();
        self.homes
            .report(left, self.unwritten.len(), ended_pass.then_some(self.seen));
    }

    /// Whether the copy that pass `left` left behind is all there may be on
    /// disk of an entity. `stored` is the last full save that is stored.
    fn is_needed(&self, uuid: u128, left: u64, stored: u64) -> bool {
        left > stored
            && self.pass.as_ref().is_none_or(|pass| {
                pass.live.binary_search(&uuid).is_ok() && !pass.written.contains(&uuid)
            })
    }

    /// Drops the copies left behind that nothing needs any more.
    fn drop_left_copies(&mut self) -> bool {
        let stored = self.homes.stored();
        let mut done = Vec::new();
        for (&pos, hidden) in &self.hidden {
            let gone = hidden.left.iter().copied();
            let gone = gone.filter(|&(uuid, left)| !self.is_needed(uuid, left, stored));
            let gone: Vec<_> = gone.map(|(uuid, _)| uuid).collect();
            if !gone.is_empty() {
                done.push((pos, gone));
            }
        }
        let mut ok = true;
        for (pos, gone) in done {
            let gone = |uuid: u128| gone.binary_search(&uuid).is_ok();
            let result = self.read_chunk(pos).and_then(|chunk| {
                let hidden = self.hidden.get_mut(&pos).expect("a listed chunk");
                hidden.left.retain(|&(uuid, _)| !gone(uuid));
                if hidden.left.is_empty() && hidden.spares.is_empty() {
                    self.hidden.remove(&pos);
                }
                let Some((mut chunk, before)) = chunk else {
                    return Ok(());
                };
                take_out(&mut chunk.entities, &|uuid| uuid.is_some_and(gone));
                self.store(pos, chunk, &before, Vec::new(), self.seen)
            });
            ok &= self.check(pos, result);
        }
        ok
    }

    /// Merges `write` into the stored chunk. Unless this is its `last` turn,
    /// it is handed back if it would leave a copy behind. After an error it
    /// is in [`Self::unwritten`], and the stored chunk is as it was.
    fn write(
        &mut self,
        pos: ChunkPos,
        mut write: EntityWrite,
        last: bool,
        number: u64,
    ) -> Result<Option<EntityWrite>, String> {
        if let Some(Unwritten::Writes(writes)) = self.unwritten.get_mut(&pos) {
            Unwritten::wait(writes, number, write);
            return Err("it still can't be read".into());
        }
        let whole = write.mode == WriteMode::Whole;
        let mut here = Vec::new();
        write.entries.iter().for_each(|(_, e)| e.uuids(&mut here));
        here.sort_unstable();
        let is_here = |uuid: u128| here.binary_search(&uuid).is_ok();

        // Nothing the chunk stores can be the last copy of anything then.
        let nothing_elsewhere = self.pass.as_ref().is_some_and(|p| p.live.is_empty());
        let stored = if whole && nothing_elsewhere {
            None
        } else {
            match self.read_chunk(pos) {
                Ok(stored) => stored,
                Err(error) => {
                    let writes = Unwritten::Writes(vec![(number, write)]);
                    self.unwritten.insert(pos, writes);
                    return Err(error);
                }
            }
        };
        let (mut chunk, before) = stored.unzip();
        let mut left = Vec::new();
        if let Some(chunk) = &mut chunk {
            let hidden = self.hidden.get(&pos);
            // The game never read anything else a chunk stores.
            let has_left = |uuid| {
                whole
                    || hidden.is_some_and(|hidden| {
                        if write.mode == WriteMode::Mounts {
                            hidden.left(uuid).is_some()
                        } else {
                            hidden.contains(uuid)
                        }
                    })
            };
            let mut stored = Vec::new();
            uuids_in(&chunk.entities, &mut stored);
            stored.sort_unstable();
            stored.dedup();
            let last_stored = self.homes.stored();
            for uuid in stored {
                if !is_here(uuid) && has_left(uuid) {
                    let pass = hidden.and_then(|h| h.left(uuid)).unwrap_or(self.seen);
                    if self.is_needed(uuid, pass, last_stored) {
                        left.push((uuid, pass));
                    }
                }
            }
            if !last && !left.is_empty() {
                return Ok(Some(write));
            }
            let stays = |uuid| left.binary_search_by_key(&uuid, |&(uuid, _)| uuid).is_ok();
            take_out(&mut chunk.entities, &|uuid| {
                uuid.map_or(whole, |uuid| {
                    is_here(uuid) || (has_left(uuid) && !stays(uuid))
                })
            });
        }
        // Otherwise what is stored may have more than the game knows.
        let replace_extra = whole || chunk.is_none();
        let mut chunk = chunk.unwrap_or_else(|| EntityChunk {
            data_version: WORLD_VERSION,
            position: [pos.x, pos.z],
            entities: Vec::new(),
            extra: Compound::new(),
        });
        if replace_extra {
            chunk.extra = write.extra.map(Arc::unwrap_or_clone).unwrap_or_default();
        }
        write.entries.sort_unstable_by_key(|&(order, _)| order);
        for (_, entry) in write.entries {
            // Only a dormant entity's bytes need decoding, and those were
            // encoded here.
            chunk
                .entities
                .push(entry.into_disk_nbt().expect("our own NBT"));
        }
        let spares = if matches!(write.mode, WriteMode::Spare | WriteMode::Mounts) {
            if write.mode == WriteMode::Mounts
                && let Some(old) = self.hidden.get(&pos)
            {
                here.extend_from_slice(&old.spares);
                here.sort_unstable();
                here.dedup();
            }
            std::mem::take(&mut here).into_boxed_slice()
        } else {
            Box::default()
        };
        if left.is_empty() && spares.is_empty() {
            self.hidden.remove(&pos);
        } else {
            self.hidden.insert(pos, Hidden { spares, left });
        }
        self.store(pos, chunk, &before.unwrap_or_default(), here, number)
            .map(|()| None)
    }

    /// Only explicit arrivals settle a release. A carried copy or a spare
    /// may still be waiting for its real home on a different IO thread.
    fn store(
        &mut self,
        pos: ChunkPos,
        chunk: EntityChunk,
        before: &[u8],
        here: Vec<u128>,
        number: u64,
    ) -> Result<(), String> {
        let mut pending = HashMap::new();
        if let Some(Unwritten::Chunk(_, arrivals)) = self.unwritten.get_mut(&pos) {
            pending = std::mem::take(arrivals);
            let mut ids = Vec::new();
            uuids_in(&chunk.entities, &mut ids);
            ids.sort_unstable();
            pending.retain(|&id, _| {
                ids.binary_search(&id).is_ok()
                    && !self.hidden.get(&pos).is_some_and(|h| h.contains(id))
            });
        }
        let empty = chunk.entities.is_empty() && chunk.extra.is_empty();
        let nbt = Tag::compound(chunk.into_nbt());
        let written = if empty {
            self.write_bytes(pos, None)
        } else {
            let bytes = timing::SERIALISE.measure(|| glowberry_nbt::to_disk_bytes("", &nbt));
            bytes.map_err(|e| e.to_string()).and_then(|bytes| {
                // Nothing moves in a chunk that isn't loaded.
                if bytes == before {
                    return Ok(());
                }
                self.write_bytes(pos, Some(&bytes))
            })
        };
        if written.is_err() {
            pending.extend(here.into_iter().map(|id| (id, number)));
            self.unwritten.insert(pos, Unwritten::Chunk(nbt, pending));
            return written;
        }
        #[cfg(test)]
        if let Some(check) = self.homes.lock().after_write.clone() {
            check();
        }
        self.unwritten.remove(&pos);
        let mut shared = self.homes.lock();
        for (id, pass) in pending {
            shared.settle(&[id], pass);
        }
        shared.settle(&here, number);
        if number == self.seen
            && let Some(pass) = &mut self.pass
        {
            pass.written.extend(here);
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn attempted(&self, write: &PlayerWrite) -> bool {
        self.homes.lock().attempted(&write.waits)
    }

    pub fn player_saved(&self, owner: u128, write: &PlayerWrite) {
        #[cfg(test)]
        if let Some(check) = self.homes.lock().after_write.clone() {
            check();
        }
        let mut shared = self.homes.lock();
        shared.settle(&write.ids, write.pass);
        if write.leaving {
            shared.logged_out(owner, write.pass);
        }
    }

    fn read_bytes(&mut self, pos: ChunkPos) -> Result<Option<Vec<u8>>, String> {
        #[cfg(test)]
        if self.homes.failures().reads {
            return Err("a test stopped it".into());
        }
        self.regions.read(pos.x, pos.z).map_err(|e| e.to_string())
    }

    fn write_bytes(&mut self, pos: ChunkPos, bytes: Option<&[u8]>) -> Result<(), String> {
        #[cfg(test)]
        if self.homes.failures().writes {
            return Err("a test stopped it".into());
        }
        let Some(bytes) = bytes else {
            return self.regions.clear(pos.x, pos.z).map_err(|e| e.to_string());
        };
        #[cfg(target_arch = "wasm32")]
        let res = write_region(&mut self.regions, pos, bytes);
        #[cfg(not(target_arch = "wasm32"))]
        let res = super::io::write_region_with(&mut self.regions, &mut self.compressor, pos, bytes);
        res.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{Dimension, entity_homes::Failures};

    #[test]
    fn a_broken_disk_is_logged_once_until_it_works() {
        let dir = std::env::temp_dir().join(format!("glowberry-log-{}", uuid::Uuid::new_v4()));
        let homes = Homes::new(Dimension::Overworld);
        let mobs = Arc::new(MobRegistry::vanilla());
        let mut storage = EntityStorage::new(&dir, mobs, homes.clone());
        let pos = ChunkPos { x: 0, z: 0 };
        // One leaves the chunk each time, so the write waits for its new home.
        let mut save = |failures, entity: Option<Compound>| {
            homes.fail(failures);
            storage.begin(vec![1], homes.sent());
            let entry = entity.map(|nbt| {
                let nbt = glowberry_nbt::to_disk_bytes("", &Tag::compound(nbt));
                (0, StoredEntity::Raw(nbt.unwrap().into()))
            });
            let write = EntityWrite {
                entries: entry.into_iter().collect(),
                extra: None,
                mode: WriteMode::Whole,
            };
            storage.save(pos, write);
            storage.end();
            storage.reached(homes.begin([Dimension::Overworld].into_iter()));
            storage.retry()
        };
        let log = crate::test_log::capture(|| {
            let [reads, writes] = [true, false].map(|reads| Failures {
                reads,
                writes: !reads,
            });
            for failures in [reads, writes] {
                let one = Compound::new().with("UUID", vec![0_i32, 0, 0, 1]);
                assert!(save(Failures::default(), Some(one)));
                for _ in 0..3 {
                    assert!(!save(failures, None));
                }
                assert!(save(Failures::default(), None));
                assert_eq!(homes.outstanding(), [0; 3]);
            }
        });
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(log.matches("ERROR").count(), 2, "{log}");
    }
}
