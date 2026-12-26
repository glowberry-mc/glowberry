//! A compass can outlive the chunk holding its target. Keep one packed
//! position per lodestone, grouped by chunk for replacement on load.

use glowberry_data::block;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use super::chunk::{Chunk, ChunkPos};

pub(super) const FILE: &str = "data/glowberry/lodestones.dat";

#[derive(Default)]
pub(crate) struct Lodestones {
    positions: Vec<i64>,
    dirty: bool,
    imported: bool,
    pending: Option<BlockPos>,
    missing: Option<BlockPos>,
    /// A target whose chunk could not be read. It keeps pointing, as on a
    /// read error, but isn't read again every tick.
    unreadable: Option<BlockPos>,
}

fn key(packed: i64) -> (i32, i32, i64) {
    let ChunkPos { x, z } = ChunkPos::of_block(BlockPos::from_packed(packed));
    (x, z, packed)
}

impl Lodestones {
    pub(super) fn decode(data: &Compound) -> Self {
        let mut positions = data.long_array("positions").unwrap_or_default().to_vec();
        positions.sort_unstable_by_key(|&p| key(p));
        positions.dedup();
        Self {
            positions,
            ..Self::default()
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(
        dir: &std::path::Path,
        dimension: super::Dimension,
        protect: impl FnOnce(&'static str),
    ) -> Self {
        let path = dimension.folder(dir).join(FILE);
        let mut index = match glowberry_anvil::world_state::read_saved_data(&path) {
            Ok(Some((data, _))) => Self::decode(&data),
            Ok(None) => Self::default(),
            Err(error) => {
                protect(FILE);
                tracing::warn!(%error, "could not read lodestones");
                Self::default()
            }
        };
        index.imported = dimension.folder(dir).join("poi").is_dir();
        index
    }

    pub(super) fn checked(&mut self, pos: BlockPos, found: Option<bool>) {
        if self.pending != Some(pos) {
            return;
        }
        self.pending = None;
        match found {
            Some(true) => self.set(pos, true),
            Some(false) => self.missing = Some(pos),
            // Never erase a target on a read error, and don't retry it.
            None => self.unreadable = Some(pos),
        }
    }

    pub(super) fn snapshot(&mut self) -> Option<Compound> {
        std::mem::take(&mut self.dirty)
            .then(|| Compound::new().with("positions", Tag::long_array(self.positions.clone())))
    }

    fn find(&self, pos: BlockPos) -> Result<usize, usize> {
        self.positions
            .binary_search_by_key(&key(pos.packed()), |&p| key(p))
    }

    pub(crate) fn contains(&self, pos: BlockPos) -> bool {
        self.find(pos).is_ok()
    }

    pub(super) fn set(&mut self, pos: BlockPos, present: bool) {
        match (self.find(pos), present) {
            (Err(i), true) => self.positions.insert(i, pos.packed()),
            (Ok(i), false) => {
                self.positions.remove(i);
            }
            _ => return,
        }
        self.dirty = true;
    }

    pub(super) fn loaded(&mut self, pos: ChunkPos, chunk: &Chunk, present: bool) {
        if self.pending.is_some_and(|at| ChunkPos::of_block(at) == pos) {
            self.pending = None;
        }
        if !present && self.positions.is_empty() {
            return;
        }
        let start = self
            .positions
            .partition_point(|&p| key(p) < (pos.x, pos.z, i64::MIN));
        let len = self.positions[start..]
            .iter()
            .take_while(|&&p| ChunkPos::of_block(BlockPos::from_packed(p)) == pos)
            .count();
        let mut found = Vec::new();
        if present {
            chunk.block_positions(pos, block::LODESTONE.block(), |at| found.push(at.packed()));
            found.sort_unstable();
        }
        if self.positions[start..start + len] != found {
            self.positions.splice(start..start + len, found);
            self.dirty = true;
        }
    }
}

impl super::World {
    pub(crate) fn missing_lodestone(&mut self, pos: BlockPos) -> bool {
        if !(self.min_y()..=self.max_y()).contains(&pos.y) {
            return true;
        }
        if self.lodestones.contains(pos) {
            return false;
        }
        if !self.lodestones.imported
            || self.loaded(ChunkPos::of_block(pos)).is_some()
            || self.lodestones.missing == Some(pos)
        {
            return true;
        }
        // A vanilla save may have a valid target we have never visited.
        // Check one unknown target at a time without generating terrain.
        if self.lodestones.unreadable == Some(pos) {
            return false;
        }
        if self.lodestones.pending.is_none() {
            self.lodestones.pending = Some(pos);
            self.io.send(super::Request::CheckLodestone(pos));
        }
        false
    }
}
