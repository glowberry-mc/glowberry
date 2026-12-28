mod loom;
mod smithing;

use bytes::Bytes;
use glowberry_data::{BlockState, recipes};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{OpenContainer, enchanting, player_slot_from, repair, sync_properties};
use crate::{
    experience::Experience,
    inventory::{Inventory, MenuSlots, max_size, move_into, take},
    rng::Rng,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StationKind {
    Enchanting,
    Beacon,
    Anvil,
    Grindstone,
    Stonecutter,
    Smithing,
    Loom,
    Cartography,
}

impl StationKind {
    pub fn at(name: &str) -> Option<Self> {
        Some(match name {
            "minecraft:beacon" => Self::Beacon,
            "minecraft:enchanting_table" => Self::Enchanting,
            "minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil" => {
                Self::Anvil
            }
            "minecraft:grindstone" => Self::Grindstone,
            "minecraft:stonecutter" => Self::Stonecutter,
            "minecraft:smithing_table" => Self::Smithing,
            "minecraft:cartography_table" => Self::Cartography,
            "minecraft:loom" => Self::Loom,
            _ => return None,
        })
    }

    pub fn menu(self) -> (&'static str, &'static str) {
        match self {
            Self::Beacon => ("minecraft:beacon", "container.beacon"),
            Self::Enchanting => ("minecraft:enchantment", "container.enchant"),
            Self::Anvil => ("minecraft:anvil", "container.repair"),
            Self::Grindstone => ("minecraft:grindstone", "container.grindstone_title"),
            Self::Stonecutter => ("minecraft:stonecutter", "container.stonecutter"),
            Self::Smithing => ("minecraft:smithing", "container.upgrade"),
            Self::Cartography => ("minecraft:cartography_table", "container.cartography_table"),
            Self::Loom => ("minecraft:loom", "container.loom"),
        }
    }

    fn inputs(self) -> usize {
        match self {
            Self::Stonecutter | Self::Beacon => 1,
            Self::Enchanting | Self::Anvil | Self::Grindstone | Self::Cartography => 2,
            Self::Smithing | Self::Loom => 3,
        }
    }

    pub fn player_start(self) -> usize {
        self.inputs() + usize::from(!matches!(self, Self::Enchanting | Self::Beacon))
    }
}

pub enum Used {
    Anvil { price: i32, pos: BlockPos },
    Grindstone { experience: i32, pos: BlockPos },
    Sound { sound: &'static str, pos: BlockPos },
}

pub struct Workstation {
    pub pos: BlockPos,
    pub kind: StationKind,
    pub inputs: [ItemStack; 3],
    selection: i16,
    result: repair::AnvilResult,
    rename: Option<String>,
    pub available_levels: i32,
    pub used: Option<Used>,
    properties: [i16; 10],
    smithing: recipes::SmithingInputs,
}

impl Workstation {
    pub fn new(pos: BlockPos, kind: StationKind) -> Self {
        Self {
            pos,
            kind,
            inputs: [ItemStack::EMPTY; 3],
            selection: -1,
            result: repair::AnvilResult::default(),
            rename: None,
            available_levels: 0,
            used: None,
            properties: [0; 10],
            smithing: match kind {
                StationKind::Smithing => recipes::SmithingInputs::current(),
                _ => Default::default(),
            },
        }
    }

    pub(super) fn sync_beacon(
        &mut self,
        id: i32,
        store: &impl super::BlockEntityStore,
        full: bool,
        send: &mut impl FnMut(Bytes),
    ) {
        if self.kind != StationKind::Beacon {
            return;
        }
        let Some(beacon) = store.beacon(self.pos) else {
            return;
        };
        let [primary, secondary] = beacon
            .powers
            .map(|power| power.map_or(0, |id| i16::from(id.0) + 1));
        let values = [beacon.level() as i16, primary, secondary];
        sync_properties(
            id,
            (&mut self.properties[..3]).try_into().unwrap(),
            values,
            full,
            send,
        );
    }

    fn get<'a>(&'a self, slot: usize, inventory: &'a Inventory) -> &'a ItemStack {
        match slot {
            _ if slot < self.kind.inputs() => &self.inputs[slot],
            _ if slot < self.kind.player_start() => &self.result.stack,
            _ => inventory.slot(player_slot_from(slot, self.kind.player_start())),
        }
    }

    pub(super) fn view<'a>(&'a self, inventory: &'a Inventory) -> ReadView<'a> {
        ReadView {
            station: self,
            inventory,
        }
    }

    pub(super) fn refresh_map(&mut self, maps: Option<&mut crate::world::Maps>) {
        if self.kind != StationKind::Cartography {
            return;
        }
        let Some(maps) = maps else { return };
        if self.result.stack.is_empty() {
            self.result.stack =
                crate::crafting::maps::cartography(maps, &self.inputs[0], &self.inputs[1])
                    .unwrap_or_default();
        } else if self.inputs[1].item().name() == "minecraft:glass_pane"
            && let Some(id) = crate::crafting::maps::id(&self.inputs[0])
        {
            maps.can_lock(id);
        }
    }

    fn recompute(&mut self, creative: bool) {
        let [first, second, _] = &self.inputs;
        match self.kind {
            StationKind::Anvil => {
                self.result = repair::anvil(first, second, self.rename.as_deref(), creative)
            }
            StationKind::Cartography => self.result.stack = ItemStack::EMPTY,
            StationKind::Grindstone => self.result.stack = repair::grind(first, second),
            StationKind::Smithing => {
                self.result.stack = smithing::smith(&self.inputs).unwrap_or_default()
            }
            StationKind::Stonecutter | StationKind::Loom => {
                if !self.select(self.selection) {
                    self.selection = -1;
                    self.result.stack = ItemStack::EMPTY;
                }
            }
            StationKind::Enchanting | StationKind::Beacon => {}
        }
    }

    fn craft(&mut self, cost: usize, sound: &'static str) {
        for input in &mut self.inputs[..cost] {
            take(input, 1);
        }
        self.used = Some(Used::Sound {
            sound,
            pos: self.pos,
        });
        self.recompute(false);
    }

    fn select(&mut self, mut row: i16) -> bool {
        let output = match self.kind {
            StationKind::Stonecutter if row >= 0 && !self.inputs[0].is_empty() => {
                recipes::stonecutting(self.inputs[0].item())
                    .nth(row as usize)
                    .map(|(item, count)| ItemStack::new(item, count, None))
            }
            StationKind::Loom => loom::weave(&self.inputs, &mut row),
            _ => None,
        };
        let Some(output) = output else { return false };
        self.selection = row;
        self.result.stack = output;
        true
    }
}

impl OpenContainer {
    pub fn select_result(&mut self, button: i32) -> bool {
        let super::ContainerKind::Workstation(station) = &mut self.kind else {
            return false;
        };
        (0..=i32::from(i16::MAX)).contains(&button) && station.select(button as i16)
    }

    pub fn update_workstation(
        &mut self,
        seed: i32,
        block_at: impl Fn(BlockPos) -> BlockState,
        full: bool,
        send: &mut impl FnMut(Bytes),
    ) {
        let super::ContainerKind::Workstation(station) = &mut self.kind else {
            return;
        };
        let property = match station.kind {
            StationKind::Anvil => Some(station.result.price as i16),
            StationKind::Loom | StationKind::Stonecutter => Some(station.selection),
            _ => None,
        };
        if let Some(value) = property {
            sync_properties(
                self.sync.container_id,
                (&mut station.properties[..1])
                    .try_into()
                    .expect("workstation property"),
                [value],
                full,
                send,
            );
        }
        if station.kind != StationKind::Enchanting {
            return;
        }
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

    pub fn rename(&mut self, name: &str, creative: bool) -> bool {
        let super::ContainerKind::Workstation(station) = &mut self.kind else {
            return false;
        };
        if station.kind != StationKind::Anvil {
            return false;
        }
        let name: String = name
            .chars()
            .filter(|&c| c >= ' ' && c != '\u{7f}' && c != '§')
            .collect();
        if name.encode_utf16().count() > 50 || station.rename.as_ref() == Some(&name) {
            return false;
        }
        station.rename = Some(name);
        station.recompute(creative);
        true
    }

    pub fn enchant(
        &mut self,
        row: usize,
        seed: &mut i32,
        xp: &mut Experience,
        creative: bool,
        block_at: impl Fn(BlockPos) -> BlockState,
        rng: &mut Rng,
    ) -> Option<(BlockPos, ItemStack, i32)> {
        let super::ContainerKind::Workstation(station) = &mut self.kind else {
            return None;
        };
        if station.kind != StationKind::Enchanting {
            return None;
        }
        let [item, lapis, _] = &mut station.inputs;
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
        Some((station.pos, item.clone(), payment))
    }
}

pub(super) struct ReadView<'a> {
    station: &'a Workstation,
    inventory: &'a Inventory,
}

impl MenuSlots for ReadView<'_> {
    fn len(&self) -> usize {
        self.station.kind.player_start() + 36
    }
    fn get(&self, slot: usize) -> &ItemStack {
        self.station.get(slot, self.inventory)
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
    pub maps: Option<&'a mut crate::world::Maps>,
    pub station: &'a mut Workstation,
    pub inventory: &'a mut Inventory,
}

fn lapis(stack: &ItemStack) -> bool {
    stack.item().name() == "minecraft:lapis_lazuli"
}

impl MenuSlots for View<'_> {
    fn len(&self) -> usize {
        self.station.kind.player_start() + 36
    }
    fn get(&self, slot: usize) -> &ItemStack {
        self.station.get(slot, self.inventory)
    }
    fn set(&mut self, slot: usize, stack: ItemStack) {
        match slot {
            _ if slot < self.station.kind.inputs() => {
                if slot == 0 && !crate::inventory::same_kind(&self.station.inputs[0], &stack) {
                    self.station.rename = None;
                }
                if (self.station.kind == StationKind::Stonecutter
                    && self.station.inputs[0].item() != stack.item())
                    || (self.station.kind == StationKind::Loom
                        && slot == 2
                        && !crate::inventory::same_kind(&self.station.inputs[2], &stack))
                {
                    self.station.selection = -1;
                }
                self.station.inputs[slot] = stack;
            }
            _ if self.is_result(slot) => self.station.result.stack = stack,
            _ => self.inventory.set_slot(
                player_slot_from(slot, self.station.kind.player_start()),
                stack,
            ),
        }
    }

    fn is_result(&self, slot: usize) -> bool {
        slot == self.station.kind.inputs() && slot < self.station.kind.player_start()
    }

    fn can_take(&self, slot: usize) -> bool {
        !self.is_result(slot)
            || self.station.kind != StationKind::Anvil
            || self.inventory.creative()
            || self.station.available_levels >= self.station.result.price
    }

    fn accepts(&self, slot: usize, stack: &ItemStack) -> bool {
        if slot >= self.station.kind.inputs() {
            return !self.is_result(slot);
        }
        match self.station.kind {
            StationKind::Beacon => {
                glowberry_data::tags::item::BEACON_PAYMENT_ITEMS.contains(stack.item().0)
            }
            StationKind::Enchanting => slot != 1 || lapis(stack),
            StationKind::Anvil | StationKind::Stonecutter => true,
            StationKind::Smithing => self.station.smithing.accept(slot, stack.item()),
            StationKind::Cartography => {
                if slot == 0 {
                    crate::crafting::maps::id(stack).is_some()
                } else {
                    matches!(
                        stack.item().name(),
                        "minecraft:paper" | "minecraft:map" | "minecraft:glass_pane"
                    )
                }
            }
            StationKind::Loom => loom::accepts(slot, stack),
            StationKind::Grindstone => {
                !crate::enchantments::list(stack, repair::book(stack)).is_empty()
                    || stack
                        .integer_component(
                            "minecraft:max_damage",
                            stack.item().max_damage().map(i32::from),
                        )
                        .is_some()
            }
        }
    }

    fn limit(&self, slot: usize, stack: &ItemStack) -> i32 {
        if matches!(
            self.station.kind,
            StationKind::Enchanting | StationKind::Beacon
        ) && slot == 0
            || self.station.kind == StationKind::Grindstone && slot < 2
        {
            1
        } else {
            max_size(stack)
        }
    }
    fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        self.inventory.get_swap(button)
    }
    fn set_swap(&mut self, button: i8, stack: ItemStack) {
        self.inventory.set_swap(button, stack);
    }
    fn is_same_swap_slot(&self, slot: usize, button: i8) -> bool {
        (0..=8).contains(&button) && slot == self.station.kind.player_start() + 27 + button as usize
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
        let player_start = self.station.kind.player_start();
        let end = player_start + 36;
        let kind = self.station.kind;
        // A recognised input stays put when its own slot is full. Only
        // unrelated stacks switch between the backpack and the hotbar.
        let (range, reverse, fallback) = if slot < player_start {
            let backwards = matches!(kind, StationKind::Enchanting | StationKind::Beacon);
            (player_start..end, backwards, false)
        } else {
            match kind {
                StationKind::Enchanting if lapis(&moving) => (1..2, true, false),
                StationKind::Enchanting => (0..1, false, false),
                StationKind::Beacon if moving.count() != 1 => (0..0, false, true),
                StationKind::Stonecutter => {
                    if recipes::stonecutting(moving.item()).next().is_some() {
                        (0..1, false, false)
                    } else {
                        (0..0, false, true)
                    }
                }
                StationKind::Cartography | StationKind::Loom => {
                    let input = (0..kind.inputs()).find(|&i| self.accepts(i, &moving));
                    (input.map_or(0..0, |i| i..i + 1), false, input.is_none())
                }
                StationKind::Grindstone => {
                    let full = self.station.inputs[..2].iter().all(|s| !s.is_empty());
                    (0..2, false, full)
                }
                StationKind::Anvil => (0..2, false, false),
                StationKind::Smithing | StationKind::Beacon => (0..kind.inputs(), false, true),
            }
        };
        let mut moved = move_into(self, &mut moving, range, reverse);
        if !moved && fallback && slot >= player_start {
            let split = player_start + 27;
            let range = if slot < split {
                split..end
            } else {
                player_start..split
            };
            moved = move_into(self, &mut moving, range, false);
        }
        if moved {
            self.set(slot, moving);
            self.on_slot_changed(slot);
        }
    }

    fn on_slot_changed(&mut self, slot: usize) {
        if slot < self.station.kind.inputs() {
            self.station.recompute(self.inventory.creative());
            self.station.refresh_map(self.maps.as_deref_mut());
        }
    }

    fn result_quick_move_target(&self) -> Option<std::ops::Range<usize>> {
        let start = self.station.kind.player_start();
        (self.station.kind != StationKind::Enchanting).then_some(start..start + 36)
    }

    fn finish_result(
        &mut self,
        stack: ItemStack,
        mode: crate::inventory::TakeMode,
    ) -> Option<ItemStack> {
        if self.station.kind != StationKind::Cartography {
            return Some(stack);
        }
        crate::crafting::maps::finish(self.maps.as_deref_mut(), stack, mode, || {
            (9..45).any(|i| self.inventory.slot(i).is_empty())
        })
    }

    fn on_take_result(&mut self) {
        let station = &mut self.station;
        station.used = Some(match station.kind {
            StationKind::Anvil => {
                if station.result.material_count > 0 {
                    take(&mut station.inputs[1], station.result.material_count);
                } else if !station.result.rename_only {
                    station.inputs[1] = ItemStack::EMPTY;
                }
                let price = if self.inventory.creative() {
                    0
                } else {
                    station.result.price
                };
                Used::Anvil {
                    price,
                    pos: station.pos,
                }
            }
            StationKind::Grindstone => {
                let experience = repair::grind_xp(&station.inputs);
                station.inputs[1] = ItemStack::EMPTY;
                Used::Grindstone {
                    experience,
                    pos: station.pos,
                }
            }
            StationKind::Stonecutter => {
                return station.craft(1, "minecraft:ui.stonecutter.take_result");
            }
            StationKind::Cartography => {
                station.craft(2, "minecraft:ui.cartography_table.take_result");
                station.refresh_map(self.maps.as_deref_mut());
                return;
            }
            StationKind::Loom => return station.craft(2, "minecraft:ui.loom.take_result"),
            StationKind::Smithing => {
                let items = station
                    .inputs
                    .each_ref()
                    .map(|s| (!s.is_empty()).then(|| s.item()));
                if let Some((recipe, _)) = recipes::find_smithing_recipe(items) {
                    let book = self.inventory.recipe_book_mut();
                    book.crafted(
                        glowberry_data::recipe_book::book_recipe_at(recipe).id(),
                        &station.inputs,
                    );
                    book.award(recipe);
                }
                return station.craft(3, "minecraft:block.smithing_table.use");
            }
            StationKind::Enchanting | StationKind::Beacon => return,
        });
        station.inputs[0] = ItemStack::EMPTY;
        station.rename = None;
        station.result = repair::AnvilResult::default();
    }
}

#[cfg(test)]
mod tests;
