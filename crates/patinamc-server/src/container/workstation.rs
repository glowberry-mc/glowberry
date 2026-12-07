use bytes::Bytes;
use patinamc_data::BlockState;
use patinamc_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{OpenContainer, enchanting, player_slot_from, sync_properties};
use crate::{
    experience::Experience,
    inventory::{Inventory, MenuSlots, max_size, move_into, take},
    rng::Rng,
};

pub struct Workstation {
    pub pos: BlockPos,
    pub inputs: [ItemStack; 2],
    properties: [i16; 10],
}

impl Workstation {
    pub fn enchanting(pos: BlockPos) -> Self {
        Self {
            pos,
            inputs: [ItemStack::EMPTY; 2],
            properties: [0; 10],
        }
    }

    pub(super) fn view<'a>(&'a self, inventory: &'a Inventory) -> ReadView<'a> {
        ReadView {
            station: self,
            inventory,
        }
    }
}

impl OpenContainer {
    pub fn update_enchanting(
        &mut self,
        seed: i32,
        block_at: impl Fn(BlockPos) -> BlockState,
        full: bool,
        send: &mut impl FnMut(Bytes),
    ) {
        let super::ContainerKind::Workstation(station) = &mut self.kind else {
            return;
        };
        let offers = enchanting::offers(
            seed,
            enchanting::shelves(station.pos, block_at),
            &station.inputs[0],
        );
        let mut values = [0; 10];
        values[3] = seed as i16;
        for (row, offer) in offers.into_iter().enumerate() {
            values[row] = offer.cost as i16;
            values[row + 4] = offer.clue.map_or(-1, |clue| clue.id as i16);
            values[row + 7] = offer.clue.map_or(-1, |clue| i16::from(clue.level));
        }
        sync_properties(
            self.sync.container_id,
            &mut station.properties,
            values,
            full,
            send,
        );
    }

    pub fn enchant(
        &mut self,
        row: usize,
        seed: &mut i32,
        xp: &mut Experience,
        creative: bool,
        block_at: impl Fn(BlockPos) -> BlockState,
        rng: &mut Rng,
    ) -> Option<BlockPos> {
        let super::ContainerKind::Workstation(station) = &mut self.kind else {
            return None;
        };
        let [item, lapis] = &mut station.inputs;
        let offer = *enchanting::offers(*seed, enchanting::shelves(station.pos, block_at), item)
            .get(row)?;
        let payment = row as i32 + 1;
        if offer.cost <= 0
            || !creative && (xp.level < offer.cost.max(payment) || lapis.count() < payment)
        {
            return None;
        }
        let output = enchanting::apply(*seed, row, offer.cost, item)?;
        *item = output;
        if !creative {
            take(lapis, payment);
        }
        xp.spend_levels(payment);
        *seed = rng.next_u64() as i32;
        Some(station.pos)
    }
}

pub(super) struct ReadView<'a> {
    station: &'a Workstation,
    inventory: &'a Inventory,
}

impl MenuSlots for ReadView<'_> {
    fn len(&self) -> usize {
        38
    }
    fn get(&self, slot: usize) -> &ItemStack {
        self.station
            .inputs
            .get(slot)
            .unwrap_or_else(|| self.inventory.slot(player_slot_from(slot, 2)))
    }
    fn set(&mut self, _: usize, _: ItemStack) {}
    fn get_swap(&self, _: i8) -> Option<&ItemStack> {
        None
    }
    fn set_swap(&mut self, _: i8, _: ItemStack) {}
    fn add_or_throw(&mut self, _: ItemStack) {}
    fn throw(&mut self, _: ItemStack) {}
    fn creative(&self) -> bool {
        false
    }
    fn quick_move_slot(&mut self, _: usize) {}
}

pub(super) struct View<'a> {
    pub station: &'a mut Workstation,
    pub inventory: &'a mut Inventory,
}

fn lapis(stack: &ItemStack) -> bool {
    stack.item().name() == "minecraft:lapis_lazuli"
}

impl MenuSlots for View<'_> {
    fn len(&self) -> usize {
        38
    }
    fn get(&self, slot: usize) -> &ItemStack {
        self.station
            .inputs
            .get(slot)
            .unwrap_or_else(|| self.inventory.slot(player_slot_from(slot, 2)))
    }
    fn set(&mut self, slot: usize, stack: ItemStack) {
        if let Some(input) = self.station.inputs.get_mut(slot) {
            *input = stack;
        } else {
            self.inventory.set_slot(player_slot_from(slot, 2), stack);
        }
    }
    fn accepts(&self, slot: usize, stack: &ItemStack) -> bool {
        slot != 1 || lapis(stack)
    }
    fn limit(&self, slot: usize, stack: &ItemStack) -> i32 {
        if slot == 0 { 1 } else { max_size(stack) }
    }
    fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        self.inventory.get_swap(button)
    }
    fn set_swap(&mut self, button: i8, stack: ItemStack) {
        self.inventory.set_swap(button, stack);
    }
    fn is_same_swap_slot(&self, slot: usize, button: i8) -> bool {
        (0..=8).contains(&button) && slot == 29 + button as usize
    }
    fn add_or_throw(&mut self, stack: ItemStack) {
        self.inventory.add_or_throw(stack);
    }
    fn throw(&mut self, stack: ItemStack) {
        self.inventory.push_thrown(stack);
    }
    fn creative(&self) -> bool {
        self.inventory.creative()
    }
    fn quick_move_slot(&mut self, slot: usize) {
        let mut moving = self.get(slot).clone();
        let (range, reverse) = match slot {
            0 | 1 => (2..38, true),
            _ if lapis(&moving) => (1..2, true),
            _ => (0..1, false),
        };
        move_into(self, &mut moving, range, reverse);
        self.set(slot, moving);
    }
}
