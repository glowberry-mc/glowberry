use glowberry_data::property::LIT;
use glowberry_protocol::packets::{block::BlockPos, play::VibrationTarget};

use super::{Game, Player};
use crate::{
    block::flags,
    block_entity::{
        BlockEntity, BlockEntityData, StorageItems, brewing,
        furnace::{Furnace, FurnaceKind},
    },
    container::OpenContainer,
    world::{InventoryTick, chunk::ChunkPos},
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
        self.tick_bells();
        self.tick_moving_blocks();
        self.tick_shulker_lids();
        self.world.sweep_solid_bodies();
        let count = self.world.begin_inventory_ticks();
        for index in 0..count {
            if !self.world.inventory_active(index) {
                continue;
            }
            let pos = self.world.inventory_ticker(index);
            match self.world.tick_inventory(pos, &mut self.rng) {
                Some(InventoryTick::Furnace(change)) => {
                    if change.changed {
                        self.world.container_changes.push(pos);
                    }
                    if let Some(lit) = change.lit
                        && let Some(state) = self.world.block(pos).with(LIT, lit)
                    {
                        let mut level = blocks!(self);
                        level.set_block(pos, state, flags::DEFAULT);
                        let effects = std::mem::take(&mut level.effects);
                        self.apply_effects(effects);
                    }
                    self.spawn_block_drop(pos, change.remainder);
                    self.notify_container_changes();
                }
                Some(tick @ (InventoryTick::SongEnded | InventoryTick::Playlist)) => {
                    let mut level = blocks!(self);
                    let ended = matches!(tick, InventoryTick::SongEnded);
                    if ended {
                        crate::block::display::stop(&mut level, pos);
                    }
                    crate::block::display::advance(&mut level, pos);
                    if !level
                        .world()
                        .and_then(|world| crate::block::display::read(world, pos))
                        .is_some_and(|d| d.playing())
                    {
                        level.world_mut().unwrap().sleep_inventory(index);
                    }
                    if ended {
                        level.notify_neighbours(pos, glowberry_data::block::JUKEBOX.block());
                    }
                    let effects = level.effects;
                    self.apply_effects(effects);
                }
                Some(InventoryTick::Campfire(drops)) => {
                    if drops.iter().any(|stack| !stack.is_empty()) {
                        self.changes.record(pos, true);
                        for stack in drops {
                            // Each dish done is heard for itself.
                            if !stack.is_empty() {
                                let mut level = blocks!(self);
                                let state = level.block(pos);
                                level.emit_game_event(
                                    pos,
                                    glowberry_data::game_event::BLOCK_CHANGE,
                                    state,
                                );
                            }
                            self.spawn_block_drop(pos, stack);
                        }
                    }
                }
                Some(InventoryTick::Brewing) => self.tick_stand(pos),
                Some(InventoryTick::Hopper(hopper)) => self.tick_hopper(pos, hopper),
                Some(InventoryTick::Beacon(tick)) => self.tick_beacon(pos, tick),
                Some(InventoryTick::Conduit(tick)) => self.tick_conduit(pos, tick),
                Some(InventoryTick::Sensor) => {
                    let view = super::Present {
                        entities: &self.entities,
                        players: &self.players,
                    };
                    let listened =
                        self.world
                            .tick_sensor(index, pos, &self.rules, &mut self.changes, view);
                    if let Some((from, ticks)) = listened.shown {
                        self.show_vibration(from, ticks, VibrationTarget::Block(pos));
                    }
                    self.apply_effects(listened.effects);
                    if let Some(cause) = listened.shriek {
                        self.hear_shrieker(pos, cause);
                    }
                }
                Some(InventoryTick::Gateway) => self.announce_gateway(pos),
                Some(InventoryTick::Sculk) => self.spread_sculk(index, pos),
                Some(InventoryTick::Hive) => self.tick_hive(pos),
                Some(InventoryTick::Beat) => {
                    if self.world.post_event(
                        &self.rules,
                        glowberry_data::game_event::JUKEBOX_PLAY,
                        crate::world::vibrations::centre(pos),
                        false,
                        None,
                    ) {
                        self.start_dancing(pos);
                    }
                }
                Some(InventoryTick::Idle) => {}
                Some(InventoryTick::CraftEnded) => {
                    self.world.sleep_inventory(index);
                    if let Some(state) = self
                        .world
                        .block(pos)
                        .with(glowberry_data::property::CRAFTING, false)
                    {
                        let mut level = blocks!(self);
                        level.set_block(pos, state, flags::DEFAULT);
                        let effects = level.effects;
                        self.apply_effects(effects);
                    }
                }
                None => self.world.skip_inventory_ticker(index),
            }
        }
        self.world.finish_inventory_ticks();
        if self.world.game_time() % 20 == 0 {
            self.look_at_the_sky();
        }
        self.tick_springs();
        self.tick_hearts();
        self.tick_spawners();
        self.notify_container_changes();
    }

    fn tick_stand(&mut self, pos: BlockPos) {
        let Some(stand) = self
            .world
            .block_entity(pos)
            .and_then(BlockEntity::as_storage)
        else {
            return;
        };
        let StorageItems::Stand { slots, progress } = &*stand.items else {
            return;
        };
        let state = self.world.block(pos);
        let bottles = brewing::bottle_state(state, slots);
        let change = if progress.active(slots) {
            let storage = self
                .world
                .block_entity_mut(pos)
                .unwrap()
                .as_storage_mut()
                .unwrap();
            let StorageItems::Stand { slots, progress } = &mut *storage.items else {
                unreachable!()
            };
            progress.tick(slots)
        } else {
            brewing::Tick::default()
        };
        if change.finished || bottles != state {
            let mut level = blocks!(self);
            if change.finished {
                level.level_event(None, 1035, pos, 0);
            }
            if bottles != state {
                level.set_block(pos, bottles, flags::SEND);
            }
            let effects = level.effects;
            self.apply_effects(effects);
            self.spawn_block_drop(pos, change.drop);
        }
        if change.changed {
            self.world.container_changes.push(pos);
            self.notify_container_changes();
        }
    }

    /// Daylight detectors read the sky once a second, all on the same tick.
    fn look_at_the_sky(&mut self) {
        let mut detectors = self.world.take_daylight_detectors();
        let waiting: Vec<_> = detectors
            .extract_if(.., |pos| self.world.forced.still(ChunkPos::of_block(*pos)))
            .collect();
        if !detectors.is_empty() {
            let mut level = blocks!(self);
            level.update_daylight(&mut detectors);
            let effects = std::mem::take(&mut level.effects);
            self.apply_effects(effects);
        }
        detectors.extend(waiting);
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
