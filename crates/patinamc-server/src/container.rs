//! Open container screens (crafting table, chests, double chests and barrels).
//! Each open container holds its own `MenuSync` and cursor stack and borrows
//! the player's inventory slots for the bottom 36 slots of the screen.

use std::ops::Range;

use bytes::Bytes;
use patinamc_data::{
    Aabb, BlockState, StaticRegistry,
};
use patinamc_protocol::{
    Text, encode,
    item::ItemStack,
    packets::{
        block::BlockPos,
        inventory::{ContainerClick, ContainerClose, OpenScreen},
    },
};

use crate::{
    block::{DirectionExt, relative},
    block_entity::{STORAGE_SLOTS, StorageKind},
    crafting,
    inventory::{Inventory, Known, MAIN, MenuSlots, MenuSync, move_into},
    world::World,
};

const CRAFTING_RESULT: usize = 0;
const CRAFTING_GRID: Range<usize> = 1..10;
const CRAFTING_MAIN: Range<usize> = 10..37;
const CRAFTING_HOTBAR: Range<usize> = 37..46;
const CRAFTING_SLOTS: usize = 46;

const PLAYER_SLOTS: usize = 36;

/// Read/write access to storage block entities, implemented by `World` and by
/// in-memory maps in unit tests.
pub trait BlockEntityStore {
    fn storage_slot(&self, pos: BlockPos, index: usize) -> &ItemStack;
    fn set_storage_slot(&mut self, pos: BlockPos, index: usize, stack: ItemStack);
}

impl BlockEntityStore for World {
    fn storage_slot(&self, pos: BlockPos, index: usize) -> &ItemStack {
        self.block_entity(pos)
            .and_then(|be| be.as_storage())
            .and_then(|s| s.items.get(index))
            .unwrap_or(&ItemStack::EMPTY)
    }

    fn set_storage_slot(&mut self, pos: BlockPos, index: usize, stack: ItemStack) {
        if let Some(storage) = self
            .block_entity_mut(pos)
            .and_then(|be| be.as_storage_mut())
            && index < STORAGE_SLOTS
        {
            storage.items[index] = stack;
        }
    }
}

/// What kind of container a player currently has open.
pub enum ContainerKind {
    CraftingTable {
        pos: BlockPos,
        result: ItemStack,
        grid: [ItemStack; 9],
    },
    Storage {
        kind: StorageKind,
        primary: BlockPos,
        /// The `LEFT` half (slots 27..54) of a double chest, if paired.
        secondary: Option<BlockPos>,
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
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        let menu_type = menu_type_id("minecraft:crafting");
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
        container.send_all(inventory, store, send);
        container
    }

    pub fn open_storage(
        container_id: i32,
        kind: StorageKind,
        primary: BlockPos,
        secondary: Option<BlockPos>,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        let (menu_name, title_key, storage_slots) = match (kind, secondary.is_some()) {
            (StorageKind::Barrel, _) => {
                ("minecraft:generic_9x3", "container.barrel", STORAGE_SLOTS)
            }
            (_, true) => (
                "minecraft:generic_9x6",
                "container.chestDouble",
                STORAGE_SLOTS * 2,
            ),
            (_, false) => ("minecraft:generic_9x3", "container.chest", STORAGE_SLOTS),
        };
        let menu_type = menu_type_id(menu_name);
        let title = Text::translate(title_key, []);
        send(encode(&OpenScreen {
            container_id,
            menu_type,
            title: &title,
        }));
        let total = storage_slots + PLAYER_SLOTS;
        let mut container = Self {
            sync: MenuSync::new(container_id, vec![Known::Stack(ItemStack::EMPTY); total]),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::Storage {
                kind,
                primary,
                secondary,
            },
        };
        container.send_all(inventory, store, send);
        container
    }

    pub fn id(&self) -> i32 {
        self.sync.container_id
    }

    /// If this open container is a chest, trapped chest or barrel, returns its
    /// kind and block position(s) for viewer-count tracking.
    pub fn storage_info(&self) -> Option<(StorageKind, BlockPos, Option<BlockPos>)> {
        match self.kind {
            ContainerKind::Storage {
                kind,
                primary,
                secondary,
            } => Some((kind, primary, secondary)),
            ContainerKind::CraftingTable { .. } => None,
        }
    }

