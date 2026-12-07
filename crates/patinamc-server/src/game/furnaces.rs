use patinamc_data::property::LIT;
use patinamc_protocol::packets::block::BlockPos;

use super::{Game, Player};
use crate::{
    block::{BlockWorld, flags},
    block_entity::{
        BlockEntity, BlockEntityData,
        furnace::{Furnace, FurnaceKind},
    },
    container::OpenContainer,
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
        let Some(furnace) = self
            .world
            .block_entity(pos)
            .and_then(BlockEntity::as_furnace)
        else {
            return;
        };
        let player = &mut self.players[index];
        player.next_container_id = player.next_container_id % 100 + 1;
        player.open_container = Some(OpenContainer::open_furnace(
            player.next_container_id,
            pos,
            furnace,
            &player.inventory,
            &self.world,
            &mut Player::sink(&player.out),
        ));
    }

    pub(super) fn tick_block_entities(&mut self) {
        self.tick_moving_blocks();
        for (pos, change) in self.world.tick_furnaces() {
            if let Some(lit) = change.lit
                && let Some(state) = self.world.block(pos).with(LIT, lit)
            {
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                level.set_block(pos, state, flags::DEFAULT);
                let effects = std::mem::take(&mut level.effects);
                self.apply_effects(effects);
            }
        }
        self.notify_container_changes();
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
