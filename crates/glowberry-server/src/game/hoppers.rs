use glowberry_data::{BlockState, block, property::Direction, tags};
use glowberry_protocol::packets::block::BlockPos;

use super::Game;
use crate::{
    block::{DirectionExt, relative},
    block_entity::transfer::{Container, HOPPER_DELAY, HopperContents, hopper_facing},
    entity::{Slot, physics::is_full_block},
    world::HopperTick,
};

enum HopperInput {
    Above(BlockState),
    Bowl(Slot),
}

impl Game {
    pub(super) fn tick_hopper(&mut self, pos: BlockPos, hopper: HopperTick) {
        self.move_hopper(
            pos,
            hopper.facing,
            hopper.contents,
            self.world.game_time() as u16,
            HopperInput::Above(hopper.cover),
        );
    }

    /// An item inside the bowl can trigger a hopper during the entity phase.
    pub(super) fn item_inside_hopper(&mut self, item: Slot) {
        if !self.world.has_inventory_tickers() || self.entities.item(item).removed {
            return;
        }
        let bounds = self.entities.item(item).bbox();
        let [x, y, z] = bounds.min.map(|value| value.floor() as i32);
        if bounds.max[1] <= f64::from(y) + 11.0 / 16.0 {
            return;
        }
        for x in x..=bounds.max[0].ceil() as i32 - 1 {
            for z in z..=bounds.max[2].ceil() as i32 - 1 {
                let pos = BlockPos::new(x, y, z);
                let state = self.world.block(pos);
                if state.block() == block::HOPPER.block()
                    && let Some(facing) = hopper_facing(state)
                    && let Some(storage) = self
                        .world
                        .block_entity(pos)
                        .and_then(|entry| entry.as_storage())
                    && !storage.cooldown_running(self.world.hopper_clock(storage))
                {
                    self.move_hopper(
                        pos,
                        facing,
                        HopperContents::read(storage),
                        storage.last_transfer_tick.get(),
                        HopperInput::Bowl(item),
                    );
                    if self.entities.item(item).removed {
                        return;
                    }
                }
            }
        }
    }

    fn move_hopper(
        &mut self,
        pos: BlockPos,
        facing: Direction,
        mut contents: HopperContents,
        last_tick: u16,
        input: HopperInput,
    ) {
        let hopper = Container::hopper(pos);
        if matches!(contents, HopperContents::PendingLoot) {
            if !hopper.unpack(&mut self.world) {
                return;
            }
            let storage = self
                .world
                .block_entity(pos)
                .and_then(|be| be.as_storage())
                .expect("ticking hopper has an inventory");
            contents = HopperContents::read(storage);
        }
        let pushed = !matches!(contents, HopperContents::Empty)
            && self.push_hopper(pos, hopper, facing, last_tick);
        let pulled = (pushed || !matches!(contents, HopperContents::Full))
            && match input {
                HopperInput::Bowl(item) => self.collect_hopper_item(hopper, item),
                HopperInput::Above(cover) => self.pull_hopper(pos, hopper, cover),
            };
        if pushed || pulled {
            if let Some(clock) = self
                .world
                .block_entity(pos)
                .and_then(|entry| entry.as_storage())
                .map(|storage| self.world.hopper_clock(storage))
                && let Some(storage) = self
                    .world
                    .block_entity_mut(pos)
                    .and_then(|be| be.as_storage_mut())
            {
                storage.set_cooldown(clock, HOPPER_DELAY);
            }
            hopper.changed(&mut self.world);
        }
        self.notify_container_changes();
    }

    fn push_hopper(
        &mut self,
        pos: BlockPos,
        hopper: Container,
        facing: Direction,
        last_tick: u16,
    ) -> bool {
        let Some(target) = Container::at(&self.world, &self.rules, relative(pos, facing)) else {
            return self.push_to_vehicle(hopper, relative(pos, facing));
        };
        let face = facing.opposite();
        if !target.unpack(&mut self.world) {
            return false;
        }
        if target.rules.push_one.is_none() && target.full(&self.world, face) {
            return false;
        }
        for &slot in hopper.slots(Direction::Up) {
            let stack = hopper.get(&self.world, slot);
            if stack.is_empty() {
                continue;
            }
            let one = stack.with_count(1);
            let rest = stack.with_count(stack.count() - 1);
            if let Some(push) = target.rules.push_one {
                let mut level = blocks!(self);
                if !push(&mut level, relative(pos, facing), face, &one) {
                    continue;
                }
                let effects = level.effects;
                self.apply_effects(effects);
            } else if target.insert(&mut self.world, face, &one, Some(last_tick)) == 1 {
                target.changed(&mut self.world);
            } else {
                continue;
            }
            hopper.set(&mut self.world, slot, rest);
            self.notify_container_changes();
            return true;
        }
        false
    }