    pub fn send_all(
        &mut self,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) {
        match &self.kind {
            ContainerKind::CraftingTable { result, grid, .. } => {
                let view = CraftingReadView {
                    result,
                    grid,
                    inventory,
                };
                self.sync.send_all(&view, &self.carried, send);
            }
            ContainerKind::Storage {
                primary, secondary, ..
            } => {
                let view = StorageReadView {
                    primary: *primary,
                    secondary: *secondary,
                    store,
                    inventory,
                };
                self.sync.send_all(&view, &self.carried, send);
            }
        }
    }

    pub fn send_changes(
        &mut self,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) {
        match &self.kind {
            ContainerKind::CraftingTable { result, grid, .. } => {
                let view = CraftingReadView {
                    result,
                    grid,
                    inventory,
                };
                self.sync.send_changes(&view, &self.carried, send);
            }
            ContainerKind::Storage {
                primary, secondary, ..
            } => {
                let view = StorageReadView {
                    primary: *primary,
                    secondary: *secondary,
                    store,
                    inventory,
                };
                self.sync.send_changes(&view, &self.carried, send);
            }
        }
    }

    pub fn click(
        &mut self,
        inventory: &mut Inventory,
        store: &mut impl BlockEntityStore,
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
                self.sync.click(&mut view, &mut self.carried, click, send)
            }
            ContainerKind::Storage {
                primary, secondary, ..
            } => {
                let mut view = StorageView {
                    primary: *primary,
                    secondary: *secondary,
                    store,
                    inventory,
                };
                self.sync.click(&mut view, &mut self.carried, click, send)
            }
        }
    }

    /// Returns cursor and any transient crafting grid items to `inventory` (or
    /// throws what doesn't fit). If `notify` is true, sends `ContainerClose`
    /// to the client.
    pub fn close(mut self, inventory: &mut Inventory, notify: bool, send: &mut impl FnMut(Bytes)) {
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
            ContainerKind::Storage { .. } => {}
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
            ContainerKind::Storage { .. } => {}
        }
        taken
    }

    /// Whether the container block(s) are still valid and within reach (8 blocks).
    pub fn still_valid(
        &self,
        player_pos: [f64; 3],
        block_at: impl Fn(BlockPos) -> BlockState,
    ) -> bool {
        match &self.kind {
            ContainerKind::CraftingTable { pos, .. } => {
                block_at(*pos).block().name() == "minecraft:crafting_table"
                    && within_reach(player_pos, *pos)
            }
            ContainerKind::Storage {
                kind,
                primary,
                secondary,
            } => {
                let first = block_at(*primary);
                if first.block().name() != kind.id() || !within_reach(player_pos, *primary) {
                    return false;
                }
                if let Some(sec) = secondary {
                    let second = block_at(*sec);
                    second.block().name() == kind.id()
                        && within_reach(player_pos, *sec)
                        && first.get(FACING) == second.get(FACING)
                } else {
                    true
                }
            }
        }
    }
}

fn menu_type_id(name: &str) -> i32 {
    StaticRegistry::get("minecraft:menu")
        .and_then(|r| r.id_of(name))
        .unwrap_or_else(|| panic!("vanilla has {name} menu")) as i32
}

pub fn resolve_chest_pair(
    pos: BlockPos,
    block_at: impl Fn(BlockPos) -> BlockState,
) -> (BlockPos, Option<BlockPos>) {
    let state = block_at(pos);
    let Some(facing) = state.get(FACING) else {
        return (pos, None);
    };
        let other = block_at(partner_pos);
        other.block() == state.block()
            && other.get(FACING) == Some(facing)
            && other.get(CHEST_TYPE) == Some(expected_type)
    };
    match state.get(CHEST_TYPE) {
            let left_pos = relative(pos, facing.counter_clockwise());
                (pos, Some(left_pos))
            } else {
                (pos, None)
            }
        }
            let right_pos = relative(pos, facing.clockwise());
                (right_pos, Some(pos))
            } else {
                (pos, None)
            }
        }
        _ => (pos, None),
    }
}

