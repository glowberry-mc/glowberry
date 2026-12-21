//! The chunk IO thread's access to its dimension's separate entity regions.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::Arc;

#[cfg(target_arch = "wasm32")]
use super::io::write_region;
use super::{io::RegionStorage, timing};
use glowberry_anvil::EntityChunk;
#[cfg(not(target_arch = "wasm32"))]
use glowberry_anvil::{Compression, Compressor};
use glowberry_data::{VERSION_NAME, WORLD_VERSION, spawns::Counts};
use glowberry_nbt::Compound;
use tracing::error;

use super::chunk::ChunkPos;
use crate::entity::{mob::MobRegistry, saved::StoredEntity};

pub struct EntityRead {
    pub entries: Vec<StoredEntity>,
    pub extra: Option<Arc<Compound>>,
    pub raw_counts: Option<Box<Counts>>,
    /// Deferred chunk population appends to any entities already installed for
    /// this chunk instead of replacing them.
    pub append: bool,
}

pub struct EntityWrite {
    /// Network ids give the insertion order across the separate pools.
    pub entries: Vec<(i32, StoredEntity)>,
    pub extra: Option<Arc<Compound>>,
    /// An entity can leave the loaded area before its destination has been
    /// read. Keep whatever the destination already holds in that case.
    pub append: bool,
}

pub struct EntityStorage {
    regions: RegionStorage,
    #[cfg(not(target_arch = "wasm32"))]
    compressor: Compressor,
    mobs: Arc<MobRegistry>,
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
        }
    }

    #[cfg(feature = "embedded")]
    pub(super) fn in_memory(regions: RegionStorage, mobs: Arc<MobRegistry>) -> Self {
        Self {
            regions,
            #[cfg(not(target_arch = "wasm32"))]
            compressor: Compressor::new(Compression::default()),
            mobs,
        }
    }

    fn read_chunk(&mut self, pos: ChunkPos) -> Result<Option<EntityChunk>, String> {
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
                "entity chunk has data version {}, expected {WORLD_VERSION}. +                 Open the world in vanilla {VERSION_NAME} once to upgrade it",
                chunk.data_version
            ));
        }
        Ok(Some(chunk))
    }

    pub fn load(&mut self, pos: ChunkPos) -> Result<Option<Box<EntityRead>>, ()> {
        let result = self.read_chunk(pos).and_then(|chunk| {
            let Some(chunk) = chunk else { return Ok(None) };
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
                append: false,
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

    pub fn save(&mut self, pos: ChunkPos, mut write: EntityWrite) -> Result<(), String> {
        let mut chunk = if write.append {
            self.read_chunk(pos)?
        } else {
            None
        }
        .unwrap_or_else(|| EntityChunk {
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
            self.regions.clear(pos.x, pos.z).map_err(|e| e.to_string())
        } else {
            let bytes = timing::SERIALISE
                .measure(|| chunk.to_bytes())
                .map_err(|e| e.to_string())?;
            #[cfg(target_arch = "wasm32")]
            let res = write_region(&mut self.regions, pos, &bytes);
            #[cfg(not(target_arch = "wasm32"))]
            let res =
                super::io::write_region_with(&mut self.regions, &mut self.compressor, pos, &bytes);
            res.map_err(|e| e.to_string())
        }
    }
}