    fn pull_hopper(&mut self, pos: BlockPos, hopper: Container, cover: BlockState) -> bool {
        let above = relative(pos, Direction::Up);
        if let Some(source) = Container::at_state(&self.world, &self.rules, above, cover) {
            // The hopper itself sets its cooldown after a successful pull.
            let mut insert =
                |world: &mut crate::world::World, one: &glowberry_protocol::item::ItemStack| {
                    hopper.insert(world, Direction::Up, one, None) == 1
                };
            if let Some(pull) = source.rules.pull_below {
                let mut level = blocks!(self);
                let success = pull(&mut level, above, &mut insert);
                let effects = level.effects;
                self.apply_effects(effects);
                return success;
            }
            if !source.unpack(&mut self.world) {
                return false;
            }
            return super::vehicle_storage::pull_one(&mut self.world, source, insert);
        }
        if let Some(vehicle) = self.container_vehicle(above) {
            return self.pull_from_vehicle(vehicle, |game, one| {
                hopper.insert(&mut game.world, Direction::Up, one, None) == 1
            });
        }
        if !self.entities.has_items() {
            return false;
        }
        if is_full_block(cover)
            && !tags::block::DOES_NOT_BLOCK_HOPPERS.contains(u32::from(cover.block().0))
        {
            return false;
        }
        for item in self.entities.hopper_items(pos) {
            if self.collect_hopper_item(hopper, item) {
                return true;
            }
        }
        false
    }