/// Whether `above` (the block directly on top of a chest) prevents it from
/// opening: full solid occluding blocks block chests, whereas air, glass,
/// slabs, stairs, leaves and other chests do not.
pub fn is_chest_blocked_by(above: BlockState) -> bool {
    let data = above.data();
        && !data.is_leaves()
        && data.collision.boxes()
            == [Aabb {
                min: [0.0, 0.0, 0.0],
                max: [1.0, 1.0, 1.0],
            }]
}

/// Sound origin for a single or double chest, or the front face of a barrel.
pub fn container_sound_pos(
    kind: StorageKind,
    primary: BlockPos,
    secondary: Option<BlockPos>,
    state: BlockState,
) -> [f64; 3] {
    if kind == StorageKind::Barrel {
        let [dx, dy, dz] = state.get(FACING).unwrap_or(Direction::Up).step();
        return [
            f64::from(primary.x) + 0.5 + f64::from(dx) * 0.5,
            f64::from(primary.y) + 0.5 + f64::from(dy) * 0.5,
            f64::from(primary.z) + 0.5 + f64::from(dz) * 0.5,
        ];
    }
    if let Some(sec) = secondary {
        [
            (f64::from(primary.x) + f64::from(sec.x)) * 0.5 + 0.5,
            f64::from(primary.y) + 0.5,
            (f64::from(primary.z) + f64::from(sec.z)) * 0.5 + 0.5,
        ]
    } else {
        [
            f64::from(primary.x) + 0.5,
            f64::from(primary.y) + 0.5,
            f64::from(primary.z) + 0.5,
        ]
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
            s => self
                .inventory
                .slot(player_slot_from(s, CRAFTING_MAIN.start)),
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
            s => self
                .inventory
                .slot(player_slot_from(s, CRAFTING_MAIN.start)),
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
            move_into(
                self,
                &mut moving,
                CRAFTING_MAIN.start..CRAFTING_HOTBAR.end,
                false,
            );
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

struct StorageReadView<'a, S: BlockEntityStore> {
    primary: BlockPos,
    secondary: Option<BlockPos>,
    store: &'a S,
    inventory: &'a Inventory,
}

impl<S: BlockEntityStore> StorageReadView<'_, S> {
    fn container_slots(&self) -> usize {
        if self.secondary.is_some() {
            STORAGE_SLOTS * 2
        } else {
            STORAGE_SLOTS
        }
    }
}

impl<S: BlockEntityStore> MenuSlots for StorageReadView<'_, S> {
    fn len(&self) -> usize {
        self.container_slots() + PLAYER_SLOTS
    }

    fn get(&self, slot: usize) -> &ItemStack {
        let n = self.container_slots();
        if slot < STORAGE_SLOTS {
            self.store.storage_slot(self.primary, slot)
        } else if slot < n {
            let sec = self.secondary.expect("double chest has secondary");
            self.store.storage_slot(sec, slot - STORAGE_SLOTS)
        } else {
            self.inventory.slot(player_slot_from(slot, n))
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

struct StorageView<'a, S: BlockEntityStore> {
    primary: BlockPos,
    secondary: Option<BlockPos>,
    store: &'a mut S,
    inventory: &'a mut Inventory,
}

impl<S: BlockEntityStore> StorageView<'_, S> {
    fn container_slots(&self) -> usize {
        if self.secondary.is_some() {
            STORAGE_SLOTS * 2
        } else {
            STORAGE_SLOTS
        }
    }
}

