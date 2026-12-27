//! A menu and automation both address the live slots by entity id. Pending
//! loot becomes ordinary contents on the first access, including a break.
use super::{Game, Player};
use crate::game::tables::{Cast, Stage, Who};
use crate::{
    block::BlockWorld,
    entity::{BOATS, CARTS, Slot, intersects, mob::block_at, riding::Cargo},
};
use crate::{
    block_entity::{StorageKind, transfer::Container},
    container::{BlockEntityStore, OpenContainer, StorageSource},
    inventory::{max_size, same_kind},
    loot,
    world::World,
};
use glowberry_data::Aabb;
use glowberry_data::property::Direction;
use glowberry_nbt::Compound;
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use glowberry_terrain::random::Rng as _;
use smallvec::SmallVec;

impl BlockEntityStore for Cargo {
    fn metadata(&self, _: BlockPos) -> Option<&Compound> {
        self.data()
    }
    fn storage_slot(&self, _: BlockPos, index: usize) -> &ItemStack {
        self.items
            .as_ref()
            .map_or(&ItemStack::EMPTY, |slots| &slots[index])
    }
    fn set_storage_slot(&mut self, _: BlockPos, index: usize, stack: ItemStack) {
        self.slots_mut()[index] = stack;
    }
}

impl Cargo {
    pub(super) fn insert(&mut self, stack: &ItemStack) -> i32 {
        let mut left = stack.count();
        for slot in self.slots_mut() {
            if !slot.is_empty() && !same_kind(slot, stack) {
                continue;
            }
            let count = left.min(max_size(stack) - slot.count());
            if count > 0 {
                *slot = stack.with_count(slot.count() + count);
                left -= count;
            }
            if left == 0 {
                break;
            }
        }
        stack.count() - left
    }
}

impl Game {
    pub(super) fn menu_vehicle(&self, index: usize) -> Option<Slot> {
        let player = &self.players[index];
        let id = player.open_container.as_ref()?.vehicle_id()?;
        let slot = self.entities.by_id(id)?;
        if slot.is_mob() && self.entities.mob(slot).health <= 0. {
            return None;
        }
        let pos = self.entities.identity(slot).2;
        (!self.entities.removed(slot)
            && (0..3)
                .map(|i| (player.position[i] - pos[i]).powi(2))
                .sum::<f64>()
                < 64.)
            .then_some(slot)
    }

    /// Fills the vehicle from its table, and says whether its slots can be
    /// used. One whose table was stopped keeps it for the next try.
    /// `opener` is the index of the player who opens it, if one does.
    #[must_use]
    pub(super) fn unpack_vehicle(&mut self, slot: Slot, opener: Option<usize>) -> bool {
        let gone = self.entities.removed(slot);
        let at = self.entities.identity(slot).2;
        let pos = block_at(at);
        let opener = opener.map(|index| &self.players[index]);
        let cargo = self.entities.cargo_mut(slot);
        if cargo.kind.is_none() {
            return true;
        }
        let pending = cargo.data().and_then(|data| {
            let seed = data.long("LootTableSeed").unwrap_or_default();
            Some((data.str("LootTable")?.to_owned(), seed))
        });
        let Some((table, seed)) = pending else {
            return true;
        };
        let (machine, now) = (opener.is_none(), self.world.game_time());
        if machine && !gone && cargo.retry.holds_back(&table, now) {
            return false;
        }
        let mut sequence = loot::Draw::new(&self.world, &table);
        let breaking = loot::Breaking {
            state: self.world.block(pos),
            pos,
            tool: &ItemStack::EMPTY,
            metadata: None,
            breaker: true,
            luck: opener.map_or(0., Player::luck),
            explosion_radius: None,
            block_at: &|at| self.world.block(at),
            stage: Stage::when(|| {
                let cast = Cast {
                    this: opener.map(Who::Player),
                    players: &self.players,
                    ..Cast::default()
                };
                Stage::new(cast).at(at)
            })
            .map(|stage| (&self.world, stage)),
        };
        let maps = Default::default();
        let slots = cargo.slots_mut();
        let mut filled = loot::fill_container(&table, seed, &breaking, &mut sequence, slots, &maps);
        if filled.is_err() && gone {
            // There is no next try for this one, so it is vanilla's.
            let own = loot::Breaking {
                stage: None,
                ..breaking
            };
            filled = loot::fill_container(&table, seed, &own, &mut sequence, slots, &maps);
        }
        if filled.is_err() {
            if machine {
                cargo.retry.stopped(&table, now);
            }
            return false;
        }
        let data = cargo.data_mut();
        data.remove("LootTable");
        data.remove("LootTableSeed");
        if seed == 0 {
            sequence.commit(&mut self.world, &table);
        }
        true
    }

