//! A chest keeps its loot table until the searches finish. Replay the
//! same roll with the answers before splitting stacks and shuffling slots.
//! The stock filter discards an unsuccessful map before that shuffle.

use super::{BlockPos, Poll, Search, World};
use crate::{
    block_entity::StorageBlockEntity,
    game::tables::{Cast, Stage},
    loot::{Breaking, ChestMaps},
    world::{Dimension, MenuBlock, View},
};
use glowberry_data::{BlockState, SyncedRegistry};
use glowberry_protocol::item::ItemStack;

pub(super) struct Chest {
    block: Option<MenuBlock>,
    roll: Roll,
    search: Search,
}

struct Roll {
    pos: BlockPos,
    state: BlockState,
    luck: f32,
    /// The network id of who opened it, for as long as they stay.
    opener: Option<i32>,
    // A broken chest can finish its roll after the block is gone.
    removed: Option<StorageBlockEntity>,
    maps: ChestMaps,
}

impl World {
    pub(crate) fn waiting_for_map(&self, pos: BlockPos) -> bool {
        self.dimension == Dimension::Overworld
            && self.state().maps.chests.iter().any(|c| {
                c.block
                    .is_some_and(|b| b.pos == pos && self.open_inventories.contains(b))
            })
    }

    pub(crate) fn chest_views(&self) -> impl Iterator<Item = View> + '_ {
        self.state()
            .maps
            .chests
            .iter()
            .filter(|_| self.dimension == Dimension::Overworld)
            .filter_map(|c| c.search.load_view())
    }

    /// Whether loot is still waiting for a map's destination.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn awaits_chest_maps(&self) -> bool {
        self.dimension == Dimension::Overworld && !self.state().maps.chests.is_empty()
    }

    fn chest_maps(&self, pos: BlockPos) -> ChestMaps {
        let biome = SyncedRegistry::get("minecraft:worldgen/biome")
            .and_then(|registry| {
                registry
                    .entries
                    .get(usize::from(self.biome([pos.x, pos.y, pos.z])))
            })
            .copied();
        ChestMaps {
            biome,
            search: self.searches_maps(),
            ..Default::default()
        }
    }

    /// A machine opens the container with zero luck and an empty cast. Says
    /// whether the container can be used. One whose table was stopped keeps
    /// it for the next try, and what is put in there meanwhile would be lost.
    #[must_use]
    pub(crate) fn roll_container_loot(
        &mut self,
        pos: BlockPos,
        luck: f32,
        opener: Option<i32>,
        cast: Cast<'_>,
    ) -> bool {
        let Some((storage, table)) = self.pending_loot(pos) else {
            return true;
        };
        if self.waiting_for_map(pos) {
            return true;
        }
        if opener.is_none() && storage.retry.holds_back(table, self.time) {
            return false;
        }
        let roll = Roll {
            pos,
            state: self.block(pos),
            luck,
            opener,
            removed: None,
            maps: self.chest_maps(pos),
        };
        self.roll_chest(roll, cast);
        self.pending_loot(pos).is_none() || self.waiting_for_map(pos)
    }

    /// The container at `pos` and the table it has yet to be filled from.
    fn pending_loot(&self, pos: BlockPos) -> Option<(&StorageBlockEntity, &str)> {
        let storage = self.block_entity(pos)?.as_storage()?;
        Some((storage, storage.extra.as_deref()?.str("LootTable")?))
    }

    pub(crate) fn broken_chest(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        storage: StorageBlockEntity,
    ) -> Option<StorageBlockEntity> {
        if storage
            .extra
            .as_deref()
            .and_then(|nbt| nbt.str("LootTable"))
            .is_none()
        {
            return Some(storage);
        }
        let roll = Roll {
            pos,
            state,
            luck: 0.,
            opener: None,
            removed: Some(storage),
            maps: self.chest_maps(pos),
        };
        self.roll_chest(roll, Cast::default())
    }

    fn roll_chest(&mut self, mut roll: Roll, cast: Cast<'_>) -> Option<StorageBlockEntity> {
        let pos = roll.pos;
        let storage = roll
            .removed
            .as_ref()
            .or_else(|| self.block_entity(pos)?.as_storage())?;
        let id = storage.extra.as_ref()?.str("LootTable")?.to_owned();
        let mut sequence = crate::loot::Draw::new(self, &id);
        let breaking = Breaking {
            state: roll.state,
            pos,
            tool: &ItemStack::EMPTY,
            metadata: None,
            breaker: roll.removed.is_none(),
            luck: roll.luck,
            explosion_radius: None,
            block_at: &|at| self.block(at),
            stage: Stage::when(|| {
                Stage::new(Cast {
                    this: roll.opener.and_then(|id| cast.find(id)),
                    ..cast
                })
            })
            .map(|stage| (&*self, stage)),
        };
        let mut items = storage.roll_loot(&breaking, &mut sequence, &roll.maps)?;
        if items.is_err() && roll.removed.is_some() {
            // With the chest gone there is no next try, so it is vanilla's.
            let own = Breaking {
                stage: None,
                ..breaking
            };
            items = storage.roll_loot(&own, &mut sequence, &roll.maps)?;
        }
        if items.is_err() && roll.opener.is_none() {
            storage.retry.stopped(&id, self.time);
        }
        let items = items.ok()?;
        if let Some(target) = roll.maps.waiting.take() {
            let block = roll
                .removed
                .is_none()
                .then(|| self.open_inventories.open(pos));
            let search = self.search_map(pos, target);
            self.maps().chests.push(Chest {
                block,
                roll,
                search,
            });
            return None;
        }
        sequence.commit(self, &id);
        if let Some(storage) = roll
            .removed
            .as_mut()
            .or_else(|| self.block_entity_mut(pos)?.as_storage_mut())
        {
            storage.store_rolled_loot(items);
        }
        roll.removed
    }

    /// `cast` is everybody, as whoever opened one is asked for again.
    pub(crate) fn finish_map_chests(
        &mut self,
        cast: Cast<'_>,
    ) -> Vec<(BlockPos, StorageBlockEntity)> {
        let mut drops = Vec::new();
        if self.dimension != Dimension::Overworld || self.state().maps.chests.is_empty() {
            return drops;
        }
        let mut chests = std::mem::take(&mut self.maps().chests);
        let mut index = 0;
        while index < chests.len() {
            let chest = &mut chests[index];
            if chest
                .block
                .is_some_and(|b| !self.open_inventories.contains(b))
            {
                chests.remove(index);
                continue;
            }
            let Poll::Ready(answer) = self.poll_map(&mut chest.search) else {
                index += 1;
                continue;
            };
            let Chest {
                block,
                mut roll,
                search,
            } = chests.remove(index);
            if let Some(block) = block {
                self.open_inventories.close(block);
            }
            roll.maps.answers.push((search.query.target, answer));
            let pos = roll.pos;
            if let Some(storage) = self.roll_chest(roll, cast) {
                drops.push((pos, storage));
            }
        }
        chests.append(&mut self.maps().chests);
        self.maps().chests = chests;
        drops
    }
}