impl<S: BlockEntityStore> MenuSlots for StorageView<'_, S> {
    fn len(&self) -> usize {
        self.container_slots() + PLAYER_SLOTS
    }

    fn get(&self, slot: usize) -> &ItemStack {
        let n = self.container_slots();
        if slot < STORAGE_SLOTS {
            self.store.storage_slot(self.primary, slot)
        } else if slot < n {
            let sec = self.secondary.expect("double chest has secondary");
            self.store.storage_slot(sec, slot - STORAGE_SLOTS)
        } else {
            self.inventory.slot(player_slot_from(slot, n))
        }
    }

    fn set(&mut self, slot: usize, stack: ItemStack) {
        let n = self.container_slots();
        if slot < STORAGE_SLOTS {
            self.store.set_storage_slot(self.primary, slot, stack);
        } else if slot < n {
            let sec = self.secondary.expect("double chest has secondary");
            self.store
                .set_storage_slot(sec, slot - STORAGE_SLOTS, stack);
        } else {
            self.inventory.set_slot(player_slot_from(slot, n), stack);
        }
    }

    fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        self.inventory.get_swap(button)
    }

    fn set_swap(&mut self, button: i8, stack: ItemStack) {
        self.inventory.set_swap(button, stack);
    }

    fn is_same_swap_slot(&self, slot: usize, button: i8) -> bool {
        let hotbar_start = self.container_slots() + 27;
        (0..=8).contains(&button) && slot == hotbar_start + button as usize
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
        let n = self.container_slots();
        let mut moving = self.get(slot).clone();
        if moving.is_empty() {
            return;
        }
        self.set(slot, ItemStack::EMPTY);
        if slot < n {
            // Chest -> player inventory fills backwards (hotbar right-to-left, then main).
            move_into(self, &mut moving, n..n + PLAYER_SLOTS, true);
        } else {
            // Player inventory -> chest fills forwards from slot 0.
            move_into(self, &mut moving, 0..n, false);
        }
        self.set(slot, moving);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use patinamc_data::{BlockId, ItemId, block, packets::play::clientbound};
    use patinamc_protocol::{
        item::HashedStack,
        packets::inventory::{ContainerClick, ContainerInput},
    };

    use super::*;
    use crate::{block_entity::StorageBlockEntity, inventory::HOTBAR};

    #[derive(Default)]
    struct TestStore(HashMap<BlockPos, StorageBlockEntity>);

    impl BlockEntityStore for TestStore {
        fn storage_slot(&self, pos: BlockPos, index: usize) -> &ItemStack {
            self.0
                .get(&pos)
                .and_then(|s| s.items.get(index))
                .unwrap_or(&ItemStack::EMPTY)
        }

        fn set_storage_slot(&mut self, pos: BlockPos, index: usize, stack: ItemStack) {
            if let Some(s) = self.0.get_mut(&pos) {
                s.items[index] = stack;
            }
        }
    }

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
        let store = TestStore::default();
        inv.set_slot(HOTBAR.start, stack("oak_planks", 8));
        let mut table = OpenContainer::open_crafting_table(
            1,
            BlockPos::new(0, 0, 0),
            &inv,
            &store,
            &mut |_| {},
        );
        let mut store = store;
        if let ContainerKind::CraftingTable { grid, result, .. } = &mut table.kind {
            grid[0] = stack("oak_planks", 3);
            grid[3] = stack("oak_planks", 2);
            *result = crafting::evaluate_grid(3, 3, grid);
        }
        let click = make_click(1, table.sync.state_id, ContainerInput::QuickMove, 0, 0);
        assert!(table.click(&mut inv, &mut store, &click, &mut |_| {}));

        assert_eq!(inv.slot(HOTBAR.end - 1).item().name(), "minecraft:stick");
        assert_eq!(inv.slot(HOTBAR.end - 1).count(), 8);

        table.close(&mut inv, false, &mut |_| {});
        assert_eq!(inv.slot(HOTBAR.start).item().name(), "minecraft:oak_planks");
        assert_eq!(inv.slot(HOTBAR.start).count(), 9);
    }

    #[test]
    fn crafting_table_throw_and_swap_on_result_consume_ingredients() {
        let mut inv = Inventory::new();
        let mut store = TestStore::default();
        let mut table = OpenContainer::open_crafting_table(
            1,
            BlockPos::new(0, 0, 0),
            &inv,
            &store,
            &mut |_| {},
        );
        if let ContainerKind::CraftingTable { grid, result, .. } = &mut table.kind {
            grid[0] = stack("oak_log", 2);
            *result = crafting::evaluate_grid(3, 3, grid);
        }
        let swap = make_click(1, table.sync.state_id, ContainerInput::Swap, 0, 0);
        table.click(&mut inv, &mut store, &swap, &mut |_| {});
        assert_eq!(inv.slot(HOTBAR.start).item().name(), "minecraft:oak_planks");
        assert_eq!(inv.slot(HOTBAR.start).count(), 4);

        let q = make_click(1, table.sync.state_id, ContainerInput::Throw, 0, 0);
        table.click(&mut inv, &mut store, &q, &mut |_| {});
        let thrown = inv.take_thrown();
        assert_eq!(thrown.len(), 1);
        assert_eq!(thrown[0].item().name(), "minecraft:oak_planks");
        assert_eq!(thrown[0].count(), 4);
        if let ContainerKind::CraftingTable { grid, result, .. } = &table.kind {
            assert!(grid[0].is_empty());
            assert!(result.is_empty());
        }
    }

    #[test]
    fn chest_shift_click_order_and_shared_live_updates() {
        let pos = BlockPos::new(2, 64, 3);
        let mut store = TestStore::default();
        store
            .0
            .insert(pos, StorageBlockEntity::new(StorageKind::Chest));

        let mut alice_inv = Inventory::new();
        alice_inv.set_slot(HOTBAR.start, stack("diamond", 10));
        let mut bob_inv = Inventory::new();

        let mut alice = OpenContainer::open_storage(
            1,
            StorageKind::Chest,
            pos,
            None,
            &alice_inv,
            &store,
            &mut |_| {},
        );
        let mut bob = OpenContainer::open_storage(
            2,
            StorageKind::Chest,
            pos,
            None,
            &bob_inv,
            &store,
            &mut |_| {},
        );

        // Alice shift-clicks hotbar slot 0 (menu slot 54) -> goes to chest slot 0.
        let put = make_click(1, alice.sync.state_id, ContainerInput::QuickMove, 54, 0);
        alice.click(&mut alice_inv, &mut store, &put, &mut |_| {});
        assert_eq!(
            store.storage_slot(pos, 0).item().name(),
            "minecraft:diamond"
        );
        assert_eq!(store.storage_slot(pos, 0).count(), 10);

        // Bob's next tick sync sends ContainerSetSlot for slot 0!
        let mut bob_packets = Vec::new();
        bob.send_changes(&bob_inv, &store, &mut |b| bob_packets.push(i32::from(b[0])));
        assert_eq!(bob_packets, [clientbound::CONTAINER_SET_SLOT]);

        // Bob shift-clicks chest slot 0 -> moves backwards into Bob's last hotbar slot (44).
        let take_out = make_click(2, bob.sync.state_id, ContainerInput::QuickMove, 0, 0);
        bob.click(&mut bob_inv, &mut store, &take_out, &mut |_| {});
        assert!(store.storage_slot(pos, 0).is_empty());
        assert_eq!(
            bob_inv.slot(HOTBAR.end - 1).item().name(),
            "minecraft:diamond"
        );
        assert_eq!(bob_inv.slot(HOTBAR.end - 1).count(), 10);
    }

    #[test]
    fn double_chest_puts_right_half_first_and_blocked_check_matches_vanilla() {
        let right = BlockPos::new(0, 64, 0);
        let left = BlockPos::new(1, 64, 0);
        let chest_id = BlockId::from_name("chest").unwrap();
        let right_state = chest_id
            .default_state()
            .with(FACING, Direction::South)
            .unwrap()
            .unwrap();
        let left_state = chest_id
            .default_state()
            .with(FACING, Direction::South)
            .unwrap()
            .unwrap();
        let world_block = |p: BlockPos| {
            if p == right {
                right_state
            } else if p == left {
                left_state
            } else {
                block::AIR
            }
        };
        // Clicking either half resolves to (right, Some(left)).
        assert_eq!(resolve_chest_pair(right, world_block), (right, Some(left)));
        assert_eq!(resolve_chest_pair(left, world_block), (right, Some(left)));

        // Solid stone blocks a chest; air, glass and another chest do not.
        assert!(is_chest_blocked_by(block::STONE));
        assert!(!is_chest_blocked_by(block::AIR));
        assert!(!is_chest_blocked_by(block::GLASS));
        assert!(!is_chest_blocked_by(chest_id.default_state()));
    }
}
