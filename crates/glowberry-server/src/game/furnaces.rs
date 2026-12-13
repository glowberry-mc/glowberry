use glowberry_data::property::LIT;
use glowberry_protocol::packets::block::BlockPos;

use super::{Game, Player};
use crate::{
    block::{BlockWorld, flags, is_daylight_detector, measure_daylight},
    block_entity::{
        BlockEntity, BlockEntityData,
        furnace::{Furnace, FurnaceKind},
    },
    container::OpenContainer,
    world::InventoryTick,
};

impl Game {
    pub(super) fn open_furnace(&mut self, index: usize, pos: BlockPos, kind: FurnaceKind) {
        if self
            .world
            .block_entity(pos)
            .and_then(BlockEntity::as_furnace)
            .is_none()
        {
            self.world
                .set_block_entity(pos, BlockEntityData::Furnace(Box::new(Furnace::new(kind))));
        }
        self.close_open_container(index, false);
        let block = self.world.open_inventories.open(pos);
        let Some(furnace) = self
            .world
            .block_entity(pos)
            .and_then(BlockEntity::as_furnace)
        else {
            self.world.open_inventories.close(block);
            return;
        };
        let player = &mut self.players[index];
        player.next_container_id = player.next_container_id % 100 + 1;
        player.open_container = Some(OpenContainer::open_furnace(
            player.next_container_id,
            block,
            furnace,
            &player.inventory,
            &self.world,
            &mut Player::sink(&player.out),
        ));
    }

    pub(super) fn tick_block_entities(&mut self) {
        self.tick_moving_blocks();
        self.tick_shulker_lids();
        let count = self.world.begin_inventory_ticks();
        for index in 0..count {
            let pos = self.world.inventory_ticker(index);
            match self.world.tick_inventory(pos) {
                Some(InventoryTick::Furnace(change)) => {
                    if change.changed {
                        self.world.container_changes.push(pos);
                    }
                    if let Some(lit) = change.lit
                        && let Some(state) = self.world.block(pos).with(LIT, lit)
                    {
                        let mut level =
                            BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                        level.set_block(pos, state, flags::DEFAULT);
                        let effects = std::mem::take(&mut level.effects);
                        self.apply_effects(effects);
                    }
                    self.spawn_block_drop(pos, change.remainder);
                    self.notify_container_changes();
                }
                Some(InventoryTick::Hopper(hopper)) => self.tick_hopper(pos, hopper),
                Some(InventoryTick::Idle) => {}
                None => self.world.skip_inventory_ticker(index),
            }
        }
        self.world.finish_inventory_ticks();
        if self.world.game_time() % 20 == 0 {
            self.look_at_the_sky();
        }
        self.tick_spawners();
        self.notify_container_changes();
    }

    /// Daylight detectors read the sky once a second, all on the same tick.
    fn look_at_the_sky(&mut self) {
        let mut detectors = self.world.take_daylight_detectors();
        if !detectors.is_empty() {
            let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
            detectors.retain(|&pos| {
                let state = level.block(pos);
                let there = is_daylight_detector(state);
                if there {
                    measure_daylight(&mut level, pos, state);
                }
                there
            });
            let effects = std::mem::take(&mut level.effects);
            self.apply_effects(effects);
        }
        self.world.keep_daylight_detectors(detectors);
    }

    pub(super) fn award_furnace_output(&mut self, index: usize, pos: BlockPos) {
        if let Some(furnace) = self
            .world
            .block_entity_mut(pos)
            .and_then(BlockEntity::as_furnace_mut)
        {
            for points in furnace.take_experience(&mut self.rng) {
                self.spawn_experience(self.players[index].position, points);
            }
        }
    }
}
