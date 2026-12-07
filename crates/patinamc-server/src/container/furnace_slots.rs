use super::*;

pub(super) struct FurnaceView<'a> {
    pub furnace: &'a mut Furnace,
    pub inventory: &'a mut Inventory,
}

impl MenuSlots for FurnaceView<'_> {
    fn len(&self) -> usize {
        furnace::SLOTS + PLAYER_SLOTS
    }

    fn get(&self, slot: usize) -> &ItemStack {
        if slot < furnace::SLOTS {
            &self.furnace.items[slot]
        } else {
            self.inventory.slot(player_slot_from(slot, furnace::SLOTS))
        }
    }

    fn set(&mut self, slot: usize, stack: ItemStack) {
        if slot < furnace::SLOTS {
            self.furnace.set_slot(slot, stack);
        } else {
            self.inventory
                .set_slot(player_slot_from(slot, furnace::SLOTS), stack);
        }
    }

    fn accepts(&self, slot: usize, stack: &ItemStack) -> bool {
        match slot {
            furnace::OUTPUT => false,
            furnace::FUEL => {
                self.furnace.kind.is_fuel(stack) || stack.item().name() == "minecraft:bucket"
            }
            _ => true,
        }
    }

    fn limit(&self, slot: usize, stack: &ItemStack) -> i32 {
        if slot == furnace::FUEL && stack.item().name() == "minecraft:bucket" {
            1
        } else {
            i32::from(stack.max_stack_size())
        }
    }

    fn can_gather(&self, slot: usize) -> bool {
        slot != furnace::OUTPUT
    }

    fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        self.inventory.get_swap(button)
    }

    fn set_swap(&mut self, button: i8, stack: ItemStack) {
        self.inventory.set_swap(button, stack);
    }

    fn is_same_swap_slot(&self, slot: usize, button: i8) -> bool {
        (0..=8).contains(&button) && slot == FURNACE_HOTBAR.start + button as usize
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
        let mut stack = self.get(slot).clone();
        let target = match slot {
            0..=furnace::OUTPUT => furnace::SLOTS..self.len(),
            _ if self.furnace.kind.recipe(stack.item()).is_some() => furnace::INPUT..furnace::FUEL,
            _ if self.furnace.kind.is_fuel(&stack) => furnace::FUEL..furnace::OUTPUT,
            _ if FURNACE_MAIN.contains(&slot) => FURNACE_HOTBAR,
            _ => FURNACE_MAIN,
        };
        let count = stack.count();
        move_into(self, &mut stack, target, slot == furnace::OUTPUT);
        if stack.count() != count {
            self.set(slot, stack);
        }
    }
}
