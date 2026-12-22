//! The chunk IO thread's access to its dimension's separate entity regions.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[cfg(target_arch = "wasm32")]
use super::io::write_region;
use super::{
    entity_homes::{Homes, Shared},
    io::RegionStorage,
    timing,
};
#[cfg(not(target_arch = "wasm32"))]
use glowberry_anvil::{Compression, Compressor};
use glowberry_anvil::{EntityChunk, PlayerData};
use glowberry_data::{VERSION_NAME, WORLD_VERSION, spawns::Counts};
use glowberry_nbt::{Compound, Tag};
use tracing::{error, warn};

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
    /// Copies of entities that are somewhere else now, each with the full
    /// save that will have stored it there at the latest.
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
    /// Sorted UUIDs of everything the game still has, in any dimension.
    live: Vec<u128>,
    /// The next full save, or the one these writes belong to.
    save: u64,
    written: HashSet<u128>,
    /// Chunks an entity has left. Its new home may be later in this pass.
    waiting: Vec<(ChunkPos, EntityWrite)>,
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
    /// What chunks should hold whose last write failed, if anything.
    unwritten: HashMap<ChunkPos, Option<Vec<u8>>>,
    pass: Option<Pass>,
    /// The last full save whose writes have all been handled here.
    handled: u64,
}

