//! A chest keeps its loot table until the searches finish. Replay the
//! same roll with the answers before splitting stacks and shuffling slots.
//! The stock filter discards an unsuccessful map before that shuffle.

use super::{BlockPos, Poll, Search, World};
use crate::{
    block_entity::StorageBlockEntity,
    loot::{Breaking, ChestMaps},
    rng::Rng,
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
    // A broken chest can finish its roll after the block is gone.
    removed: Option<StorageBlockEntity>,
    maps: ChestMaps,
    initial: Rng,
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

    /// A machine opens the container with zero luck.
    pub fn roll_container_loot(&mut self, pos: BlockPos, luck: f32) {
        if self
            .block_entity(pos)
            .and_then(|e| e.as_storage())
            .and_then(|s| s.extra.as_deref())
            .and_then(|nbt| nbt.str("LootTable"))
            .is_none()
            || self.waiting_for_map(pos)
        {
            return;
        }
        let mut rng = self.rng.clone();
        let roll = Roll {
            pos,
            state: self.block(pos),
            luck,
            removed: None,
            maps: self.chest_maps(pos),
            initial: rng.clone(),
        };
        self.roll_chest(roll, &mut rng);
        self.rng = rng;
    }

    pub(crate) fn broken_chest(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        storage: StorageBlockEntity,
        rng: &mut Rng,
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
            removed: Some(storage),
            maps: self.chest_maps(pos),
            initial: rng.clone(),
        };
        self.roll_chest(roll, rng)
    }

    fn roll_chest(&mut self, mut roll: Roll, rng: &mut Rng) -> Option<StorageBlockEntity> {
        let pos = roll.pos;
        let storage = roll
            .removed
            .as_ref()
            .or_else(|| self.block_entity(pos)?.as_storage())?;
        let items = storage.roll_loot(
            &Breaking {
                state: roll.state,
                pos,
                tool: &ItemStack::EMPTY,
                breaker: roll.removed.is_none(),
                luck: roll.luck,
                explosion_radius: None,
                block_at: &|at| self.block(at),
            },
            rng,
            &mut roll.maps,
        )?;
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
        if let Some(storage) = roll
            .removed
            .as_mut()
            .or_else(|| self.block_entity_mut(pos)?.as_storage_mut())
        {
            storage.store_rolled_loot(items);
        }
        roll.removed
    }

    pub(crate) fn finish_map_chests(&mut self) -> Vec<(BlockPos, StorageBlockEntity)> {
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
                block, mut roll, ..
            } = chests.remove(index);
            if let Some(block) = block {
                self.open_inventories.close(block);
            }
            roll.maps.answers.push(answer);
            let pos = roll.pos;
            let mut rng = roll.initial.clone();
            if let Some(storage) = self.roll_chest(roll, &mut rng) {
                drops.push((pos, storage));
            }
        }
        chests.append(&mut self.maps().chests);
        self.maps().chests = chests;
        drops
    }
}
