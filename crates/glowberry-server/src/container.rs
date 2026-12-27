//! Open crafting, furnace and storage screens.
//! Each open container holds its own `MenuSync` and cursor stack and borrows
//! the player's inventory slots for the bottom 36 slots of the screen.

use std::ops::Range;

use bytes::Bytes;
use glowberry_data::{
    BlockState, StaticRegistry,
    property::{CHEST_TYPE, ChestHalf, Direction, FACING},
    recipe_book::{BookMenu, BookRecipe},
    tags,
};
use glowberry_protocol::{
    Text, encode,
    item::ItemStack,
    packets::{
        block::BlockPos,
        inventory::{
            ContainerClick, ContainerClose, ContainerInput, ContainerSetContent, ContainerSetData,
            OpenScreen,
        },
    },
};

use crate::{
    block::{DirectionExt, relative},
    block_entity::{
        STORAGE_SLOTS, StorageItems, StorageKind,
        furnace::{self, Furnace, FurnaceKind},
    },
    crafting,
    inventory::{ClickResult, Inventory, Known, MAIN, MenuSlots, MenuSync, TakeMode, move_into},
    recipe_book::{Grid, Placed},
    world::{Maps, MenuBlock, World},
};

const CRAFTING_RESULT: usize = 0;
const CRAFTING_GRID: Range<usize> = 1..10;
const CRAFTING_MAIN: Range<usize> = 10..37;
const CRAFTING_HOTBAR: Range<usize> = 37..46;
const CRAFTING_SLOTS: usize = 46;

const PLAYER_SLOTS: usize = 36;
const FURNACE_MAIN: Range<usize> = furnace::SLOTS..30;
const FURNACE_HOTBAR: Range<usize> = 30..39;

pub(crate) mod enchanting;
mod furnace_slots;
mod merchant;
mod repair;
mod workstation;
use furnace_slots::FurnaceView;
pub use merchant::{Merchant, Progress};
use workstation::Workstation;
pub use workstation::{StationKind, Used as WorkstationUse};

/// Read/write access to container block entities, implemented by `World` and by
/// in-memory maps in unit tests.
pub trait BlockEntityStore {
    fn mount(&self) -> Option<&crate::entity::mob::vanilla::mounts::Menu> {
        None
    }
    fn maps(&mut self) -> Option<&mut Maps> {
        None
    }

    fn playlist(&self, _pos: BlockPos) -> Option<i16> {
        None
    }

    fn map_extendable(&self, _id: i32) -> Option<bool> {
        Some(false)
    }

    fn crafter(&self, _pos: BlockPos) -> Option<&StorageItems> {
        None
    }
    fn brewing(&self, _pos: BlockPos) -> Option<[i16; 4]> {
        None
    }
    fn lectern(&self, _pos: BlockPos) -> Option<&crate::block_entity::Lectern> {
        None
    }
    fn furnace(&self, _pos: BlockPos) -> Option<&Furnace> {
        None
    }
    fn furnace_mut(&mut self, _pos: BlockPos) -> Option<&mut Furnace> {
        None
    }
    fn beacon(&self, _pos: BlockPos) -> Option<&crate::block_entity::Beacon> {
        None
    }
    fn metadata(&self, _pos: BlockPos) -> Option<&glowberry_nbt::Compound> {
        None
    }
    fn storage_slot(&self, pos: BlockPos, index: usize) -> &ItemStack;
    fn set_storage_slot(&mut self, pos: BlockPos, index: usize, stack: ItemStack);
}

impl BlockEntityStore for World {
    fn maps(&mut self) -> Option<&mut Maps> {
        Some(self.maps())
    }

    fn playlist(&self, pos: BlockPos) -> Option<i16> {
        let below = relative(pos, Direction::Down);
        if !crate::block::display::is_playlist(self, below) {
            return None;
        }
        match crate::block::display::read(self, below)? {
            crate::block_entity::display::Contents::Disc { position, .. } => Some(*position as i16),
            _ => None,
        }
    }

    fn map_extendable(&self, id: i32) -> Option<bool> {
        self.cached_map_extension(id)
    }

    fn crafter(&self, pos: BlockPos) -> Option<&StorageItems> {
        Some(&self.block_entity(pos)?.as_storage()?.items)
    }

    fn brewing(&self, pos: BlockPos) -> Option<[i16; 4]> {
        let stand = self.block_entity(pos)?.as_storage()?;
        match &*stand.items {
            crate::block_entity::StorageItems::Stand { progress, .. } => {
                Some(progress.properties())
            }
            _ => None,
        }
    }

    fn beacon(&self, pos: BlockPos) -> Option<&crate::block_entity::Beacon> {
        match &self.block_entity(pos)?.data {
            crate::block_entity::BlockEntityData::Beacon(beacon) => Some(beacon),
            _ => None,
        }
    }
    fn metadata(&self, pos: BlockPos) -> Option<&glowberry_nbt::Compound> {
        self.block_entity(pos)?.metadata()
    }

    fn lectern(&self, pos: BlockPos) -> Option<&crate::block_entity::Lectern> {
        self.block_entity(pos)?.lectern()
    }
    fn furnace(&self, pos: BlockPos) -> Option<&Furnace> {
        self.block_entity(pos)?.as_furnace()
    }

    fn furnace_mut(&mut self, pos: BlockPos) -> Option<&mut Furnace> {
        self.container_changes.push(pos);
        self.block_entity_mut(pos)?.as_furnace_mut()
    }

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
            && index < storage.items.len()
        {
            storage.set_slot(index, stack);
            self.container_changes.push(pos);
        }
    }
}

/// Vehicle menus follow the network id. A replacement at the same spot
/// must never receive clicks from a previous vehicle's viewer.
#[derive(Clone, Copy)]
pub enum StorageSource {
    Block(MenuBlock),
    Vehicle { id: i32, opened_at: BlockPos },
}

