//! The chunk IO thread's access to its dimension's separate entity regions.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::{collections::HashMap, sync::Arc};

#[cfg(target_arch = "wasm32")]
use super::io::write_region;
use super::{io::RegionStorage, timing};
use glowberry_anvil::EntityChunk;
#[cfg(not(target_arch = "wasm32"))]
use glowberry_anvil::{Compression, Compressor};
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
    /// Adds entities the game is letting go of.
    HandOver,
}

/// Takes the given UUIDs, which are sorted, out of a stored chunk. Riders
/// that aren't among them stay, without the vehicle they had. Nothing is
/// rebuilt if there is nothing to take.
fn take_out(entities: &mut Vec<Compound>, uuids: &[u128]) {
    fn riders(entity: &Compound) -> impl Iterator<Item = &Compound> {
        let riders = entity.list("Passengers").into_iter().flatten();
        riders.filter_map(Tag::as_compound)
    }
    fn listed(entity: &Compound, uuids: &[u128]) -> bool {
        read_uuid(entity, "UUID").is_some_and(|uuid| uuids.binary_search(&uuid).is_ok())
    }
    fn affected(entity: &Compound, uuids: &[u128]) -> bool {
        listed(entity, uuids) || riders(entity).any(|rider| affected(rider, uuids))
    }
    /// Returns the entity if it stays. Riders left behind go in `kept`.
    fn part(mut entity: Compound, uuids: &[u128], kept: &mut Vec<Compound>) -> Option<Compound> {
        if !affected(&entity, uuids) {
            return Some(entity);
        }
        let stays = !listed(&entity, uuids);
        let mut seated = Vec::new();
        for rider in entity
            .remove("Passengers")
            .and_then(Tag::into_list)
            .into_iter()
            .flatten()
        {
            let rider = rider.into_compound().and_then(|r| part(r, uuids, kept));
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
    if uuids.is_empty() || !entities.iter().any(|entity| affected(entity, uuids)) {
        return;
    }
    let mut kept = Vec::with_capacity(entities.len());
    for entity in std::mem::take(entities) {
        let entity = part(entity, uuids, &mut kept);
        kept.extend(entity);
    }
    *entities = kept;
}

pub struct EntityStorage {
    regions: RegionStorage,
    #[cfg(not(target_arch = "wasm32"))]
    compressor: Compressor,
    mobs: Arc<MobRegistry>,
    /// The sorted UUIDs of each chunk's [`WriteMode::Spare`] copies. The game
    /// still has those entities, or had them until after its last write here,
    /// so a load leaves the copies out and the next write replaces them.
    spares: HashMap<ChunkPos, Box<[u128]>>,
}

impl EntityStorage {
    /// Entity regions under a dimension's folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(dimension: &Path, mobs: Arc<MobRegistry>) -> Self {
        let compression = Compression::default();
        Self {
            regions: RegionStorage::new(dimension.join("entities"), compression, 4),
            compressor: Compressor::new(compression),
            mobs,
            spares: HashMap::new(),
        }
    }

    #[cfg(feature = "embedded")]
    pub(super) fn in_memory(regions: RegionStorage, mobs: Arc<MobRegistry>) -> Self {
        Self {
            regions,
            #[cfg(not(target_arch = "wasm32"))]
            compressor: Compressor::new(Compression::default()),
            mobs,
            spares: HashMap::new(),
        }
    }

    /// The chunk and the bytes it was read from.
    fn read_chunk(&mut self, pos: ChunkPos) -> Result<Option<(EntityChunk, Vec<u8>)>, String> {
        let Some(bytes) = self.regions.read(pos.x, pos.z).map_err(|e| e.to_string())? else {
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
        let result = self.read_chunk(pos).and_then(|chunk| {
            let Some((mut chunk, _)) = chunk else {
                return Ok(None);
            };
            if let Some(spares) = self.spares.get(&pos) {
                take_out(&mut chunk.entities, spares);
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

    pub fn save(&mut self, pos: ChunkPos, write: EntityWrite) -> Result<(), String> {
        let mode = write.mode;
        let mut uuids = Vec::new();
        if mode != WriteMode::Whole {
            write.entries.iter().for_each(|(_, e)| e.uuids(&mut uuids));
            uuids.sort_unstable();
        }
        let old = self.spares.remove(&pos).unwrap_or_default();
        let result = self.write(pos, write, &old, &uuids);
        if mode == WriteMode::Spare {
            // The old copies are still there if the write failed.
            let spares = if result.is_ok() { uuids.into() } else { old };
            if !spares.is_empty() {
                self.spares.insert(pos, spares);
            }
        }
        if self.spares.is_empty() {
            self.spares.shrink_to_fit();
        }
        result
    }

    fn write(
        &mut self,
        pos: ChunkPos,
        mut write: EntityWrite,
        spares: &[u128],
        uuids: &[u128],
    ) -> Result<(), String> {
        let stored = match write.mode {
            WriteMode::Whole => None,
            WriteMode::Spare | WriteMode::HandOver => self.read_chunk(pos)?,
        };
        let (mut chunk, before) = stored.unzip();
        if let Some(chunk) = &mut chunk {
            take_out(&mut chunk.entities, spares);
            take_out(&mut chunk.entities, uuids);
        }
        let mut chunk = chunk.unwrap_or_else(|| EntityChunk {
            data_version: WORLD_VERSION,
            position: [pos.x, pos.z],
            entities: Vec::new(),
            extra: write.extra.map(Arc::unwrap_or_clone).unwrap_or_default(),
        });
        write.entries.sort_unstable_by_key(|&(order, _)| order);
        for (_, entry) in write.entries {
            chunk
                .entities
                .push(entry.into_nbt().map_err(|e| e.to_string())?);
        }
        if chunk.entities.is_empty() && chunk.extra.is_empty() {
            return self.regions.clear(pos.x, pos.z).map_err(|e| e.to_string());
        }
        let bytes = timing::SERIALISE
            .measure(|| chunk.to_bytes())
            .map_err(|e| e.to_string())?;
        // Nothing moves in a chunk that isn't loaded.
        if before.is_some_and(|before| before == bytes) {
            return Ok(());
        }
        #[cfg(target_arch = "wasm32")]
        let res = write_region(&mut self.regions, pos, &bytes);
        #[cfg(not(target_arch = "wasm32"))]
        let res =
            super::io::write_region_with(&mut self.regions, &mut self.compressor, pos, &bytes);
        res.map_err(|e| e.to_string())
    }
}
