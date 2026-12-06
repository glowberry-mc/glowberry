//! Open container screens (crafting table, and later chests and barrels).
//! Each open container holds its own `MenuSync` and cursor stack and borrows
//! the player's inventory slots for the bottom 36 slots of the screen.

use std::ops::Range;

use bytes::Bytes;
use patinamc_data::StaticRegistry;
use patinamc_protocol::{
    Text, encode,
    item::ItemStack,
    packets::{
        block::BlockPos,
        inventory::{ContainerClick, ContainerClose, OpenScreen},
    },
};

use crate::{
    crafting,
    inventory::{HOTBAR, Inventory, Known, MAIN, MenuSlots, MenuSync, move_into},
};

const CRAFTING_RESULT: usize = 0;
const CRAFTING_GRID: Range<usize> = 1..10;
const CRAFTING_MAIN: Range<usize> = 10..37;
const CRAFTING_HOTBAR: Range<usize> = 37..46;
const CRAFTING_SLOTS: usize = 46;

/// What kind of container a player currently has open.
pub enum ContainerKind {
    CraftingTable {
        pos: BlockPos,
        result: ItemStack,
        grid: [ItemStack; 9],
    },
}

pub struct OpenContainer {
    pub sync: MenuSync<Vec<Known>>,
    pub carried: ItemStack,
    pub kind: ContainerKind,
}

impl OpenContainer {
    pub fn open_crafting_table(
        container_id: i32,
        pos: BlockPos,
        inventory: &Inventory,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        let menu_type = StaticRegistry::get("minecraft:menu")
            .and_then(|r| r.id_of("minecraft:crafting"))
            .expect("vanilla has minecraft:crafting menu") as i32;
        let title = Text::translate("container.crafting", []);
        send(encode(&OpenScreen {
            container_id,
            menu_type,
            title: &title,
        }));
        let mut container = Self {
            sync: MenuSync::new(
                container_id,
                vec![Known::Stack(ItemStack::EMPTY); CRAFTING_SLOTS],
            ),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::CraftingTable {
                pos,
                result: ItemStack::EMPTY,
                grid: std::array::from_fn(|_| ItemStack::EMPTY),
            },
        };
        container.send_all(inventory, send);
        container
    }

    pub fn id(&self) -> i32 {
        self.sync.container_id
    }

    pub fn send_all(&mut self, inventory: &Inventory, send: &mut impl FnMut(Bytes)) {
        match &self.kind {
            ContainerKind::CraftingTable { result, grid, .. } => {
                let view = CraftingReadView {
                    result,
                    grid,
                    inventory,
                };
                self.sync.send_all(&view, &self.carried, send);
            }
        }
    }

    pub fn send_changes(&mut self, inventory: &Inventory, send: &mut impl FnMut(Bytes)) {
        match &self.kind {
            ContainerKind::CraftingTable { result, grid, .. } => {
                let view = CraftingReadView {
                    result,
                    grid,
                    inventory,
                };
                self.sync.send_changes(&view, &self.carried, send);
            }
        }
    }

    pub fn click(
        &mut self,
        inventory: &mut Inventory,
        click: &ContainerClick,
        send: &mut impl FnMut(Bytes),
    ) -> bool {
        match &mut self.kind {
            ContainerKind::CraftingTable { result, grid, .. } => {
                let mut view = CraftingView {
                    result,
                    grid,
                    inventory,
                };
                self.sync
                    .click(&mut view, &mut self.carried, click, send)
            }
        }
    }

    /// Returns cursor and any transient crafting grid items to `inventory` (or
    /// throws what doesn't fit). If `notify` is true, sends `ContainerClose`
    /// to the client.
    pub fn close(
        mut self,
        inventory: &mut Inventory,
        notify: bool,
        send: &mut impl FnMut(Bytes),
    ) {
        let id = self.sync.container_id;
        inventory.add_or_throw(std::mem::take(&mut self.carried));
        match &mut self.kind {
            ContainerKind::CraftingTable { grid, .. } => {
                for stack in grid.iter_mut() {
                    let item = std::mem::take(stack);
                    if !item.is_empty() {
                        inventory.add_or_throw(item);
                    }
                }
            }
        }
        if notify {
            send(encode(&ContainerClose(id)));
        }
    }

    /// Empties cursor and transient grid items for player death drops.
    pub fn take_all_leftovers(mut self) -> Vec<ItemStack> {
        let mut taken = Vec::new();
        let carried = std::mem::take(&mut self.carried);
        if !carried.is_empty() {
            taken.push(carried);
        }
        match &mut self.kind {
            ContainerKind::CraftingTable { grid, .. } => {
                for stack in grid.iter_mut() {
                    let item = std::mem::take(stack);
                    if !item.is_empty() {
                        taken.push(item);
                    }
                }
            }
        }
        taken
    }