    fn collect_hopper_item(&mut self, hopper: Container, item: Slot) -> bool {
        let stack = &self.entities.item(item).stack;
        let count = stack.count();
        let taken = hopper.insert(&mut self.world, Direction::Up, stack, None);
        if taken == 0 {
            return false;
        }
        hopper.changed(&mut self.world);
        let item = self.entities.item_mut(item);
        item.stack = item.stack.with_count(count - taken);
        item.removed = taken == count;
        item.sync.stack_changed |= !item.removed;
        item.removed
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::{ItemId, property::FACING};
    use glowberry_protocol::item::{Component, ComponentType, ItemStack};

    use super::*;
    use crate::{
        block::flags,
        block_entity::{BlockEntityData, StorageBlockEntity, StorageKind, furnace},
        entity::item::{DroppedItem, LIFETIME},
        game::entity_chunks::tests::{TestWorld, load, open_game},
        world::chunk::ChunkPos,
    };

    fn test_game() -> (TestWorld, Game) {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-hopper-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        (dir, game)
    }

    fn place(game: &mut Game, pos: BlockPos, state: BlockState) {
        let mut level = blocks!(game);
        level.set_block(pos, state, flags::DEFAULT);
    }

    fn hopper(facing: Direction) -> BlockState {
        block::HOPPER.with(FACING, facing).unwrap()
    }

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    fn tick(game: &mut Game, count: usize) {
        for _ in 0..count {
            game.world.tick();
            game.tick_block_entities();
        }
    }

    fn drop_item(game: &mut Game, pos: [f64; 3], count: i32, age: i16) -> Slot {
        let id = game.next_entity_id;
        game.next_entity_id += 1;
        let mut item = DroppedItem::new(
            id,
            id as u128,
            pos,
            [0.0; 3],
            stack("stone", count),
            &mut game.rng,
        );
        item.age = age;
        game.entities.add_item(item)
    }

    #[test]
    fn a_distant_teleport_stops_the_old_hopper_before_its_next_turn() {
        let (_dir, mut game) = test_game();
        let home = [4.5, -60., 4.5];
        let _rx = crate::game::entity_chunks::tests::join_probe(&mut game, home);
        let source = BlockPos::new(4, -60, 6);
        let below = relative(source, Direction::Down);
        place(&mut game, below, block::BARREL);
        place(&mut game, source, block::HOPPER);
        let hopper = Container::at(&game.world, &game.rules, source).unwrap();
        assert!(hopper.set(&mut game.world, 0, stack("stone", 2)));
        game.world.finish_inventory_ticks();
        game.tick();
        game.teleport_player(0, [512., -60., 512.], [0.; 2], [false; 5]);
        game.tick();
        assert!(game.world.loaded(ChunkPos::of_block(source)).is_none());
        game.teleport_player(0, home, [0.; 2], [false; 5]);
        let chunk = ChunkPos::of_block(source);
        let mut wait = crate::world::wait::Wait::new("return to the hopper");
        while game.world.chunk(chunk).is_none() {
            wait.on_world(&game.world);
            game.tick();
        }
        let barrel = Container::at(&game.world, &game.rules, below).unwrap();
        for _ in 0..7 {
            assert_eq!(barrel.get(&game.world, 0).count(), 1);
            game.tick();
        }
        assert_eq!(barrel.get(&game.world, 0).count(), 2);
    }

    #[test]
    fn rejected_pull_reads_the_remaining_slots_again() {
        let (_dir, mut game) = test_game();
        let pos = BlockPos::new(4, 0, 4);
        let other = relative(pos, Direction::East);
        let chest = block::CHEST.with(FACING, Direction::North).unwrap();
        place(&mut game, pos, chest.with_str("type", "left").unwrap());
        place(&mut game, other, chest.with_str("type", "right").unwrap());
        game.world.remove_block_entity(other);
        let source = Container::at(&game.world, &game.rules, pos).unwrap();
        assert!(source.set(&mut game.world, 27, stack("stone", 1)));
        let dirt = stack("dirt", 2);
        let moved =
            super::super::vehicle_storage::pull_one(&mut game.world, source, |world, one| {
                if one.item() == dirt.item() {
                    return true;
                }
                assert!(source.set(world, 53, dirt.clone()));
                false
            });
        assert!(moved);
        assert_eq!(source.get(&game.world, 27).count(), 1);
        assert_eq!(source.get(&game.world, 53).count(), 1);
    }

    #[test]
    fn double_chest_feeds_a_shulker_in_slot_order_without_nesting_boxes() {
        let (_dir, mut game) = test_game();
        let hopper = BlockPos::new(4, 0, 4);
        let left = relative(hopper, Direction::Up);
        let right = relative(left, Direction::East);
        let box_pos = relative(hopper, Direction::East);

        {
            let mut level = blocks!(game);
            let chest = block::CHEST.with(FACING, Direction::North).unwrap();
            level.set_block(
                left,
                chest.with_str("type", "left").unwrap(),
                flags::DEFAULT,
            );
            level.set_block(
                right,
                chest.with_str("type", "right").unwrap(),
                flags::DEFAULT,
            );
            level.set_block(box_pos, block::BLUE_SHULKER_BOX, flags::DEFAULT);
            level.set_block(
                hopper,
                block::HOPPER.with(FACING, Direction::East).unwrap(),
                flags::DEFAULT,
            );
        }

        let stone = ItemStack::new(ItemId::from_name("stone").unwrap(), 1, None);
        let larger = stone.with_component(
            ComponentType::from_name("minecraft:max_stack_size").unwrap(),
            Some(Component::Integer(99)),
        );
        let nested = ItemStack::new(ItemId::from_name("red_shulker_box").unwrap(), 1, None);
        let mut storage = StorageBlockEntity::new(StorageKind::Chest);
        storage.items[0] = nested.clone();
        game.world
            .set_block_entity(left, BlockEntityData::Storage(storage));
        let mut storage = StorageBlockEntity::new(StorageKind::Chest);
        storage.items[0] = stone.clone();
        storage.items[1] = larger.clone();
        game.world
            .set_block_entity(right, BlockEntityData::Storage(storage));

        tick(&mut game, 25);
        let target = Container::at(&game.world, &game.rules, box_pos).unwrap();
        assert!(crate::inventory::same_stack(
            target.get(&game.world, 0),
            &stone
        ));
        assert!(crate::inventory::same_stack(
            target.get(&game.world, 1),
            &larger
        ));
        assert!(target.get(&game.world, 2).is_empty());
        assert!(crate::inventory::same_stack(
            Container::hopper(hopper).get(&game.world, 0),
            &nested
        ));
    }

    #[test]
    fn insert_fills_a_partial_stack_then_creates_the_missing_chest_half() {
        let (_dir, mut game) = test_game();
        let left = BlockPos::new(4, 0, 4);
        let right = relative(left, Direction::East);
        let chest = block::CHEST.with(FACING, Direction::North).unwrap();
        place(&mut game, left, chest.with_str("type", "left").unwrap());
        place(&mut game, right, chest.with_str("type", "right").unwrap());
        game.world.remove_block_entity(left);
        let target = Container::at(&game.world, &game.rules, left).unwrap();
        for slot in 0..26 {
            assert!(target.set(&mut game.world, slot, stack("stone", 63)));
        }
        assert!(target.set(&mut game.world, 26, stack("iron_ingot", 63)));
        let iron = stack("iron_ingot", 3);
        assert_eq!(
            target.insert(&mut game.world, Direction::Up, &iron, None),
            3
        );
        assert_eq!(target.get(&game.world, 26).count(), 64);
        assert_eq!(target.get(&game.world, 27).count(), 2);
    }

    #[test]
    fn rejected_insert_rechecks_the_next_slot_in_face_order() {
        use crate::block_entity::transfer::ContainerRules;

        static RULES: ContainerRules = ContainerRules {
            slot_count: 5,
            face_slots: Some(|_| &[3, 1, 0]),
            items: |world, pos| (Container::hopper(pos).rules.items)(world, pos),
            set: |world, pos, slot, item| {
                let hopper = Container::hopper(pos);
                if slot == 3 {
                    assert!(hopper.set(world, 1, stack("stone", 64)));
                    return false;
                }
                hopper.set(world, slot, item)
            },
            ..ContainerRules::OPAQUE
        };
        let (_dir, mut game) = test_game();
        let pos = BlockPos::new(4, 0, 4);
        place(&mut game, pos, hopper(Direction::Down));
        let mut target = Container::hopper(pos);
        target.rules = &RULES;
        let iron = stack("iron_ingot", 1);
        assert_eq!(
            target.insert(&mut game.world, Direction::Up, &iron, None),
            1
        );
        assert_eq!(target.get(&game.world, 1).count(), 64);
        assert_eq!(target.get(&game.world, 0).item(), iron.item());
    }

    #[test]
    fn furnace_sides_accept_fuel_and_pull_result_before_empty_bucket() {
        let (_dir, mut game) = test_game();
        let pos = BlockPos::new(4, 1, 4);
        let below = relative(pos, Direction::Down);
        place(&mut game, pos, block::FURNACE);
        place(&mut game, below, hopper(Direction::Down));
        let target = Container::at(&game.world, &game.rules, pos).unwrap();
        let stone = stack("stone", 1);
        let bucket = stack("bucket", 1);
        let coal = stack("coal", 1);
        let result = stack("iron_ingot", 1);
        assert_eq!(
            target.insert(&mut game.world, Direction::West, &stone, None),
            0
        );
        assert_eq!(
            target.insert(&mut game.world, Direction::Up, &stone, None),
            1
        );
        assert_eq!(target.get(&game.world, furnace::INPUT).item(), stone.item());
        target.set(&mut game.world, furnace::INPUT, ItemStack::EMPTY);
        assert_eq!(
            target.insert(&mut game.world, Direction::West, &bucket, None),
            1
        );
        assert_eq!(
            target.insert(&mut game.world, Direction::West, &bucket, None),
            0
        );
        target.set(&mut game.world, furnace::OUTPUT, result.clone());

        let receiving = Container::hopper(below);
        tick(&mut game, 1);
        assert_eq!(receiving.get(&game.world, 0).item(), result.item());
        assert_eq!(target.get(&game.world, furnace::FUEL).item(), bucket.item());
        tick(&mut game, 8);
        assert_eq!(receiving.get(&game.world, 1).item(), bucket.item());

        assert_eq!(
            target.insert(&mut game.world, Direction::West, &coal, None),
            1
        );
        tick(&mut game, 8);
        assert!(receiving.get(&game.world, 2).is_empty());
        assert_eq!(target.get(&game.world, furnace::FUEL).item(), coal.item());
    }

    #[test]
    fn empty_receiving_hopper_passes_item_on_the_same_tick_in_either_order() {
        let (_dir, mut game) = test_game();
        let mut targets = Vec::new();
        for (z, receiver_first) in [(4, true), (8, false)] {
            let sender = BlockPos::new(4, 0, z);
            let receiver = relative(sender, Direction::East);
            let chest = relative(receiver, Direction::East);
            let order = if receiver_first {
                [receiver, sender]
            } else {
                [sender, receiver]
            };
            for pos in order {
                place(&mut game, pos, hopper(Direction::East));
            }
            place(&mut game, chest, block::CHEST);
            Container::hopper(sender).set(&mut game.world, 0, stack("stone", 1));
            targets.push(Container::at(&game.world, &game.rules, chest).unwrap());
        }
        tick(&mut game, 7);
        assert!(targets.iter().all(|t| t.get(&game.world, 0).is_empty()));
        tick(&mut game, 1);
        assert!(
            targets
                .iter()
                .all(|t| t.get(&game.world, 0).item() == stack("stone", 1).item())
        );
    }

    #[test]
    fn locked_hopper_spends_its_cooldown_before_unlocking() {
        let (_dir, mut game) = test_game();
        let pos = BlockPos::new(4, 0, 4);
        let chest = relative(pos, Direction::East);
        let power = relative(pos, Direction::North);
        place(&mut game, pos, hopper(Direction::East));
        place(&mut game, chest, block::CHEST);
        Container::hopper(pos).set(&mut game.world, 0, stack("stone", 2));
        let target = Container::at(&game.world, &game.rules, chest).unwrap();
        tick(&mut game, 1);
        assert_eq!(target.get(&game.world, 0).count(), 1);
        place(&mut game, power, block::REDSTONE_BLOCK);
        tick(&mut game, 8);
        assert_eq!(target.get(&game.world, 0).count(), 1);
        place(&mut game, power, block::AIR);
        tick(&mut game, 1);
        assert_eq!(target.get(&game.world, 0).count(), 2);
    }

    #[test]
    fn partial_pickup_across_section_edge_updates_the_remaining_stack() {
        let (_dir, mut game) = test_game();
        let pos = BlockPos::new(15, 0, 4);
        place(&mut game, pos, hopper(Direction::Down));
        let hopper = Container::hopper(pos);
        for slot in 0..5 {
            hopper.set(
                &mut game.world,
                slot,
                stack("stone", if slot == 4 { 63 } else { 64 }),
            );
        }
        let item = drop_item(&mut game, [16.05, 1.0, 4.5], 2, 0);
        tick(&mut game, 1);
        assert_eq!(hopper.get(&game.world, 4).count(), 64);
        let remaining = game.entities.item(item);
        assert!(!remaining.removed);
        assert_eq!(remaining.stack.count(), 1);
        assert!(remaining.sync.stack_changed);
    }

    #[test]
    fn unsupported_inventories_cover_hoppers_even_without_a_block_entity() {
        let (_dir, mut game) = test_game();
        for (x, cover) in [
            (3, block::COMPOSTER),
            (5, block::BREWING_STAND),
            (7, block::DECORATED_POT),
            (9, block::OAK_SHELF),
        ] {
            let pos = BlockPos::new(x, 0, 4);
            place(&mut game, pos, hopper(Direction::Down));
            place(&mut game, relative(pos, Direction::Up), cover);
            let item = drop_item(&mut game, [f64::from(x) + 0.5, 1.1, 4.5], 1, 0);
            tick(&mut game, 1);
            assert!(
                !game.entities.item(item).removed,
                "pickup through {cover:?}"
            );
            assert!(Container::hopper(pos).get(&game.world, 0).is_empty());
        }
    }

    #[test]
    fn bowl_collects_items_before_despawn_or_merge() {
        let (_dir, mut game) = test_game();
        let pos = BlockPos::new(4, 0, 4);
        place(&mut game, pos, hopper(Direction::Down));
        let expiring = drop_item(&mut game, [4.5, 0.75, 4.5], 1, LIFETIME - 1);
        game.tick_entities();
        assert!(game.entities.item(expiring).removed);
        assert_eq!(Container::hopper(pos).get(&game.world, 0).count(), 1);

        let pos = BlockPos::new(4, 0, 8);
        place(&mut game, pos, hopper(Direction::Down));
        let merging = drop_item(&mut game, [4.75, 0.75, 8.5], 1, 0);
        let neighbour = drop_item(&mut game, [5.2, 0.75, 8.5], 2, 0);
        game.entities.item_mut(merging).ticks = 39;
        game.tick_entities();
        assert_eq!(Container::hopper(pos).get(&game.world, 0).count(), 1);
        assert_eq!(game.entities.item(neighbour).stack.count(), 2);
    }

    #[test]
    fn ticker_replacement_during_the_phase_keeps_one_entry() {
        let (_dir, mut game) = test_game();
        let first = BlockPos::new(4, 0, 4);
        let second = BlockPos::new(5, 0, 4);
        place(&mut game, first, hopper(Direction::Down));
        assert_eq!(game.world.begin_inventory_ticks(), 1);
        game.world.set_block_entity(
            first,
            BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::Hopper)),
        );
        place(&mut game, second, hopper(Direction::Down));
        place(&mut game, first, block::AIR);
        place(&mut game, first, hopper(Direction::Down));
        assert!(!game.world.inventory_active(0));
        game.world.finish_inventory_ticks();
        assert_eq!(game.world.begin_inventory_ticks(), 2);
        assert_eq!(game.world.inventory_ticker(0), second);
        assert_eq!(game.world.inventory_ticker(1), first);
        game.world.finish_inventory_ticks();
    }
}
