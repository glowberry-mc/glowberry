//! Only a reservation crossing a chunk boundary needs to outlive its
//! owner in memory. The site and the owner's entity chunk suffice. As
//! soon as that chunk returns, its own saved memories take over again.

use glowberry_data::{
    BlockState,
    property::{PART, Part},
    tags::block::CAULDRONS,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use super::{World, chunk::ChunkPos, io::Request};
use crate::entity::saved::{EntityTree, StoredEntity};

pub(super) const FILE: &str = "data/glowberry/claims.dat";

#[derive(Default)]
pub(crate) struct Claims {
    // Sorted by packed position. A bell may occur up to 32 times.
    entries: Vec<[i64; 2]>,
    saved: bool,
}

fn owner(pos: ChunkPos) -> i64 {
    i64::from(pos.x as u32) | (i64::from(pos.z) << 32)
}

impl Claims {
    pub(super) fn decode(data: &Compound) -> Self {
        let mut entries = data
            .long_array("sites")
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .to_vec();
        entries.sort_unstable();
        Self {
            entries,
            saved: true,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(
        dir: &std::path::Path,
        dimension: super::Dimension,
        protect: impl FnOnce(&'static str),
    ) -> Self {
        let path = dimension.folder(dir).join(FILE);
        match glowberry_anvil::world_state::read_saved_data(&path) {
            Ok(Some((data, _))) => Self::decode(&data),
            Ok(None) => Self::default(),
            Err(error) => {
                protect(FILE);
                tracing::warn!(%error, "could not read villager claims");
                Self::default()
            }
        }
    }

    pub(crate) fn count(&self, pos: BlockPos) -> usize {
        let key = pos.packed();
        let start = self.entries.partition_point(|e| e[0] < key);
        self.entries[start..]
            .iter()
            .take_while(|e| e[0] == key)
            .count()
    }

    /// The sites held by villagers in unloaded chunks.
    pub(crate) fn sites(&self) -> impl Iterator<Item = BlockPos> + '_ {
        self.entries.iter().map(|e| BlockPos::from_packed(e[0]))
    }

    pub(super) fn block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if self.entries.is_empty()
            || (old.block() == new.block()
                && !(old.get(PART) == Some(Part::Head) && new.get(PART) != Some(Part::Head)))
            || (CAULDRONS.contains(old.block().0) && CAULDRONS.contains(new.block().0))
        {
            return;
        }
        let key = pos.packed();
        let start = self.entries.partition_point(|e| e[0] < key);
        let end = self.entries.partition_point(|e| e[0] <= key);
        if start < end {
            self.entries.drain(start..end);
            self.trim();
        }
    }

    pub(crate) fn returned(&mut self, pos: ChunkPos) {
        self.entries.retain(|e| e[1] != owner(pos));
        self.trim();
    }

    fn trim(&mut self) {
        if self.entries.len() < self.entries.capacity() / 4 {
            self.entries.shrink_to_fit();
        }
    }
}

impl World {
    /// All passengers return with the root's chunk, even across a chunk edge.
    pub(crate) fn collect_claims(
        &self,
        pos: ChunkPos,
        entry: &StoredEntity,
        into: &mut Vec<[i64; 2]>,
    ) {
        match entry {
            StoredEntity::Tree(tree) => self.tree_claims(pos, tree, into),
            StoredEntity::Mob(mob) => {
                let Some(v) = mob.villager() else { return };
                let m = &v.memories;
                for site in [m.home, m.job_site.or(m.potential_job_site), m.meeting_point]
                    .into_iter()
                    .flatten()
                {
                    if site.dimension == self.dimension as u8 && ChunkPos::of_block(site.pos) != pos
                    {
                        into.push([site.pos.packed(), owner(pos)]);
                    }
                }
            }
            _ => (),
        }
    }

    fn tree_claims(&self, pos: ChunkPos, tree: &EntityTree, into: &mut Vec<[i64; 2]>) {
        self.collect_claims(pos, &tree.entity, into);
        for passenger in &tree.passengers {
            self.tree_claims(pos, passenger, into);
        }
    }

    /// A save needs both live and dormant reservations, but only the
    /// latter survive on the game thread between saves.
    pub(crate) fn snapshot_claims(&mut self, unload: bool, mut claims: Vec<[i64; 2]>) {
        if unload {
            if !claims.is_empty() {
                self.claims.entries.append(&mut claims);
                self.claims.entries.sort_unstable();
            }
            return;
        }
        self.save_claims(claims);
    }

    pub(super) fn save_claims(&mut self, mut live: Vec<[i64; 2]>) {
        live.extend_from_slice(&self.claims.entries);
        if self.claims.saved || !live.is_empty() {
            self.claims.saved = !live.is_empty();
            let data = Compound::new().with("sites", Tag::long_array(live.into_flattened()));
            self.io.send(Request::SaveDimensionData(FILE, data));
        }
    }
}