    /// Whether the container block is still valid and within reach (8 blocks).
    pub fn still_valid(&self, player_pos: [f64; 3], block_at: impl Fn(BlockPos) -> &'static str) -> bool {
        match &self.kind {
            ContainerKind::CraftingTable { pos, .. } => {
                block_at(*pos) == "minecraft:crafting_table" && within_reach(player_pos, *pos)
            }
        }
    }
}

pub fn within_reach(player_pos: [f64; 3], pos: BlockPos) -> bool {
    let dx = player_pos[0] - (f64::from(pos.x) + 0.5);
    let dy = player_pos[1] - (f64::from(pos.y) + 0.5);
    let dz = player_pos[2] - (f64::from(pos.z) + 0.5);
    dx * dx + dy * dy + dz * dz <= 64.0
}

/// Maps a 36-slot player inventory section starting at `base` to `Inventory`
/// slot indices (9..36 main, 36..45 hotbar).
pub fn player_slot_from(slot: usize, base: usize) -> usize {
    MAIN.start + (slot - base)
}

struct CraftingReadView<'a> {
    result: &'a ItemStack,
    grid: &'a [ItemStack; 9],
    inventory: &'a Inventory,
}

impl MenuSlots for CraftingReadView<'_> {
    fn len(&self) -> usize {
        CRAFTING_SLOTS
    }

    fn get(&self, slot: usize) -> &ItemStack {
        match slot {
            CRAFTING_RESULT => self.result,
            s if CRAFTING_GRID.contains(&s) => &self.grid[s - CRAFTING_GRID.start],
            s => self.inventory.slot(player_slot_from(s, CRAFTING_MAIN.start)),
        }
    }

    fn set(&mut self, _: usize, _: ItemStack) {}
    fn get_swap(&self, _: i8) -> Option<&ItemStack> {
        None
    }
    fn set_swap(&mut self, _: i8, _: ItemStack) {}
    fn add_or_throw(&mut self, _: ItemStack) {}
    fn throw(&mut self, _: ItemStack) {}
    fn creative(&self) -> bool {
        self.inventory.creative()
    }
    fn quick_move_slot(&mut self, _: usize) {}
}

struct CraftingView<'a> {
    result: &'a mut ItemStack,
    grid: &'a mut [ItemStack; 9],
    inventory: &'a mut Inventory,
}