impl StorageSource {
    fn pos(self) -> BlockPos {
        match self {
            Self::Block(block) => block.pos,
            Self::Vehicle { opened_at, .. } => opened_at,
        }
    }
}

/// What kind of container a player currently has open.
pub enum ContainerKind {
    Lectern {
        pos: BlockPos,
        page: [i16; 1],
    },
    Workstation(Box<Workstation>),
    Merchant(Box<Merchant>),
    Furnace {
        block: MenuBlock,
        kind: FurnaceKind,
        properties: [i16; 4],
    },
    CraftingTable {
        pos: BlockPos,
        /// A pending map header leaves the result empty until the next sync.
        result: Option<ItemStack>,
        grid: [ItemStack; 9],
    },
    Storage {
        kind: StorageKind,
        /// The vehicle or single block, or the `RIGHT` half of a double chest.
        primary: StorageSource,
        /// The `LEFT` half (slots 27..54) of a double chest, if paired.
        secondary: Option<MenuBlock>,
        properties: [i16; 10],
    },
}

pub struct OpenContainer {
    pub sync: MenuSync<Vec<Known>>,
    pub carried: ItemStack,
    pub kind: ContainerKind,
}

impl OpenContainer {
    pub fn open_lectern(
        id: i32,
        pos: BlockPos,
        inventory: &Inventory,
        world: &World,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        send(encode(&OpenScreen {
            container_id: id,
            menu_type: menu_type_id("minecraft:lectern"),
            title: &Text::translate("container.lectern", []),
        }));
        let mut screen = Self {
            sync: MenuSync::new(id, Vec::new()),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::Lectern { pos, page: [0] },
        };
        screen.send_all(inventory, world, send);
        screen
    }

    pub fn open_workstation(
        id: i32,
        station: (BlockPos, StationKind),
        inventory: &Inventory,
        world: &World,
        seed: i32,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        let (pos, kind) = station;
        let (menu, title) = kind.menu();
        send(encode(&OpenScreen {
            container_id: id,
            menu_type: menu_type_id(menu),
            title: &world
                .block_entity(pos)
                .and_then(|be| be.custom_name())
                .unwrap_or_else(|| Text::translate(title, [])),
        }));
        let mut screen = Self {
            sync: MenuSync::new(
                id,
                vec![Known::Stack(ItemStack::EMPTY); kind.player_start() + PLAYER_SLOTS],
            ),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::Workstation(Box::new(Workstation::new(pos, kind))),
        };
        screen.send_all(inventory, world, send);
        screen.update_workstation(seed, |pos| world.block(pos), true, send);
        screen
    }

