//! A menu and automation both address the live slots by entity id. Pending
//! loot becomes ordinary contents on the first access, including a break.
use super::*;
use crate::{
    block_entity::transfer::Container,
    container::{BlockEntityStore, OpenContainer, StorageSource},
    inventory::{max_size, same_kind},
    loot,
    world::World,
};
use glowberry_data::property::Direction;
use glowberry_nbt::{Compound, Tag};

impl BlockEntityStore for Cart {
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

impl Cart {
    fn insert(&mut self, stack: &ItemStack) -> i32 {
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
    pub(in crate::game) fn menu_cart(&self, index: usize) -> Option<Slot> {
        let player = &self.players[index];
        let id = player.open_container.as_ref()?.cart_id()?;
        let slot = self.entities.by_id(id)?;
        let cart = self.entities.cart(slot);
        (!cart.removed
            && (0..3)
                .map(|i| (player.position[i] - cart.pos[i]).powi(2))
                .sum::<f64>()
                < 64.)
            .then_some(slot)
    }

    pub(super) fn unpack_cart(&mut self, slot: Slot, luck: f32) {
        let cart = self.entities.cart_mut(slot);
        if cart.kind.storage().is_none() || cart.data().and_then(|n| n.str("LootTable")).is_none() {
            return;
        }
        let Some(Tag::String(table)) = cart.data_mut().remove("LootTable") else {
            return;
        };
        let seed = cart
            .data_mut()
            .remove("LootTableSeed")
            .and_then(|tag| tag.as_long())
            .unwrap_or_default();
        let pos = block_at(cart.pos);
        loot::fill_container(
            &table,
            seed,
            &loot::Breaking {
                state: self.world.block(pos),
                pos,
                tool: &ItemStack::EMPTY,
                breaker: true,
                luck,
                explosion_radius: None,
                block_at: &|at| self.world.block(at),
            },
            &mut self.rng,
            cart.slots_mut(),
        );
    }

    pub(super) fn open_cart(&mut self, index: usize, slot: Slot) {
        self.unpack_cart(slot, self.players[index].effects.luck());
        self.close_open_container(index, false);
        let cart = self.entities.cart(slot);
        let player = &mut self.players[index];
        player.next_container_id = player.next_container_id % 100 + 1;
        player.open_container = Some(OpenContainer::open_storage(
            player.next_container_id,
            cart.kind.storage().expect("container cart"),
            StorageSource::Cart {
                id: cart.id,
                opened_at: block_at(cart.pos),
            },
            None,
            &player.inventory,
            cart,
            &mut Player::sink(&player.out),
        ));
        self.anger_piglins_near_player(index, true);
    }

    pub(in crate::game) fn container_cart(&mut self, at: BlockPos) -> Option<Slot> {
        if !self.entities.has_carts() {
            return None;
        }
        let min = [at.x, at.y, at.z].map(f64::from);
        let area = Aabb {
            min,
            max: min.map(|v| v + 1.),
        };
        let mut carts = SmallVec::<[Slot; 2]>::new();
        self.entities.visit_sections(&area, |s| {
            if s.pool() == CARTS {
                let cart = self.entities.cart(s);
                if cart.kind.storage().is_some()
                    && !cart.removed
                    && intersects(&area, &cart.bounds())
                {
                    carts.push(s);
                }
            }
        });
        let slot = match carts.as_slice() {
            [] => return None,
            [one] => *one,
            _ => carts[self.rng.below(carts.len() as u32) as usize],
        };
        self.unpack_cart(slot, 0.);
        Some(slot)
    }

    pub(in crate::game) fn push_to_cart(&mut self, hopper: Container, at: BlockPos) -> bool {
        let Some(slot) = self.container_cart(at) else {
            return false;
        };
        for &i in hopper.slots(Direction::Up) {
            let stack = hopper.get(&self.world, i);
            if !stack.is_empty() && self.entities.cart_mut(slot).insert(&stack.with_count(1)) == 1 {
                let rest = stack.with_count(stack.count() - 1);
                hopper.set(&mut self.world, i, rest);
                return true;
            }
        }
        false
    }

    pub(in crate::game) fn pull_from_cart(&mut self, hopper: Container, slot: Slot) -> bool {
        let Some(items) = &mut self.entities.cart_mut(slot).items else {
            return false;
        };
        for stack in items.iter_mut() {
            if !stack.is_empty()
                && hopper.insert(&mut self.world, Direction::Up, &stack.with_count(1), None) == 1
            {
                *stack = stack.with_count(stack.count() - 1);
                return true;
            }
        }
        false
    }

    pub(super) fn collect_cart(&mut self, slot: Slot) {
        let cart = self.entities.cart(slot);
        if !cart.enabled
            || cart.items.as_ref().is_some_and(|slots| {
                slots
                    .iter()
                    .all(|s| !s.is_empty() && s.count() >= max_size(s))
            })
        {
            return;
        }
        let [x, y, z] = cart.pos;
        self.unpack_cart(slot, 0.);
        let above = block_at([x, y + 1., z]);
        if let Some(source) = Container::at(&self.world, &self.rules, above) {
            let target = self.entities.cart_mut(slot);
            if let Some(pull) = source.rules.pull_below {
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                pull(&mut level, above, &mut |_, stack| target.insert(stack) == 1);
                let effects = level.effects;
                self.apply_effects(effects);
            } else {
                source.unpack(&mut self.world);
                if pull_one(&mut self.world, source, |_, stack| {
                    target.insert(stack) == 1
                }) {
                    self.notify_container_changes();
                }
            }
            return;
        }
        if let Some(other) = self.container_cart(above)
            && let Some((i, stack)) = self
                .entities
                .cart(other)
                .items
                .as_deref()
                .unwrap_or_default()
                .iter()
                .enumerate()
                .find(|(_, s)| !s.is_empty())
                .map(|(i, s)| (i, s.clone()))
        {
            if self.entities.cart_mut(slot).insert(&stack.with_count(1)) == 1 {
                self.entities.cart_mut(other).slots_mut()[i] = stack.with_count(stack.count() - 1);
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
        let top = Aabb {
            min: [x - 0.5, y + 0.5, z - 0.5],
            max: [x + 0.5, y + 2., z + 0.5],
        };
        for area in [top, bowl] {
            for item in self.entities.items_in(&area) {
                let stack = self.entities.item(item).stack.clone();
                let taken = self.entities.cart_mut(slot).insert(&stack);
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
pub(in crate::game) fn pull_one(
    world: &mut World,
    source: Container,
    mut insert: impl FnMut(&mut World, &ItemStack) -> bool,
) -> bool {
    for &slot in source.slots(Direction::Down) {
        let stack = source.get(world, slot);
        if stack.is_empty() || !source.can_pull(Direction::Down, slot, stack) {
            continue;
        }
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