    pub(super) fn open_vehicle(&mut self, index: usize, slot: Slot) {
        let spectator = self.players[index].game_mode == super::GameMode::Spectator;
        if let Some(table) = self
            .entities
            .cargo(slot)
            .data()
            .and_then(|nbt| nbt.str("LootTable"))
            .map(str::to_owned)
        {
            if spectator {
                self.players[index].refuse_loot();
                return;
            }
            self.trigger(
                index,
                "minecraft:player_generates_container_loot",
                super::advancements::Event {
                    loot: Some(&table),
                    ..Default::default()
                },
            );
        }
        if !self.unpack_vehicle(slot, Some(index)) {
            return;
        }
        self.close_open_container(index, false);
        let (id, _, pos) = self.entities.identity(slot);
        let cargo = self.entities.cargo(slot);
        let player = &mut self.players[index];
        player.next_container_id = player.next_container_id % 100 + 1;
        player.open_container = Some(OpenContainer::open_storage_menu(
            player.next_container_id,
            cargo.kind.expect("container vehicle"),
            (
                StorageSource::Vehicle {
                    id,
                    opened_at: block_at(pos),
                },
                None,
            ),
            super::commands::entity_display_name(self.world.board(), &self.entities, slot),
            &player.inventory,
            cargo,
            &mut Player::sink(&player.out),
        ));
        if cargo.kind == Some(StorageKind::Chest) {
            self.world.caused_event(
                &self.rules,
                glowberry_data::game_event::CONTAINER_OPEN,
                pos,
                false,
                player.cause(),
            );
        }
        if !spectator {
            self.anger_piglins_near_player(index, true);
        }
    }

    pub(super) fn close_vehicle_chest(&mut self, index: usize, id: i32) {
        if let Some(slot) = self.entities.by_id(id)
            && matches!(slot.pool(), BOATS | CARTS)
            && self.entities.cargo(slot).kind == Some(StorageKind::Chest)
        {
            self.world.caused_event(
                &self.rules,
                glowberry_data::game_event::CONTAINER_CLOSE,
                self.entities.identity(slot).2,
                false,
                self.players[index].cause(),
            );
        }
    }

    pub(super) fn container_vehicles(&self, at: BlockPos) -> SmallVec<[Slot; 2]> {
        if !self.entities.has_carts() && !self.entities.has_boats() {
            return SmallVec::new();
        }
        let min = [at.x, at.y, at.z].map(f64::from);
        let area = Aabb {
            min,
            max: min.map(|v| v + 1.),
        };
        let mut vehicles = SmallVec::<[Slot; 2]>::new();
        self.entities.visit_sections(&area, |s| {
            if matches!(s.pool(), CARTS | BOATS)
                && self.entities.cargo(s).kind.is_some()
                && self
                    .entities
                    .bounds(s)
                    .is_some_and(|b| intersects(&area, &b))
            {
                vehicles.push(s);
            }
        });
        vehicles
    }

    pub(super) fn container_vehicle(&mut self, at: BlockPos) -> Option<Slot> {
        let vehicles = self.container_vehicles(at);
        if vehicles.is_empty() {
            return None;
        }
        // Even a single candidate advances the level random before ejection.
        let index = self
            .world
            .block_random
            .next_int_below(vehicles.len() as i32);
        let slot = vehicles[index as usize];
        self.unpack_vehicle(slot, None).then_some(slot)
    }