    pub fn open_furnace(
        container_id: i32,
        block: MenuBlock,
        furnace: &Furnace,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        send(encode(&OpenScreen {
            container_id,
            menu_type: menu_type_id(furnace.kind.id()),
            title: &furnace.title(),
        }));
        let mut container = Self {
            sync: MenuSync::new(
                container_id,
                vec![Known::Stack(ItemStack::EMPTY); furnace::SLOTS + PLAYER_SLOTS],
            ),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::Furnace {
                block,
                kind: furnace.kind,
                properties: [0; 4],
            },
        };
        container.send_all(inventory, store, send);
        container
    }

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
                result: Some(ItemStack::EMPTY),
                grid: std::array::from_fn(|_| ItemStack::EMPTY),
            },
        };
        container.send_all(inventory, store, send);
        container
    }

    pub fn open_storage(
        container_id: i32,
        kind: StorageKind,
        primary: MenuBlock,
        secondary: Option<MenuBlock>,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        let title = std::iter::once(primary.pos)
            .chain(secondary.map(|b| b.pos))
            .filter(|_| kind != StorageKind::EnderChest)
            .find_map(|pos| store.metadata(pos)?.get("CustomName"))
            .map(|name| Text::from_nbt(name.clone()))
            .unwrap_or_else(|| {
                Text::translate(
                    if secondary.is_some() {
                        "container.chestDouble"
                    } else {
                        kind.title()
                    },
                    [],
                )
            });
        Self::open_storage_menu(
            container_id,
            kind,
            (StorageSource::Block(primary), secondary),
            title,
            inventory,
            store,
            send,
        )
    }

    pub fn open_storage_menu(
        container_id: i32,
        kind: StorageKind,
        (primary, secondary): (StorageSource, Option<MenuBlock>),
        title: Text,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) -> Self {
        let menu_type = menu_type_id(match kind {
            StorageKind::Dispenser | StorageKind::Dropper => "minecraft:generic_3x3",
            StorageKind::Hopper | StorageKind::ShulkerBox | StorageKind::BrewingStand => kind.id(),
            StorageKind::Crafter => "minecraft:crafter_3x3",
            _ if kind.is_chest()
                && secondary.is_none()
                && store.playlist(primary.pos()).is_some() =>
            {
                "minecraft:jukebox"
            }
            _ if secondary.is_some() => "minecraft:generic_9x6",
            _ => "minecraft:generic_9x3",
        });
        let storage_slots = store.mount().map_or_else(
            || {
                kind.slots()
                    + usize::from(kind == StorageKind::Crafter)
                    + usize::from(secondary.is_some()) * STORAGE_SLOTS
            },
            |m| m.slot_count(),
        );
        if let Some(m) = store.mount() {
            send(encode(
                &glowberry_protocol::packets::inventory::MountScreenOpen {
                    container_id,
                    columns: m.columns,
                    entity_id: m.id,
                },
            ));
        } else {
            send(encode(&OpenScreen {
                container_id,
                menu_type,
                title: &title,
            }));
        }
        let total = storage_slots + PLAYER_SLOTS;
        let mut container = Self {
            sync: MenuSync::new(container_id, vec![Known::Stack(ItemStack::EMPTY); total]),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::Storage {
                kind,
                primary,
                secondary,
                properties: [0; 10],
            },
        };
        container.send_all(inventory, store, send);
        container
    }

    pub fn vehicle_id(&self) -> Option<i32> {
        match self.kind {
            ContainerKind::Storage {
                primary: StorageSource::Vehicle { id, .. },
                ..
            } => Some(id),
            _ => None,
        }
    }

    pub fn id(&self) -> i32 {
        self.sync.container_id
    }

    /// Release only the original inventories. A surviving half closes as a
    /// single chest, even if someone has already opened the replacement.
    pub fn release(&self, world: &mut World) -> Option<(StorageKind, BlockPos, Option<BlockPos>)> {
        let open = &mut world.open_inventories;
        match self.kind {
            ContainerKind::Furnace { block, .. } => {
                open.close(block);
                None
            }
            ContainerKind::Storage {
                kind,
                primary,
                secondary,
                ..
            } => {
                let StorageSource::Block(primary) = primary else {
                    return None;
                };
                let first = open.close(primary);
                let second = secondary.and_then(|block| open.close(block));
                match first {
                    Some(pos) => Some((kind, pos, second)),
                    None => Some((kind, second?, None)),
                }
            }
            _ => None,
        }
    }

    pub fn send_all(
        &mut self,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) {
        match &mut self.kind {
            ContainerKind::Lectern { pos, page } => {
                if let Some(desk) = store.lectern(*pos) {
                    let container_id = self.sync.container_id;
                    send(encode(&ContainerSetContent {
                        container_id,
                        state_id: self.sync.next_state_id(),
                        items: std::slice::from_ref(&desk.book),
                        carried_item: &self.carried,
                    }));
                    sync_properties(container_id, page, [desk.page as i16], true, send);
                }
            }
            ContainerKind::Workstation(station) => {
                self.sync
                    .send_all(&station.view(inventory), &self.carried, send);
                station.sync_beacon(self.sync.container_id, store, true, send);
            }
            ContainerKind::Merchant(merchant) => {
                let view = merchant::ReadView {
                    merchant,
                    inventory,
                };
                self.sync.send_all(&view, &self.carried, send);
            }
            ContainerKind::Furnace {
                block, properties, ..
            } => {
                let view = StorageReadView {
                    preview: ItemStack::EMPTY,
                    primary: block.pos,
                    secondary: None,
                    store,
                    inventory,
                    kind: None,
                };
                self.sync.send_all(&view, &self.carried, send);
                if let Some(furnace) = store.furnace(block.pos) {
                    sync_properties(
                        self.sync.container_id,
                        properties,
                        furnace.properties(),
                        true,
                        send,
                    );
                }
            }
            ContainerKind::CraftingTable { result, grid, .. } => {
                let view = CraftingReadView {
                    result: result.as_ref().unwrap_or(&ItemStack::EMPTY),
                    grid,
                    inventory,
                };
                self.sync.send_all(&view, &self.carried, send);
            }
            ContainerKind::Storage {
                kind,
                primary,
                secondary,
                properties,
            } => {
                let view = StorageReadView {
                    preview: preview(store, *kind, primary.pos()),
                    primary: primary.pos(),
                    secondary: secondary.map(|block| block.pos),
                    store,
                    inventory,
                    kind: Some(*kind),
                };
                self.sync.send_all(&view, &self.carried, send);
                view.sync_data(self.sync.container_id, properties, true, send);
            }
        }
    }

    /// Recheck the current grid on a later tick, including in dimensions
    /// other than the one whose IO worker read the map.
    pub fn refresh_map(&mut self, inventory: &Inventory, store: &mut impl BlockEntityStore) {
        if let ContainerKind::Storage {
            kind: StorageKind::Crafter,
            primary,
            ..
        } = &self.kind
            && let Some(id) = crafting::maps::id(store.storage_slot(primary.pos(), 4))
            && let Some(maps) = store.maps()
        {
            maps.can_extend(id);
        }
        if let ContainerKind::Workstation(station) = &mut self.kind {
            station.refresh_map(store.maps());
        }
        if let ContainerKind::CraftingTable { result, grid, .. } = &mut self.kind
            && result.is_none()
        {
            *result = crafting::maps::preview(store.maps(), grid, inventory.recipe_book());
        }
    }

    pub fn send_changes(
        &mut self,
        inventory: &Inventory,
        store: &impl BlockEntityStore,
        send: &mut impl FnMut(Bytes),
    ) {
        match &mut self.kind {
            ContainerKind::Lectern { pos, page } => {
                if let Some(desk) = store.lectern(*pos) {
                    sync_properties(
                        self.sync.container_id,
                        page,
                        [desk.page as i16],
                        false,
                        send,
                    );
                }
            }
            ContainerKind::Workstation(station) => {
                self.sync
                    .send_changes(&station.view(inventory), &self.carried, send);
                station.sync_beacon(self.sync.container_id, store, false, send);
            }
            ContainerKind::Merchant(merchant) => {
                let view = merchant::ReadView {
                    merchant,
                    inventory,
                };
                self.sync.send_changes(&view, &self.carried, send);
            }
            ContainerKind::Furnace {
                block, properties, ..
            } => {
                let view = StorageReadView {
                    preview: ItemStack::EMPTY,
                    primary: block.pos,
                    secondary: None,
                    store,
                    inventory,
                    kind: None,
                };
                self.sync.send_changes(&view, &self.carried, send);
                if let Some(furnace) = store.furnace(block.pos) {
                    sync_properties(
                        self.sync.container_id,
                        properties,
                        furnace.properties(),
                        false,
                        send,
                    );
                }
            }
            ContainerKind::CraftingTable { result, grid, .. } => {
                let view = CraftingReadView {
                    result: result.as_ref().unwrap_or(&ItemStack::EMPTY),
                    grid,
                    inventory,
                };
                self.sync.send_changes(&view, &self.carried, send);
            }
            ContainerKind::Storage {
                kind,
                primary,
                secondary,
                properties,
            } => {
                let view = StorageReadView {
                    preview: synced_preview(store, *kind, primary.pos(), &self.sync.known),
                    primary: primary.pos(),
                    secondary: secondary.map(|block| block.pos),
                    store,
                    inventory,
                    kind: Some(*kind),
                };
                self.sync.send_changes(&view, &self.carried, send);
                view.sync_data(self.sync.container_id, properties, false, send);
            }
        }
    }

    pub fn click(
        &mut self,
        inventory: &mut Inventory,
        store: &mut impl BlockEntityStore,
        click: &ContainerClick,
        send: &mut impl FnMut(Bytes),
    ) -> ClickResult {
        match &mut self.kind {
            // The lectern only accepts menu buttons. Slot clicks cannot take the book.
            ContainerKind::Lectern { .. } => ClickResult::default(),
            ContainerKind::Workstation(station) => {
                let mut view = workstation::View {
                    station,
                    inventory,
                    maps: store.maps(),
                };
                let mut result = self.sync.click(&mut view, &mut self.carried, click, send);
                match station.kind {
                    StationKind::Smithing | StationKind::Cartography | StationKind::Loom => {}
                    StationKind::Stonecutter => {
                        if click.input == ContainerInput::QuickMove {
                            result.empty_craft = result.output.take().is_some();
                        }
                    }
                    _ => result.output = None,
                }
                result
            }
            ContainerKind::Merchant(merchant) => {
                let mut view = merchant::View {
                    merchant,
                    inventory,
                };
                let mut result = self.sync.click(&mut view, &mut self.carried, click, send);
                // Both menus award the emptied stack after a quick move.
                // Trading also counts the goods before the transfer.
                result.empty_craft =
                    result.output.is_some() && click.input == ContainerInput::QuickMove;
                result
            }
            ContainerKind::Furnace { block, kind, .. } => {
                let Some(furnace) = store
                    .furnace_mut(block.pos)
                    .filter(|furnace| furnace.kind == *kind)
                else {
                    return ClickResult::default();
                };
                let item = furnace.items[furnace::OUTPUT].item();
                let before = furnace.items[furnace::OUTPUT].count();
                let mut view = FurnaceView { furnace, inventory };
                let mut result = self.sync.click(&mut view, &mut self.carried, click, send);
                let count = before - view.furnace.items[furnace::OUTPUT].count();
                if count > 0 {
                    result.output = Some((item, count));
                    result.furnace = Some(block.pos);
                }
                result
            }
            ContainerKind::CraftingTable { result, grid, .. } => {
                let mut view = CraftingView {
                    maps: store.maps(),
                    result,
                    grid,
                    inventory,
                };
                self.sync.click(&mut view, &mut self.carried, click, send)
            }
            ContainerKind::Storage {
                kind,
                primary,
                secondary,
                ..
            } => {
                let mut view = StorageView {
                    preview: preview(store, *kind, primary.pos()),
                    primary: primary.pos(),
                    kind: *kind,
                    secondary: secondary.map(|block| block.pos),
                    store,
                    inventory,
                };
                self.sync.click(&mut view, &mut self.carried, click, send)
            }
        }
    }

    /// The recipe book this screen places recipes with.
    pub fn book_menu(&self) -> BookMenu {
        match &self.kind {
            ContainerKind::CraftingTable { .. } => BookMenu::Crafting,
            ContainerKind::Furnace { kind, .. } => match kind {
                FurnaceKind::Furnace => BookMenu::Furnace,
                FurnaceKind::BlastFurnace => BookMenu::BlastFurnace,
                FurnaceKind::Smoker => BookMenu::Smoker,
            },
            ContainerKind::Storage { .. }
            | ContainerKind::Lectern { .. }
            | ContainerKind::Workstation(_)
            | ContainerKind::Merchant(_) => BookMenu::None,
        }
    }

    /// Places a recipe from the book into this screen's grid, then brings
    /// the result up to date.
    pub fn place_recipe(
        &mut self,
        recipe: &BookRecipe,
        use_max: bool,
        inventory: &mut Inventory,
        store: &mut impl BlockEntityStore,
    ) -> Placed {
        match &mut self.kind {
            ContainerKind::CraftingTable { result, grid, .. } => {
                let placed = inventory.place_recipe(
                    recipe,
                    Some(Grid {
                        width: 3,
                        height: 3,
                        cells: grid,
                        furnace: None,
                    }),
                    use_max,
                );
                *result = crafting::maps::preview(store.maps(), grid, inventory.recipe_book());
                placed
            }
            ContainerKind::Furnace { block, kind, .. } => {
                let Some(furnace) = store
                    .furnace_mut(block.pos)
                    .filter(|furnace| furnace.kind == *kind)
                else {
                    return Placed::Nothing;
                };
                // Placing works on copies so a changed input goes through
                // `set_slot`, which restarts the cooking as vanilla does.
                let mut items = furnace.items.clone();
                let [input, fuel, output] = &mut items;
                let placed = inventory.place_recipe(
                    recipe,
                    Some(Grid {
                        width: 1,
                        height: 1,
                        cells: std::slice::from_mut(input),
                        furnace: Some((fuel, output)),
                    }),
                    use_max,
                );
                for (slot, stack) in items.into_iter().enumerate() {
                    furnace.set_slot(slot, stack);
                }
                placed
            }
            ContainerKind::Storage { .. }
            | ContainerKind::Lectern { .. }
            | ContainerKind::Workstation(_)
            | ContainerKind::Merchant(_) => Placed::Nothing,
        }
    }

    /// Returns cursor and any transient crafting grid items to `inventory` (or
    /// throws what doesn't fit). If `notify` is true, sends `ContainerClose`
    /// to the client.
    pub fn close(mut self, inventory: &mut Inventory, notify: bool, send: &mut impl FnMut(Bytes)) {
        let id = self.sync.container_id;
        inventory.add_or_throw(std::mem::take(&mut self.carried));
        if let ContainerKind::CraftingTable { grid, .. } = &mut self.kind {
            for stack in grid.iter_mut() {
                let item = std::mem::take(stack);
                if !item.is_empty() {
                    inventory.add_or_throw(item);
                }
            }
        }
        if let ContainerKind::Workstation(station) = &mut self.kind {
            for item in &mut station.inputs {
                inventory.add_or_throw(std::mem::take(item));
            }
        }
        if let ContainerKind::Merchant(merchant) = &mut self.kind {
            for item in &mut merchant.payments {
                inventory.add_or_throw(std::mem::take(item));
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
        if let ContainerKind::CraftingTable { grid, .. } = &mut self.kind {
            for stack in grid.iter_mut() {
                let item = std::mem::take(stack);
                if !item.is_empty() {
                    taken.push(item);
                }
            }
        }
        if let ContainerKind::Workstation(station) = &mut self.kind {
            taken.extend(
                std::mem::take(&mut station.inputs)
                    .into_iter()
                    .filter(|item| !item.is_empty()),
            );
        }
        if let ContainerKind::Merchant(merchant) = &mut self.kind {
            taken.extend(
                std::mem::take(&mut merchant.payments)
                    .into_iter()
                    .filter(|item| !item.is_empty()),
            );
        }
        taken
    }

    /// Whether the container block(s) are still valid and within reach (8
    /// blocks). A merchant's trader is checked by the game thread, which
    /// can see entities.
    pub fn still_valid(&self, player_pos: [f64; 3], world: &World) -> bool {
        match &self.kind {
            ContainerKind::Lectern { pos, .. } => {
                let state = world.block(*pos);
                state.block().name() == "minecraft:lectern"
                    && state.get(glowberry_data::property::HAS_BOOK) == Some(true)
                    && within_reach(player_pos, *pos)
            }
            ContainerKind::Merchant(_) => true,
            ContainerKind::Workstation(station) => {
                within_reach(player_pos, station.pos)
                    && StationKind::at(world.block(station.pos).block().name())
                        == Some(station.kind)
            }
            ContainerKind::Furnace { block, kind, .. } => {
                world.open_inventories.contains(*block)
                    && world.block(block.pos).block().name() == kind.id()
                    && within_reach(player_pos, block.pos)
            }
            ContainerKind::CraftingTable { pos, .. } => {
                world.block(*pos).block().name() == "minecraft:crafting_table"
                    && within_reach(player_pos, *pos)
            }
            ContainerKind::Storage {
                kind,
                primary,
                secondary,
                ..
            } => {
                // The game checks the moving vehicle and its distance by id.
                let StorageSource::Block(primary) = primary else {
                    return true;
                };
                // A replacement can have the same menu type with no inventory.
                // Never accept a click if its destination slots have gone.
                let valid = |block: MenuBlock, state: BlockState| {
                    let pos = block.pos;
                    world.open_inventories.contains(block)
                        && StorageKind::menu_for(state.block()) == Some(*kind)
                        && within_reach(player_pos, pos)
                        && (*kind == StorageKind::EnderChest
                            || world
                                .block_entity(pos)
                                .and_then(|entity| entity.as_storage())
                                .is_some_and(|storage| storage.kind == *kind))
                };
                let first = world.block(primary.pos);
                if !valid(*primary, first) {
                    return false;
                }
                if let Some(sec) = secondary {
                    let second = world.block(sec.pos);
                    valid(*sec, second)
                        && first.get(CHEST_TYPE) == Some(ChestHalf::Right)
                        && second.get(CHEST_TYPE) == Some(ChestHalf::Left)
                        && first.get(FACING) == second.get(FACING)
                } else {
                    true
                }
            }
        }
    }
}

fn sync_properties<const N: usize>(
    container_id: i32,
    known: &mut [i16; N],
    values: [i16; N],
    full: bool,
    send: &mut impl FnMut(Bytes),
) {
    for (id, value) in values.into_iter().enumerate() {
        if full || known[id] != value {
            send(encode(&ContainerSetData {
                container_id,
                id: id as i16,
                value,
            }));
        }
    }
    *known = values;
}

fn menu_type_id(name: &str) -> i32 {
    StaticRegistry::get("minecraft:menu")
        .and_then(|r| r.id_of(name))
        .unwrap_or_else(|| panic!("vanilla has {name} menu")) as i32
}

/// Resolves a chest or trapped chest at `pos` into `(primary, secondary)` where
/// `primary` is always the `RIGHT` half (slots 0..27) and `secondary` is the
/// `LEFT` half (slots 27..54), in vanilla slot order.
pub fn resolve_chest_pair(
    pos: BlockPos,
    block_at: impl Fn(BlockPos) -> BlockState,
) -> (BlockPos, Option<BlockPos>) {
    let state = block_at(pos);
    let Some(facing) = state.get(FACING) else {
        return (pos, None);
    };
    let check_partner = |partner_pos: BlockPos, expected_type: ChestHalf| -> bool {
        let other = block_at(partner_pos);
        (other.block() == state.block()
            || (tags::block::COPPER_CHESTS.contains(state.block().0)
                && tags::block::COPPER_CHESTS.contains(other.block().0)))
            && other.get(FACING) == Some(facing)
            && other.get(CHEST_TYPE) == Some(expected_type)
    };
    match state.get(CHEST_TYPE) {
        Some(ChestHalf::Right) => {
            let left_pos = relative(pos, facing.counter_clockwise());
            if check_partner(left_pos, ChestHalf::Left) {
                (pos, Some(left_pos))
            } else {
                (pos, None)
            }
        }
        Some(ChestHalf::Left) => {
            let right_pos = relative(pos, facing.clockwise());
            if check_partner(right_pos, ChestHalf::Right) {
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
    above.data().conducts_redstone()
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
    maps: Option<&'a mut Maps>,
    result: &'a mut Option<ItemStack>,
    grid: &'a mut [ItemStack; 9],
    inventory: &'a mut Inventory,
}

impl MenuSlots for CraftingView<'_> {
    fn finish_result(&mut self, stack: ItemStack, mode: TakeMode) -> Option<ItemStack> {
        let taken = crafting::maps::finish(self.maps.as_deref_mut(), stack, mode, || {
            MAIN.chain(crate::inventory::HOTBAR)
                .any(|slot| self.inventory.slot(slot).is_empty())
        });
        if taken.is_none() {
            // The source may have left the cache while the menu was open.
            self.on_slot_changed(CRAFTING_GRID.start);
        }
        taken
    }

    fn len(&self) -> usize {
        CRAFTING_SLOTS
    }

    fn get(&self, slot: usize) -> &ItemStack {
        match slot {
            CRAFTING_RESULT => self.result.as_ref().unwrap_or(&ItemStack::EMPTY),
            s if CRAFTING_GRID.contains(&s) => &self.grid[s - CRAFTING_GRID.start],
            s => self
                .inventory
                .slot(player_slot_from(s, CRAFTING_MAIN.start)),
        }
    }

    fn set(&mut self, slot: usize, stack: ItemStack) {
        match slot {
            CRAFTING_RESULT => *self.result = Some(stack),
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
            *self.result = crafting::maps::preview(
                self.maps.as_deref_mut(),
                self.grid,
                self.inventory.recipe_book(),
            );
        }
    }

    fn on_take_result(&mut self) {
        let mut remainders = Vec::new();
        crafting::consume_grid(self.grid, self.inventory.recipe_book_mut(), &mut |rem| {
            remainders.push(rem)
        });
        for rem in remainders {
            self.inventory.add_or_throw(rem);
        }
        *self.result = crafting::maps::preview(
            self.maps.as_deref_mut(),
            self.grid,
            self.inventory.recipe_book(),
        );
    }
}

// Vanilla appends the read-only preview after the player's hotbar.
const PREVIEW: usize = 9 + PLAYER_SLOTS;

fn synced_preview(
    store: &impl BlockEntityStore,
    kind: StorageKind,
    pos: BlockPos,
    known: &[Known],
) -> ItemStack {
    // The menu already holds the last grid. Map headers can arrive without a slot change.
    if kind == StorageKind::Crafter
        && let Some(StorageItems::Crafter { slots, .. }) = store.crafter(pos)
        && crafting::maps::id(&slots[4]).is_none()
        && let Known::Stack(result) = &known[PREVIEW]
        && slots.iter().zip(known).all(|(slot, old)| matches!(old, Known::Stack(stack) if crate::inventory::same_stack(slot, stack)))
    {
        return result.clone();
    }
    preview(store, kind, pos)
}

fn preview(store: &impl BlockEntityStore, kind: StorageKind, pos: BlockPos) -> ItemStack {
    if kind == StorageKind::Crafter
        && let Some(StorageItems::Crafter { slots, .. }) = store.crafter(pos)
        && let Some(recipe) = crafting::automatic(slots)
        && crafting::maps::valid_preview(&recipe.result, |id| store.map_extendable(id))
            == Some(true)
    {
        return recipe.result;
    }
    ItemStack::EMPTY
}

struct StorageReadView<'a, S: BlockEntityStore> {
    preview: ItemStack,
    primary: BlockPos,
    kind: Option<StorageKind>,
    secondary: Option<BlockPos>,
    store: &'a S,
    inventory: &'a Inventory,
}

impl<S: BlockEntityStore> StorageReadView<'_, S> {
    fn sync_data(&self, id: i32, known: &mut [i16; 10], full: bool, send: &mut impl FnMut(Bytes)) {
        match self.kind {
            Some(StorageKind::BrewingStand) => {
                if let Some(values) = self.store.brewing(self.primary) {
                    sync_properties(id, known.first_chunk_mut().unwrap(), values, full, send);
                }
            }
            Some(StorageKind::Crafter) => {
                if let Some(StorageItems::Crafter {
                    disabled,
                    triggered,
                    ..
                }) = self.store.crafter(self.primary)
                {
                    let mut values = std::array::from_fn(|i| i16::from(disabled & (1 << i) != 0));
                    values[9] = i16::from(*triggered);
                    sync_properties(id, known, values, full, send);
                }
            }
            Some(kind) if kind.is_chest() && self.secondary.is_none() => {
                if let Some(value) = self.store.playlist(self.primary) {
                    sync_properties(id, known.first_chunk_mut().unwrap(), [value], full, send);
                }
            }
            _ => {}
        }
    }

    fn primary_slots(&self) -> usize {
        self.store.mount().map_or_else(
            || self.kind.map_or(furnace::SLOTS, StorageKind::slots),
            |m| m.slot_count(),
        )
    }

    fn container_slots(&self) -> usize {
        self.primary_slots() + usize::from(self.secondary.is_some()) * STORAGE_SLOTS
    }
}

impl<S: BlockEntityStore> MenuSlots for StorageReadView<'_, S> {
    fn len(&self) -> usize {
        self.container_slots() + PLAYER_SLOTS + usize::from(self.kind == Some(StorageKind::Crafter))
    }

    fn get(&self, slot: usize) -> &ItemStack {
        if self.kind == Some(StorageKind::Crafter) && slot == PREVIEW {
            return &self.preview;
        }
        let n = self.container_slots();
        if slot < self.primary_slots() {
            match self.kind {
                None => self
                    .store
                    .furnace(self.primary)
                    .map_or(&ItemStack::EMPTY, |f| &f.items[slot]),
                Some(StorageKind::EnderChest) => {
                    &self.inventory.ender.as_ref().expect("open ender chest")[slot]
                }
                Some(_) => self.store.storage_slot(self.primary, slot),
            }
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
    preview: ItemStack,
    primary: BlockPos,
    kind: StorageKind,
    secondary: Option<BlockPos>,
    store: &'a mut S,
    inventory: &'a mut Inventory,
}

impl<S: BlockEntityStore> StorageView<'_, S> {
    fn primary_slots(&self) -> usize {
        self.store
            .mount()
            .map_or_else(|| self.kind.slots(), |m| m.slot_count())
    }

    fn container_slots(&self) -> usize {
        self.primary_slots() + usize::from(self.secondary.is_some()) * STORAGE_SLOTS
    }
}

impl<S: BlockEntityStore> MenuSlots for StorageView<'_, S> {
    fn len(&self) -> usize {
        self.container_slots() + PLAYER_SLOTS + usize::from(self.kind == StorageKind::Crafter)
    }

    fn get(&self, slot: usize) -> &ItemStack {
        if self.kind == StorageKind::Crafter && slot == PREVIEW {
            return &self.preview;
        }
        let n = self.container_slots();
        if self.kind == StorageKind::EnderChest && slot < n {
            &self.inventory.ender.as_ref().expect("open ender chest")[slot]
        } else if slot < self.primary_slots() {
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
        if self.kind == StorageKind::Crafter && slot == PREVIEW {
            return;
        }
        if self.kind == StorageKind::EnderChest && slot < n {
            self.inventory.ender.as_mut().expect("open ender chest")[slot] = stack;
        } else if slot < self.primary_slots() {
            if self.kind == StorageKind::BrewingStand
                && slot < 3
                && crate::potion::base(self.get(slot)).is_some()
                && !crate::inventory::same_stack(self.get(slot), &stack)
            {
                self.inventory.took_potion = true;
            }
            self.store.set_storage_slot(self.primary, slot, stack);
            if self.kind == StorageKind::Crafter {
                self.preview = preview(self.store, self.kind, self.primary);
            }
        } else if slot < n {
            let sec = self.secondary.expect("double chest has secondary");
            self.store
                .set_storage_slot(sec, slot - STORAGE_SLOTS, stack);
        } else {
            self.inventory.set_slot(player_slot_from(slot, n), stack);
        }
    }

    fn accepts(&self, slot: usize, stack: &ItemStack) -> bool {
        if self.kind == StorageKind::Crafter && slot == PREVIEW {
            return false;
        }
        if slot >= self.container_slots() {
            return true;
        }
        if let Some(m) = self.store.mount() {
            return m.accepts(slot, stack);
        }
        match self.kind {
            StorageKind::ShulkerBox => !tags::item::SHULKER_BOXES.contains(stack.item().0),
            StorageKind::Crafter => matches!(self.store.crafter(self.primary),
                Some(StorageItems::Crafter { disabled, .. }) if disabled & (1 << slot) == 0),
            StorageKind::BrewingStand => crate::block_entity::brewing::accepts(slot, stack),
            _ => true,
        }
    }

    fn can_take(&self, slot: usize) -> bool {
        self.kind != StorageKind::Crafter || slot != PREVIEW
    }

    fn can_gather(&self, slot: usize) -> bool {
        self.can_take(slot)
    }

    fn limit(&self, slot: usize, stack: &ItemStack) -> i32 {
        if (self.kind == StorageKind::BrewingStand && slot < 3)
            || (self.store.mount().is_some() && slot < 2)
        {
            1
        } else {
            crate::inventory::max_size(stack)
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
        } else if self.kind == StorageKind::BrewingStand {
            // Blaze powder fits both slots. Fill fuel before offering it as a reagent.
            let mut accepted = false;
            for range in [4..5, 3..4, 0..3] {
                if self.accepts(range.start, &moving) {
                    accepted = true;
                    if range.start == 0 {
                        // Each empty bottle slot takes just one from the stack.
                        for slot in range {
                            if moving.is_empty() {
                                break;
                            }
                            if self.get(slot).is_empty() {
                                self.set(slot, crate::inventory::take(&mut moving, 1));
                            }
                        }
                    } else if move_into(self, &mut moving, range, false) {
                        break;
                    }
                }
            }
            if !accepted {
                let range = if slot < n + 27 {
                    n + 27..n + PLAYER_SLOTS
                } else {
                    n..n + 27
                };
                move_into(self, &mut moving, range, false);
            }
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

    use glowberry_data::{BlockId, ItemId, block, packets::play::clientbound};
    use glowberry_protocol::{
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
    fn potions_match_vanilla_shift_clicks() {
        let Some(path) = std::env::var_os("GLOWBERRY_POTION_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mut checked = 0;
        for line in trace.lines().filter(|line| line.starts_with("shift ")) {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [_, item, bottles, sugar, fuel, destination] = fields[..] else {
                panic!("{line}")
            };
            let pos = BlockPos::new(8, 80, 8);
            let mut store = TestStore::default();
            let mut stand = StorageBlockEntity::new(StorageKind::BrewingStand);
            if bottles == "true" {
                stand.items[..3].fill(crate::potion::water_bottle());
            }
            if sugar == "true" {
                stand.items[3] = stack("sugar", 1);
            }
            if fuel == "true" {
                stand.items[4] = stack("blaze_powder", 64);
            }
            store.0.insert(pos, stand);
            let moving = if item == "minecraft:potion" {
                let potions = glowberry_data::StaticRegistry::get("minecraft:potion").unwrap();
                crate::potion::bottle(
                    ItemId::from_name(item).unwrap(),
                    potions.id_of("minecraft:awkward").unwrap() as u16,
                )
            } else {
                stack(item, 5)
            };
            let mut inventory = Inventory::new();
            inventory.set_slot(9, moving.clone());
            let mut view = StorageView {
                preview: ItemStack::EMPTY,
                primary: pos,
                kind: StorageKind::BrewingStand,
                secondary: None,
                store: &mut store,
                inventory: &mut inventory,
            };
            view.quick_move_slot(5);
            let slots: Vec<_> = (0..view.len())
                .filter(|&slot| crate::inventory::same_stack(view.get(slot), &moving))
                .collect();
            assert_eq!(slots, [destination.parse::<usize>().unwrap()], "{line}");
            checked += 1;
        }
        assert_eq!(checked, 6);
    }

    #[test]
    fn furnace_properties_and_shift_click_follow_vanilla() {
        struct FurnaceStore(Furnace);
        impl BlockEntityStore for FurnaceStore {
            fn furnace(&self, _: BlockPos) -> Option<&Furnace> {
                Some(&self.0)
            }
            fn furnace_mut(&mut self, _: BlockPos) -> Option<&mut Furnace> {
                Some(&mut self.0)
            }
            fn storage_slot(&self, _: BlockPos, _: usize) -> &ItemStack {
                &ItemStack::EMPTY
            }
            fn set_storage_slot(&mut self, _: BlockPos, _: usize, _: ItemStack) {}
        }

        let mut store = FurnaceStore(Furnace::new(FurnaceKind::BlastFurnace));
        store.0.set_slot(furnace::FUEL, stack("coal", 1));
        store.0.set_slot(furnace::INPUT, stack("raw_iron", 2));
        store.0.tick();
        let pos = BlockPos::new(2, 64, 1);
        let mut inventory = Inventory::new();
        let mut packets = Vec::new();
        let mut menu = OpenContainer::open_furnace(
            7,
            crate::world::OpenInventories::default().open(pos),
            &store.0,
            &inventory,
            &store,
            &mut |packet| packets.push(packet),
        );
        let data = packets
            .iter()
            .filter(|packet| packet[0] == clientbound::CONTAINER_SET_DATA as u8)
            .map(|packet| &packet[1..])
            .collect::<Vec<_>>();
        assert_eq!(
            data,
            [
                &[7, 0, 0, 3, 32][..],
                &[7, 0, 1, 3, 32],
                &[7, 0, 2, 0, 1],
                &[7, 0, 3, 0, 100],
            ]
        );

        for _ in 1..200 {
            store.0.tick();
        }
        assert_eq!(store.0.items[furnace::OUTPUT].count(), 2);
        // Only one ingot fits. The other stays in the output slot.
        for slot in 9..45 {
            inventory.set_slot(slot, stack("dirt", 64));
        }
        inventory.set_slot(44, stack("iron_ingot", 63));
        let take = make_click(7, menu.sync.state_id, ContainerInput::QuickMove, 2, 0);
        assert_eq!(
            menu.click(&mut inventory, &mut store, &take, &mut |_| {}),
            ClickResult {
                handled: true,
                empty_craft: false,
                furnace: Some(pos),
                output: Some((stack("iron_ingot", 1).item(), 1)),
                ..Default::default()
            }
        );
        assert_eq!(inventory.slot(44).count(), 64);
        assert_eq!(store.0.items[furnace::OUTPUT].count(), 1);

        // A normal inventory item cannot be swapped into either restricted slot.
        for slot in [1, 2] {
            let swap = make_click(7, menu.sync.state_id, ContainerInput::Swap, slot, 0);
            assert_eq!(
                menu.click(&mut inventory, &mut store, &swap, &mut |_| {}),
                ClickResult {
                    handled: true,
                    ..Default::default()
                }
            );
        }
        assert_eq!(inventory.slot(36).count(), 64);
        assert!(store.0.items[furnace::FUEL].is_empty());
        assert_eq!(store.0.items[furnace::OUTPUT].count(), 1);

        inventory.set_slot(9, ItemStack::EMPTY);
        inventory.set_slot(44, ItemStack::EMPTY);
        store.0.set_slot(furnace::OUTPUT, stack("iron_ingot", 5));
        for (start, end, left) in [(62, 62, 5), (59, 64, 0)] {
            menu.carried = stack("iron_ingot", start);
            let gather = make_click(7, menu.sync.state_id, ContainerInput::PickupAll, 3, 0);
            let result = menu.click(&mut inventory, &mut store, &gather, &mut |_| {});
            assert_eq!(menu.carried.count(), end);
            assert_eq!(store.0.items[furnace::OUTPUT].count(), left);
            assert_eq!(result.furnace, (left == 0).then_some(pos));
        }
    }

    mod clicks;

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
            *result = Some(crafting::evaluate_grid(3, 3, grid, inv.recipe_book()));
        }
        let click = make_click(1, table.sync.state_id, ContainerInput::QuickMove, 0, 0);
        let result = table.click(&mut inv, &mut store, &click, &mut |_| {});
        assert!(result.handled);
        assert_eq!(inv.slot(HOTBAR.end - 1).item().name(), "minecraft:stick");
        assert_eq!(inv.slot(HOTBAR.end - 1).count(), 8);
        assert_eq!(result.output, Some((stack("stick", 1).item(), 8)));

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
            *result = Some(crafting::evaluate_grid(3, 3, grid, inv.recipe_book()));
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
            assert!(result.as_ref().unwrap().is_empty());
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

        let mut open = crate::world::OpenInventories::default();
        let mut alice = OpenContainer::open_storage(
            1,
            StorageKind::Chest,
            open.open(pos),
            None,
            &alice_inv,
            &store,
            &mut |_| {},
        );
        let mut bob = OpenContainer::open_storage(
            2,
            StorageKind::Chest,
            open.open(pos),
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
            .with(CHEST_TYPE, ChestHalf::Right)
            .unwrap();
        let left_state = chest_id
            .default_state()
            .with(FACING, Direction::South)
            .unwrap()
            .with(CHEST_TYPE, ChestHalf::Left)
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

#[cfg(test)]
mod enchantment_probe;