impl EntityStorage {
    /// Entity regions under a dimension's folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(dimension: &Path, mobs: Arc<MobRegistry>, homes: Homes) -> Self {
        let regions = RegionStorage::new(dimension.join("entities"), Compression::default(), 4);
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
            compressor: Compressor::new(Compression::default()),
            mobs,
            homes,
            hidden: HashMap::new(),
            unwritten: HashMap::new(),
            pass: None,
            handled: 0,
        }
    }

    /// The chunk and the bytes it was read from.
    fn read_chunk(&mut self, pos: ChunkPos) -> Result<Option<(EntityChunk, Vec<u8>)>, String> {
        let bytes = match self.unwritten.get(&pos) {
            Some(bytes) => bytes.clone(),
            None => self.regions.read(pos.x, pos.z).map_err(|e| e.to_string())?,
        };
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        let chunk = EntityChunk::from_bytes(&bytes).map_err(|e| e.to_string())?;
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

    pub fn load(&mut self, pos: ChunkPos) -> Result<Option<Box<EntityRead>>, ()> {
        // A finished chunk can come back between a pass's writes.
        if let Some(pass) = &mut self.pass
            && let Some(at) = pass.waiting.iter().position(|&(p, _)| p == pos)
        {
            let (_, write) = pass.waiting.swap_remove(at);
            let result = self.write(pos, write, true);
            log(pos, result.map(drop));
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
            if self.unwritten.contains_key(&pos) {
                let mut back = Vec::new();
                uuids_in(&chunk.entities, &mut back);
                self.homes.lock().settle(&back);
            }
            if chunk.entities.is_empty() && chunk.extra.is_empty() {
                return Ok(None);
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

    /// Starts a pass. `live` has every UUID the game still has, in any
    /// dimension, wherever it will be saved.
    pub fn begin(&mut self, mut live: Vec<u128>, save: u64) {
        live.sort_unstable();
        self.pass = Some(Pass {
            live,
            save,
            written: HashSet::new(),
            waiting: Vec::new(),
        });
    }

    pub fn save(&mut self, pos: ChunkPos, write: EntityWrite) -> bool {
        let result = self.write(pos, write, false).map(|waits| {
            if let (Some(write), Some(pass)) = (waits, &mut self.pass) {
                pass.waiting.push((pos, write));
            }
        });
        log(pos, result)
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
            let result = self.write(pos, write, true);
            ok &= log(pos, result.map(drop));
        }
        ok &= self.drop_left_copies();
        self.pass = None;
        self.report(true);
        ok
    }

    /// Every write of full save `save` has been handled here. The save counts
    /// as stored once no failed write is left.
    pub fn reached(&mut self, save: u64) {
        self.handled = save;
    }

    /// Tries failed writes again.
    pub fn retry(&mut self) -> bool {
        let mut ok = true;
        for pos in self.unwritten.keys().copied().collect::<Vec<_>>() {
            let result = self.read_chunk(pos).and_then(|chunk| {
                let here = chunk.map_or_else(Vec::new, |(chunk, _)| self.at_home(pos, &chunk));
                let bytes = self.unwritten.remove(&pos).expect("a listed chunk");
                self.put(pos, bytes, here)
            });
            ok &= log(pos, result);
        }
        if self.unwritten.is_empty() {
            self.homes.finished(self.handled);
        }
        ok &= self.drop_left_copies();
        self.report(false);
        ok
    }

    fn report(&mut self, ended_pass: bool) {
        if self.hidden.is_empty() {
            self.hidden.shrink_to_fit();
        }
        if self.unwritten.is_empty() {
            self.unwritten.shrink_to_fit();
        }
        let left = self.hidden.values().map(|hidden| hidden.left.len()).sum();
        self.homes.report(left, self.unwritten.len(), ended_pass);
    }

    /// Whether a stored copy is all there may be on disk of an entity that
    /// has gone elsewhere. Full save `save` stores it there at the latest.
    fn is_needed(&self, shared: &Shared, uuid: u128, save: u64) -> bool {
        let live = self.pass.as_ref().is_none_or(|pass| {
            pass.live.binary_search(&uuid).is_ok() && !pass.written.contains(&uuid)
        });
        shared.is_released(uuid) || (live && shared.stored() < save)
    }

    /// Drops the copies left behind that nothing needs any more.
    fn drop_left_copies(&mut self) -> bool {
        let mut done = Vec::new();
        {
            let shared = self.homes.lock();
            for (&pos, hidden) in &self.hidden {
                let gone = hidden.left.iter().copied();
                let gone = gone.filter(|&(uuid, save)| !self.is_needed(&shared, uuid, save));
                let gone: Vec<_> = gone.map(|(uuid, _)| uuid).collect();
                if !gone.is_empty() {
                    done.push((pos, gone));
                }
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
                self.store(pos, chunk, Some(before))
            });
            ok &= log(pos, result);
        }
        ok
    }

    /// Merges `write` into the stored chunk. Unless this is its `last` turn,
    /// it is handed back if it would leave a copy behind.
    fn write(
        &mut self,
        pos: ChunkPos,
        mut write: EntityWrite,
        last: bool,
    ) -> Result<Option<EntityWrite>, String> {
        let whole = write.mode == WriteMode::Whole;
        let mut here = Vec::new();
        write.entries.iter().for_each(|(_, e)| e.uuids(&mut here));
        here.sort_unstable();
        let is_here = |uuid: u128| here.binary_search(&uuid).is_ok();

        let nothing_elsewhere = self.pass.as_ref().is_some_and(|pass| pass.live.is_empty())
            && !self.homes.lock().has_released();
        let stored = if whole && nothing_elsewhere {
            None
        } else {
            match self.read_chunk(pos) {
                // The game has all of it, so there is nothing to lose here.
                Err(error) if whole => {
                    warn!(
                        x = pos.x,
                        z = pos.z,
                        "replacing a stored entity chunk: {error}"
                    );
                    None
                }
                stored => stored?,
            }
        };
        let (mut chunk, before) = stored.unzip();
        let mut left = Vec::new();
        if let Some(chunk) = &mut chunk {
            let hidden = self.hidden.get(&pos);
            // The game never read anything else a chunk stores.
            let has_left = |uuid| whole || hidden.is_some_and(|hidden| hidden.contains(uuid));
            let mut stored = Vec::new();
            uuids_in(&chunk.entities, &mut stored);
            stored.sort_unstable();
            stored.dedup();
            let shared = self.homes.lock();
            let next = self
                .pass
                .as_ref()
                .map_or(shared.next_save(), |pass| pass.save);
            for uuid in stored {
                if !is_here(uuid) && has_left(uuid) {
                    let save = hidden.and_then(|h| h.left(uuid)).unwrap_or(next);
                    if self.is_needed(&shared, uuid, save) {
                        left.push((uuid, save));
                    }
                }
            }
            drop(shared);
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
            chunk
                .entities
                .push(entry.into_nbt().map_err(|e| e.to_string())?);
        }
        let spares: Box<[u128]> = if write.mode == WriteMode::Spare {
            here.into()
        } else {
            Box::default()
        };
        if left.is_empty() && spares.is_empty() {
            self.hidden.remove(&pos);
        } else {
            self.hidden.insert(pos, Hidden { spares, left });
        }
        self.store(pos, chunk, before).map(|()| None)
    }

    /// The entities a chunk is about to be the home of: all but the copies
    /// left behind.
    fn at_home(&self, pos: ChunkPos, chunk: &EntityChunk) -> Vec<u128> {
        let mut here = Vec::new();
        uuids_in(&chunk.entities, &mut here);
        if let Some(hidden) = self.hidden.get(&pos) {
            here.retain(|&uuid| hidden.left(uuid).is_none());
        }
        here
    }

    /// Writes a chunk unless it matches `before`, which the last read gave.
    fn store(
        &mut self,
        pos: ChunkPos,
        chunk: EntityChunk,
        before: Option<Vec<u8>>,
    ) -> Result<(), String> {
        let here = self.at_home(pos, &chunk);
        let bytes = if chunk.entities.is_empty() && chunk.extra.is_empty() {
            None
        } else {
            let bytes = timing::SERIALISE.measure(|| chunk.to_bytes());
            Some(bytes.map_err(|e| e.to_string())?)
        };
        // Nothing moves in a chunk that isn't loaded.
        if bytes.is_some() && bytes == before && !self.unwritten.contains_key(&pos) {
            self.settle(&here);
            return Ok(());
        }
        self.put(pos, bytes, here)
    }

    /// Puts a chunk on disk, or keeps it for [`Self::retry`].
    fn put(
        &mut self,
        pos: ChunkPos,
        bytes: Option<Vec<u8>>,
        here: Vec<u128>,
    ) -> Result<(), String> {
        if let Err(error) = self.write_bytes(pos, bytes.as_deref()) {
            self.unwritten.insert(pos, bytes);
            return Err(error);
        }
        self.unwritten.remove(&pos);
        self.settle(&here);
        Ok(())
    }

    /// Notes that these entities are on disk where they belong.
    fn settle(&mut self, here: &[u128]) {
        self.homes.lock().settle(here);
        if let Some(pass) = &mut self.pass {
            pass.written.extend(here);
        }
    }

    /// Notes that a player's file is written. It is the home of a vehicle
    /// they ride alone.
    pub fn player_saved(&self, player: &PlayerData) {
        let mut shared = self.homes.lock();
        if shared.has_released()
            && let Some(tree) = player.data.compound("RootVehicle")
            && let Some(root) = tree.compound("Entity")
        {
            let mut uuids = Vec::new();
            uuids_in(std::slice::from_ref(root), &mut uuids);
            shared.settle(&uuids);
        }
    }

    fn write_bytes(&mut self, pos: ChunkPos, bytes: Option<&[u8]>) -> Result<(), String> {
        #[cfg(test)]
        if self.homes.writes_fail() {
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

/// Logs a failed write and says whether it was fine.
fn log(pos: ChunkPos, result: Result<(), String>) -> bool {
    if let Err(error) = &result {
        error!(x = pos.x, z = pos.z, "saving entity chunk: {error}");
    }
    result.is_ok()
}