    pub(super) fn push_to_vehicle(&mut self, hopper: Container, at: BlockPos) -> bool {
        let Some(slot) = self.container_vehicle(at) else {
            return false;
        };
        for &i in hopper.slots(Direction::Up) {
            let stack = hopper.get(&self.world, i);
            if !stack.is_empty() && self.entities.cargo_mut(slot).insert(&stack.with_count(1)) == 1
            {
                let rest = stack.with_count(stack.count() - 1);
                hopper.set(&mut self.world, i, rest);
                return true;
            }
        }
        false
    }

    /// Temporarily detach the inventory so another vehicle can receive the item.
    pub(super) fn pull_from_vehicle(
        &mut self,
        slot: Slot,
        mut insert: impl FnMut(&mut Self, &ItemStack) -> bool,
    ) -> bool {
        let Some(mut items) = self.entities.cargo_mut(slot).items.take() else {
            return false;
        };
        let moved = items.iter_mut().any(|stack| {
            if stack.is_empty() || !insert(self, &stack.with_count(1)) {
                return false;
            }
            *stack = stack.with_count(stack.count() - 1);
            true
        });
        if !moved || items.iter().any(|s| !s.is_empty()) {
            self.entities.cargo_mut(slot).items = Some(items);
        }
        moved
    }

    pub(super) fn collect_cart(&mut self, slot: Slot) {
        let cart = self.entities.cart(slot);
        if !cart.enabled
            || cart.cargo.items.as_ref().is_some_and(|slots| {
                slots
                    .iter()
                    .all(|s| !s.is_empty() && s.count() >= max_size(s))
            })
        {
            return;
        }
        let [x, y, z] = cart.pos;
        if !self.unpack_vehicle(slot, None) {
            return;
        }
        let above = block_at([x, y + 1., z]);
        if let Some(source) = Container::at(&self.world, &self.rules, above) {
            let target = self.entities.cargo_mut(slot);
            if let Some(pull) = source.rules.pull_below {
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                pull(&mut level, above, &mut |_, stack| target.insert(stack) == 1);
                let effects = level.effects;
                self.apply_effects(effects);
            } else {
                let ready = source.unpack(&mut self.world);
                if ready
                    && pull_one(&mut self.world, source, |_, stack| {
                        target.insert(stack) == 1
                    })
                {
                    self.notify_container_changes();
                }
            }
            return;
        }
        if let Some(other) = self.container_vehicle(above) {
            if other != slot {
                self.pull_from_vehicle(other, |game, one| {
                    game.entities.cargo_mut(slot).insert(one) == 1
                });
            }
            return;
        }
        if !self.entities.has_items() {
            return;
        }
        let mut bowl = self.entities.cart(slot).bounds();
        for i in [0, 2] {
            bowl.min[i] -= 0.25;
            bowl.max[i] += 0.25;
        }
        // The upper box gets first choice, even through a solid floor.
        let top = Aabb {
            min: [x - 0.5, y + 11. / 16., z - 0.5],
            max: [x + 0.5, y + 2., z + 0.5],
        };
        for area in [top, bowl] {
            for item in self.entities.items_in(&area) {
                let stack = self.entities.item(item).stack.clone();
                let taken = self.entities.cargo_mut(slot).insert(&stack);
                if taken > 0 {
                    let item = self.entities.item_mut(item);
                    item.stack = stack.with_count(stack.count() - taken);
                    item.removed = item.stack.is_empty();
                    item.sync.stack_changed = !item.removed;
                    if item.removed {
                        return;
                    }
                }
            }
        }
    }
}

/// Pull through the same face, in the same order, into either kind of hopper.
pub(super) fn pull_one(
    world: &mut World,
    source: Container,
    mut insert: impl FnMut(&mut World, &ItemStack) -> bool,
) -> bool {
    let mut slots = source.slots(Direction::Down);
    while let Some((slot, stack)) = source.next_pull(world, &mut slots) {
        let one = stack.with_count(1);
        let rest = stack.with_count(stack.count() - 1);
        if insert(world, &one) {
            source.set(world, slot, rest);
            source.changed(world);
            return true;
        }
    }
    false
}