impl MenuSlots for CraftingView<'_> {
    fn len(&self) -> usize {
        CRAFTING_SLOTS
    }

    fn get(&self, slot: usize) -> &ItemStack {
        match slot {
            CRAFTING_RESULT => self.result,
            s if CRAFTING_GRID.contains(&s) => &self.grid[s - CRAFTING_GRID.start],
            s => self.inventory.slot(player_slot_from(s, CRAFTING_MAIN.start)),
        }
    }

    fn set(&mut self, slot: usize, stack: ItemStack) {
        match slot {
            CRAFTING_RESULT => *self.result = stack,
            s if CRAFTING_GRID.contains(&s) => self.grid[s - CRAFTING_GRID.start] = stack,
            s => self
                .inventory
                .set_slot(player_slot_from(s, CRAFTING_MAIN.start), stack),
        }
    }

    fn is_result(&self, slot: usize) -> bool {
        slot == CRAFTING_RESULT
    }

    fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        self.inventory.get_swap(button)
    }

    fn set_swap(&mut self, button: i8, stack: ItemStack) {
        self.inventory.set_swap(button, stack);
    }

    fn is_same_swap_slot(&self, slot: usize, button: i8) -> bool {
        (0..=8).contains(&button) && slot == CRAFTING_HOTBAR.start + button as usize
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

    fn result_quick_move_target(&self) -> Option<Range<usize>> {
        Some(CRAFTING_MAIN.start..CRAFTING_HOTBAR.end)
    }

    fn quick_move_slot(&mut self, slot: usize) {
        let mut moving = self.get(slot).clone();
        if moving.is_empty() {
            return;
        }
        self.set(slot, ItemStack::EMPTY);
        if CRAFTING_GRID.contains(&slot) {
            move_into(self, &mut moving, CRAFTING_MAIN.start..CRAFTING_HOTBAR.end, false);
            self.set(slot, moving);
            self.on_slot_changed(slot);
        } else if CRAFTING_MAIN.contains(&slot) || CRAFTING_HOTBAR.contains(&slot) {
            // Vanilla tries the 3x3 crafting grid first, then swaps main/hotbar.
            let moved = move_into(self, &mut moving, CRAFTING_GRID, false);
            if !moved {
                let target = if CRAFTING_MAIN.contains(&slot) {
                    CRAFTING_HOTBAR
                } else {
                    CRAFTING_MAIN
                };
                move_into(self, &mut moving, target, false);
            }
            self.set(slot, moving);
            if moved {
                self.on_slot_changed(CRAFTING_GRID.start);
            }
        } else {
            self.set(slot, moving);
        }
    }

    fn on_slot_changed(&mut self, slot: usize) {
        if CRAFTING_GRID.contains(&slot) {
            *self.result = crafting::evaluate_grid(3, 3, self.grid);
        }
    }

    fn on_take_result(&mut self) {
        let mut remainders = Vec::new();
        crafting::consume_grid(self.grid, &mut |rem| remainders.push(rem));
        for rem in remainders {
            self.inventory.add_or_throw(rem);
        }
        *self.result = crafting::evaluate_grid(3, 3, self.grid);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use patinamc_data::ItemId;
    use patinamc_protocol::{
        item::HashedStack,
        packets::inventory::{ContainerClick, ContainerInput},
    };

    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    fn hash(stack: &ItemStack) -> HashedStack {
        HashedStack::from_stack(stack).unwrap()
    }

    fn make_click(
        container_id: i32,
        state_id: i32,
        input: ContainerInput,
        slot: i16,
        button: i8,
    ) -> ContainerClick {
        ContainerClick {
            container_id,
            state_id,
            slot,
            button,
            input,
            changed_slots: BTreeMap::new(),
            carried_item: hash(&ItemStack::EMPTY),
        }
    }

    #[test]
    fn crafting_table_shift_click_crafts_all_and_close_returns_grid() {
        let mut inv = Inventory::new();
        inv.set_slot(HOTBAR.start, stack("oak_planks", 8));
        let mut table = OpenContainer::open_crafting_table(
            1,
            BlockPos::new(0, 0, 0),
            &inv,
            &mut |_| {},
        );
        // Place 2 planks vertically in slots 1 and 4 -> 4 sticks per craft.
        // Put 3 in slot 1 and 2 in slot 4 -> should craft 2 times = 8 sticks, leaving 1 plank in slot 1.
        let ContainerKind::CraftingTable { grid, result, .. } = &mut table.kind;
            grid[0] = stack("oak_planks", 3);
            grid[3] = stack("oak_planks", 2);
            *result = crafting::evaluate_grid(3, 3, grid);
        let click = make_click(1, table.sync.state_id, ContainerInput::QuickMove, 0, 0);
        assert!(table.click(&mut inv, &click, &mut |_| {}));

        // 8 sticks placed backwards into the hotbar (slot 44).
        assert_eq!(inv.slot(HOTBAR.end - 1).item().name(), "minecraft:stick");
        assert_eq!(inv.slot(HOTBAR.end - 1).count(), 8);

        // Close returns the leftover 1 plank from slot 1 back into inventory (merges with hotbar slot 0 -> 9).
        table.close(&mut inv, false, &mut |_| {});
        assert_eq!(inv.slot(HOTBAR.start).item().name(), "minecraft:oak_planks");
        assert_eq!(inv.slot(HOTBAR.start).count(), 9);
    }

    #[test]
    fn crafting_table_throw_and_swap_on_result_consume_ingredients() {
        let mut inv = Inventory::new();
        let mut table = OpenContainer::open_crafting_table(
            1,
            BlockPos::new(0, 0, 0),
            &inv,
            &mut |_| {},
        );
        let ContainerKind::CraftingTable { grid, result, .. } = &mut table.kind;
            grid[0] = stack("oak_log", 2);
            *result = crafting::evaluate_grid(3, 3, grid);
        // Swap result with hotbar slot 0 (button 0).
        let swap = make_click(1, table.sync.state_id, ContainerInput::Swap, 0, 0);
        table.click(&mut inv, &swap, &mut |_| {});
        assert_eq!(inv.slot(HOTBAR.start).item().name(), "minecraft:oak_planks");
        assert_eq!(inv.slot(HOTBAR.start).count(), 4);

        // Throw remaining craft with Q (button 0).
        let q = make_click(1, table.sync.state_id, ContainerInput::Throw, 0, 0);
        table.click(&mut inv, &q, &mut |_| {});
        let thrown = inv.take_thrown();
        assert_eq!(thrown.len(), 1);
        assert_eq!(thrown[0].item().name(), "minecraft:oak_planks");
        assert_eq!(thrown[0].count(), 4);
        let ContainerKind::CraftingTable { grid, result, .. } = &table.kind;
        assert!(grid[0].is_empty());
        assert!(result.is_empty());
    }
}
