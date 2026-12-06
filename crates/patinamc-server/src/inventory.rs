//! A player's inventory, numbered the way the client's inventory screen
//! numbers it, and the bookkeeping that keeps the client's copy in step.
//!
//! Slots: 0 is the crafting result, 1 to 4 the crafting grid, 5 to 8 armour
//! (head to feet), 9 to 35 the main inventory, 36 to 44 the hotbar and 45 the
//! off hand.

use std::ops::Range;

use bytes::Bytes;
use patinamc_data::EquipmentSlot;
use patinamc_protocol::{
    encode,
    item::{Component, ComponentType, ComponentValue, HashedStack, ItemStack},
    packets::inventory::{
        ContainerClick, ContainerInput, ContainerSetContent, ContainerSetSlot, SetCursorItem,
    },
};

pub const SLOT_COUNT: usize = 46;
const RESULT: usize = 0;
const CRAFTING: Range<usize> = 1..5;
const ARMOUR: Range<usize> = 5..9;
const MAIN: Range<usize> = 9..36;
const HOTBAR: Range<usize> = 36..45;
pub const OFF_HAND: usize = 45;
/// The player's inventory screen is always open as container 0.
const CONTAINER: i32 = 0;
/// Where a click lands when it falls outside the window.
const OUTSIDE: i16 = -999;

/// What the client is believed to hold in a slot: a stack we sent, or the
/// hash of one it reported.
#[derive(Clone, Debug)]
enum Known {
    Stack(ItemStack),
    Hash(HashedStack),
}

impl Known {
    /// Whether the client's copy matches `stack`. A hash that matches turns
    /// into the stack, so the next check is cheap.
    fn agrees(&mut self, stack: &ItemStack) -> bool {
        let agrees = match self {
            Known::Stack(known) => same_stack(known, stack),
            // A component we can't hash counts as a mismatch: resending is safe.
            Known::Hash(hash) => hash.matches(stack).unwrap_or(false),
        };
        if agrees {
            *self = Known::Stack(stack.clone());
        }
        agrees
    }
}

/// A drag across slots in progress, spreading the carried stack.
#[derive(Debug)]
struct Drag {
    spread: Spread,
    slots: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spread {
    /// The stack split evenly (left drag).
    Evenly,
    /// One item per slot (right drag).
    One,
    /// A full stack per slot, out of nowhere (creative middle drag).
    Full,
}

pub struct Inventory {
    slots: [ItemStack; SLOT_COUNT],
    /// The stack on the cursor.
    carried: ItemStack,
    /// The hotbar slot in hand, 0 to 8.
    selected: usize,
    /// Bumped with every slot or content packet, so the client can tell
    /// when its clicks crossed with the server's changes.
    state_id: i32,
    known: [Known; SLOT_COUNT],
    known_carried: Known,
    drag: Option<Drag>,
    /// Creative players conjure stacks with pick block and middle click,
    /// and pick up items however full they are.
    pub creative: bool,
    /// Stacks thrown out of the inventory, for the game to drop in the world.
    pub thrown: Vec<ItemStack>,
}

/// Same item, same count, same components. Patches are interned, so equal
/// components share an allocation.
fn same_stack(a: &ItemStack, b: &ItemStack) -> bool {
    a.count() == b.count() && same_kind(a, b)
}

/// Same item and components, whatever the count. Empty stacks are all alike.
fn same_kind(a: &ItemStack, b: &ItemStack) -> bool {
    if a.is_empty() || b.is_empty() {
        return a.is_empty() && b.is_empty();
    }
    a.item() == b.item()
        && match (a.patch(), b.patch()) {
            (None, None) => true,
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        }
}

fn with_count(stack: &ItemStack, count: i32) -> ItemStack {
    ItemStack::new(stack.item(), count, stack.patch().cloned())
}

fn max_size(stack: &ItemStack) -> i32 {
    i32::from(stack.max_stack_size())
}

/// Takes up to `count` items off `stack`, returning them.
fn take(stack: &mut ItemStack, count: i32) -> ItemStack {
    let count = count.min(stack.count());
    let taken = with_count(stack, count);
    *stack = with_count(stack, stack.count() - count);
    taken
}

/// The slot a stack is worn in, from its `equippable` component.
fn equipment_slot(stack: &ItemStack) -> Option<EquipmentSlot> {
    let patched =
        ComponentType::from_name("minecraft:equippable").and_then(|kind| stack.patch()?.get(kind));
    match patched {
        None => stack.item().data().equipment_slot,
        Some(None) => None,
        // The record starts with the slot's network id.
        Some(Some(Component::Other(ComponentValue::Record(fields)))) => match fields.first() {
            Some(ComponentValue::VarInt(1)) => Some(EquipmentSlot::Feet),
            Some(ComponentValue::VarInt(2)) => Some(EquipmentSlot::Legs),
            Some(ComponentValue::VarInt(3)) => Some(EquipmentSlot::Chest),
            Some(ComponentValue::VarInt(4)) => Some(EquipmentSlot::Head),
            Some(ComponentValue::VarInt(5)) => Some(EquipmentSlot::Offhand),
            _ => None,
        },
        Some(Some(_)) => None,
    }
}

/// The armour slot a stack goes in, if it is armour a player can wear.
fn armour_slot(stack: &ItemStack) -> Option<usize> {
    match equipment_slot(stack)? {
        EquipmentSlot::Head => Some(5),
        EquipmentSlot::Chest => Some(6),
        EquipmentSlot::Legs => Some(7),
        EquipmentSlot::Feet => Some(8),
        _ => None,
    }
}

fn is_enchanted(stack: &ItemStack) -> bool {
    let kind = ComponentType::from_name("minecraft:enchantments");
    matches!(
        kind.and_then(|kind| stack.patch()?.get(kind)),
        Some(Some(Component::Enchantments(list))) if !list.is_empty()
    )
}

/// Whether `stack` may go in `slot` by a click.
fn accepts(slot: usize, stack: &ItemStack) -> bool {
    match slot {
        RESULT => false,
        s if ARMOUR.contains(&s) => armour_slot(stack) == Some(s),
        _ => true,
    }
}

/// How many of `stack` fit in `slot` at most.
fn limit(slot: usize, stack: &ItemStack) -> i32 {
    if ARMOUR.contains(&slot) {
        1
    } else {
        max_size(stack)
    }
}

impl Inventory {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| ItemStack::EMPTY),
            carried: ItemStack::EMPTY,
            selected: 0,
            state_id: 0,
            known: std::array::from_fn(|_| Known::Stack(ItemStack::EMPTY)),
            known_carried: Known::Stack(ItemStack::EMPTY),
            drag: None,
            creative: false,
            thrown: Vec::new(),
        }
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn main_hand(&self) -> &ItemStack {
        &self.slots[HOTBAR.start + self.selected]
    }

    pub fn off_hand(&self) -> &ItemStack {
        &self.slots[OFF_HAND]
    }

    pub fn slot(&self, slot: usize) -> &ItemStack {
        &self.slots[slot]
    }

    /// Fills slots from a player's saved data, before anything is sent.
    /// Slots outside the window and the crafting grid are ignored.
    pub fn restore(
        &mut self,
        items: impl IntoIterator<Item = (usize, ItemStack)>,
        selected: usize,
    ) {
        for (slot, stack) in items {
            if (CRAFTING.end..SLOT_COUNT).contains(&slot) {
                self.slots[slot] = stack;
            }
        }
        self.selected = selected.min(HOTBAR.len() - 1);
    }

    /// Closes the inventory screen as a player leaves: the cursor and the
    /// crafting grid go back into the inventory, as vanilla does. What
    /// doesn't fit is thrown.
    pub fn close(&mut self) {
        let carried = std::mem::take(&mut self.carried);
        self.add_or_throw(carried);
        for slot in CRAFTING {
            let stack = std::mem::take(&mut self.slots[slot]);
            self.add_or_throw(stack);
        }
        self.slots[RESULT] = ItemStack::EMPTY;
    }

    /// Empties every slot a player drops on death, the main inventory first
    /// (hotbar, then the rest), then armour and the off hand.
    pub fn take_all(&mut self) -> Vec<ItemStack> {
        let mut taken = Vec::new();
        for slot in HOTBAR.chain(MAIN).chain(ARMOUR.rev()).chain([OFF_HAND]) {
            let stack = std::mem::take(&mut self.slots[slot]);
            if !stack.is_empty() {
                taken.push(stack);
            }
        }
        taken.extend(self.close_leftovers());
        taken
    }

    /// The cursor and crafting grid, emptied.
    fn close_leftovers(&mut self) -> Vec<ItemStack> {
        let mut taken = vec![std::mem::take(&mut self.carried)];
        taken.extend(CRAFTING.map(|slot| std::mem::take(&mut self.slots[slot])));
        self.slots[RESULT] = ItemStack::EMPTY;
        taken.retain(|stack| !stack.is_empty());
        taken
    }

    /// Takes `count` items out of a hand after they were used, as placing a
    /// block does. Creative players keep theirs.
    pub fn consume(&mut self, off_hand: bool, count: i32) {
        if self.creative {
            return;
        }
        let slot = if off_hand {
            OFF_HAND
        } else {
            HOTBAR.start + self.selected
        };
        take(&mut self.slots[slot], count);
    }

    /// Replaces the stack in the main hand, as wearing a tool down does.
    pub fn set_main_hand(&mut self, stack: ItemStack) {
        self.slots[HOTBAR.start + self.selected] = stack;
    }

    fn next_state_id(&mut self) -> i32 {
        self.state_id = (self.state_id + 1) & 0x7FFF;
        self.state_id
    }

    /// Sends the whole inventory, and forgets what the client had.
    pub fn send_all(&mut self, send: &mut impl FnMut(Bytes)) {
        let state_id = self.next_state_id();
        send(encode(&ContainerSetContent {
            container_id: CONTAINER,
            state_id,
            items: &self.slots,
            carried_item: &self.carried,
        }));
        self.known = std::array::from_fn(|i| Known::Stack(self.slots[i].clone()));
        self.known_carried = Known::Stack(self.carried.clone());
    }

    /// Sends whatever changed since the client last heard.
    pub fn send_changes(&mut self, send: &mut impl FnMut(Bytes)) {
        for slot in 0..SLOT_COUNT {
            if self.known[slot].agrees(&self.slots[slot]) {
                continue;
            }
            let state_id = self.next_state_id();
            send(encode(&ContainerSetSlot {
                container_id: CONTAINER,
                state_id,
                slot: slot as i16,
                item: &self.slots[slot],
            }));
            self.known[slot] = Known::Stack(self.slots[slot].clone());
        }
        if !self.known_carried.agrees(&self.carried) {
            send(encode(&SetCursorItem(&self.carried)));
            self.known_carried = Known::Stack(self.carried.clone());
        }
    }

    /// A creative player puts a stack straight into a slot, or throws it
    /// with a slot below 0. Returns false if the slot or stack is invalid.
    pub fn set_creative(
        &mut self,
        slot: i16,
        stack: ItemStack,
        send: &mut impl FnMut(Bytes),
    ) -> bool {
        let valid_stack = stack.is_empty() || stack.count() <= max_size(&stack);
        let Ok(slot) = usize::try_from(slot) else {
            if valid_stack && !stack.is_empty() {
                self.thrown.push(stack);
                return true;
            }
            return false;
        };
        if !(1..SLOT_COUNT).contains(&slot) || !valid_stack {
            return false;
        }
        // The client already shows it, so only other changes go back.
        self.known[slot] = Known::Stack(stack.clone());
        self.slots[slot] = stack;
        self.send_changes(send);
        true
    }

    /// Selects a hotbar slot. Returns false for anything outside 0 to 8.
    pub fn select(&mut self, slot: i16) -> bool {
        match usize::try_from(slot) {
            Ok(slot) if slot < HOTBAR.len() => {
                self.selected = slot;
                true
            }
            _ => false,
        }
    }

    /// Takes one item, or the whole stack, out of the hand to throw. The
    /// client already took it, so nothing is sent back.
    pub fn drop_from_hand(&mut self, all: bool) -> ItemStack {
        if self.slots[HOTBAR.start + self.selected].is_empty() {
            return ItemStack::EMPTY;
        }
        let slot = HOTBAR.start + self.selected;
        let count = if all { self.slots[slot].count() } else { 1 };
        let dropped = take(&mut self.slots[slot], count);
        self.known[slot] = Known::Stack(self.slots[slot].clone());
        dropped
    }

    /// Swaps the stacks in the two hands.
    pub fn swap_hands(&mut self) {
        self.slots.swap(HOTBAR.start + self.selected, OFF_HAND);
    }

    /// Pick block: select the hotbar slot holding `stack`, or bring it to the
    /// hotbar from the main inventory, or (creative) conjure one up. Returns
    /// the selected slot afterwards.
    pub fn pick(&mut self, stack: ItemStack) -> usize {
        // The hotbar comes first, then the main inventory.
        let found = HOTBAR
            .chain(MAIN)
            .find(|&slot| same_kind(&self.slots[slot], &stack));
        match found {
            Some(slot) if HOTBAR.contains(&slot) => self.selected = slot - HOTBAR.start,
            Some(slot) => {
                self.selected = self.hotbar_slot_to_replace();
                self.slots.swap(slot, HOTBAR.start + self.selected);
            }
            None if !self.creative => {}
            None => {
                self.selected = self.hotbar_slot_to_replace();
                let hand = HOTBAR.start + self.selected;
                if !self.slots[hand].is_empty()
                    && let Some(free) = HOTBAR.chain(MAIN).find(|&s| self.slots[s].is_empty())
                {
                    self.slots.swap(hand, free);
                }
                self.slots[hand] = stack;
            }
        }
        self.selected
    }

    /// The hotbar slot pick block fills: the first empty one from the
    /// selected slot onwards, else the first not enchanted, else the selected.
    fn hotbar_slot_to_replace(&self) -> usize {
        let from_selected = (0..9).map(|i| (self.selected + i) % 9);
        let hotbar = |i: usize| &self.slots[HOTBAR.start + i];
        from_selected
            .clone()
            .find(|&i| hotbar(i).is_empty())
            .or_else(|| from_selected.clone().find(|&i| !is_enchanted(hotbar(i))))
            .unwrap_or(self.selected)
    }

    /// A click in the inventory screen. Applies it, takes the client's word
    /// for what it now shows, then corrects anything that differs. Returns
    /// false if the click was ignored as invalid.
    pub fn click(&mut self, click: &ContainerClick, send: &mut impl FnMut(Bytes)) -> bool {
        if click.container_id != CONTAINER {
            return false;
        }
        let slot = click.slot;
        if slot != -1 && slot != OUTSIDE && !(0..SLOT_COUNT as i16).contains(&slot) {
            return false;
        }
        let stale = click.state_id != self.state_id;
        let slot = usize::try_from(slot).ok();
        match click.input {
            ContainerInput::QuickCraft => self.drag(slot, click.button),
            // Any other click during a drag only cancels the drag.
            _ if self.drag.take().is_some() => {}
            ContainerInput::Pickup => self.pickup(slot, click.slot == OUTSIDE, click.button),
            ContainerInput::QuickMove => {
                if let Some(slot) = slot {
                    self.quick_move(slot);
                }
            }
            ContainerInput::Swap => self.swap(slot, click.button),
            ContainerInput::Clone => self.clone_full(slot),
            ContainerInput::Throw => self.throw(slot, click.button),
            ContainerInput::PickupAll => self.gather(slot, click.button),
        }
        for (&slot, hash) in &click.changed_slots {
            if let Ok(slot) = usize::try_from(slot)
                && slot < SLOT_COUNT
            {
                self.known[slot] = Known::Hash(hash.clone());
            }
        }
        self.known_carried = Known::Hash(click.carried_item.clone());
        if stale {
            self.send_all(send);
        } else {
            self.send_changes(send);
        }
        true
    }

    /// Left (button 0) or right (button 1) click: pick up, put down, merge
    /// or swap with the cursor.
    fn pickup(&mut self, slot: Option<usize>, outside: bool, button: i8) {
        let whole = button == 0;
        if outside {
            let count = if whole { self.carried.count() } else { 1 };
            let thrown = take(&mut self.carried, count);
            if !thrown.is_empty() {
                self.thrown.push(thrown);
            }
            return;
        }
        let Some(slot) = slot else { return };
        let mut carried = std::mem::take(&mut self.carried);
        let mut target = std::mem::take(&mut self.slots[slot]);
        if target.is_empty() {
            if !carried.is_empty() && accepts(slot, &carried) {
                let count = if whole { carried.count() } else { 1 };
                let count = count.min(limit(slot, &carried));
                target = take(&mut carried, count);
            }
        } else if carried.is_empty() {
            // Right click takes the bigger half.
            let count = if whole {
                target.count()
            } else {
                (target.count() + 1) / 2
            };
            carried = take(&mut target, count);
        } else if accepts(slot, &carried) {
            if same_kind(&target, &carried) {
                let room = limit(slot, &carried) - target.count();
                let count = if whole { carried.count() } else { 1 }.min(room).max(0);
                let moved = take(&mut carried, count);
                target = with_count(&target, target.count() + moved.count());
            } else if carried.count() <= limit(slot, &carried) {
                std::mem::swap(&mut target, &mut carried);
            }
        } else if same_kind(&target, &carried) {
            // A slot that won't take the stack still gives to it.
            let room = max_size(&carried) - carried.count();
            let moved = take(&mut target, room.max(0));
            carried = with_count(&carried, carried.count() + moved.count());
        }
        self.slots[slot] = target;
        self.carried = carried;
    }

    /// Shift click: send the stack to the other part of the inventory.
    fn quick_move(&mut self, slot: usize) {
        let stack = self.slots[slot].clone();
        if stack.is_empty() {
            return;
        }
        let armour = armour_slot(&stack).filter(|&s| self.slots[s].is_empty());
        let off_hand = equipment_slot(&stack) == Some(EquipmentSlot::Offhand)
            && self.slots[OFF_HAND].is_empty();
        let (targets, backwards) = match slot {
            RESULT => (9..45, true),
            s if CRAFTING.contains(&s) || ARMOUR.contains(&s) => (9..45, false),
            _ if armour.is_some() => {
                let to = armour.unwrap_or(5);
                (to..to + 1, false)
            }
            _ if off_hand => (OFF_HAND..OFF_HAND + 1, false),
            s if MAIN.contains(&s) => (HOTBAR, false),
            s if HOTBAR.contains(&s) => (MAIN, false),
            _ => (9..45, false),
        };
        let mut moving = std::mem::take(&mut self.slots[slot]);
        let before = moving.count();
        self.move_into(&mut moving, targets, backwards);
        let moved = moving.count() != before;
        self.slots[slot] = moving;
        // Armour that stacks (carved pumpkins) fills the armour slot with
        // one, then the rest moves on as usual.
        if moved && !self.slots[slot].is_empty() {
            self.quick_move(slot);
        }
    }

    /// Moves as much of `stack` as fits into `range`: onto matching stacks
    /// first, then into the first empty slot that takes it.
    fn move_into(&mut self, stack: &mut ItemStack, range: Range<usize>, backwards: bool) {
        let order: Vec<usize> = if backwards {
            range.rev().collect()
        } else {
            range.collect()
        };
        for &slot in &order {
            if stack.is_empty() {
                return;
            }
            let target = &self.slots[slot];
            if !target.is_empty() && same_kind(target, stack) {
                let room = max_size(stack).min(limit(slot, stack)) - target.count();
                if room > 0 {
                    let moved = take(stack, room);
                    let target = &mut self.slots[slot];
                    *target = with_count(target, target.count() + moved.count());
                }
            }
        }
        for &slot in &order {
            if stack.is_empty() {
                return;
            }
            if self.slots[slot].is_empty() && accepts(slot, stack) {
                let count = limit(slot, stack);
                self.slots[slot] = take(stack, count);
                return;
            }
        }
    }

    /// A number key (button 0 to 8) or the off-hand key (button 40) over a
    /// slot: swap that slot with the hotbar slot or off hand.
    fn swap(&mut self, slot: Option<usize>, button: i8) {
        let other = match button {
            0..=8 => HOTBAR.start + button as usize,
            40 => OFF_HAND,
            _ => return,
        };
        let Some(slot) = slot else { return };
        let mut held = std::mem::take(&mut self.slots[other]);
        let mut target = std::mem::take(&mut self.slots[slot]);
        if held.is_empty() {
            std::mem::swap(&mut held, &mut target);
        } else if accepts(slot, &held) {
            let limit = limit(slot, &held);
            if held.count() <= limit {
                std::mem::swap(&mut held, &mut target);
            } else if target.is_empty() {
                target = take(&mut held, limit);
            } else {
                // Too many to swap whole: part goes in, the old stack finds room.
                let displaced = std::mem::replace(&mut target, take(&mut held, limit));
                self.slots[other] = held;
                self.slots[slot] = target;
                self.add_or_throw(displaced);
                return;
            }
        }
        self.slots[other] = held;
        self.slots[slot] = target;
    }

    /// Adds a stack as vanilla's inventory does when picking up: onto the
    /// first stack with room (the hand, the off hand, then the inventory from
    /// the hotbar on), else into the first empty slot, until it is used up
    /// or nothing more fits. A damaged item only goes into an empty slot.
    /// Returns what didn't fit. A creative player who had no room at all
    /// takes the stack anyway, and it vanishes.
    pub fn add(&mut self, mut stack: ItemStack) -> ItemStack {
        let original = stack.count();
        let damaged = stack
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0)
            > 0
            && stack.item().max_damage().is_some();
        loop {
            let before = stack.count();
            if stack.is_empty() {
                return ItemStack::EMPTY;
            }
            let hand = HOTBAR.start + self.selected;
            let with_room = |inventory: &Self, slot: usize| {
                let target = &inventory.slots[slot];
                !target.is_empty() && same_kind(target, &stack) && target.count() < max_size(target)
            };
            let merge = if damaged {
                None
            } else {
                [hand, OFF_HAND]
                    .into_iter()
                    .chain(HOTBAR.chain(MAIN))
                    .find(|&slot| with_room(self, slot))
            };
            if let Some(slot) = merge {
                let room = max_size(&stack) - self.slots[slot].count();
                let moved = take(&mut stack, room);
                let target = &mut self.slots[slot];
                *target = with_count(target, target.count() + moved.count());
            } else if let Some(free) = HOTBAR.chain(MAIN).find(|&s| self.slots[s].is_empty()) {
                let count = if damaged {
                    stack.count()
                } else {
                    max_size(&stack)
                };
                self.slots[free] = take(&mut stack, count);
            }
            if stack.count() == before {
                break;
            }
        }
        if self.creative && stack.count() == original {
            ItemStack::EMPTY
        } else {
            stack
        }
    }

    fn add_or_throw(&mut self, stack: ItemStack) {
        let left = self.add(stack);
        if !left.is_empty() {
            self.thrown.push(left);
        }
    }

    /// Creative middle click: a full stack of the slot's item on the cursor.
    fn clone_full(&mut self, slot: Option<usize>) {
        if let Some(slot) = slot
            && self.creative
            && self.carried.is_empty()
            && !self.slots[slot].is_empty()
        {
            let stack = &self.slots[slot];
            self.carried = with_count(stack, max_size(stack));
        }
    }

    /// Q over a slot: one item (button 0) or the stack (button 1) thrown.
    fn throw(&mut self, slot: Option<usize>, button: i8) {
        if let Some(slot) = slot
            && self.carried.is_empty()
            && slot != RESULT
        {
            let count = if button == 0 {
                1
            } else {
                self.slots[slot].count()
            };
            let thrown = take(&mut self.slots[slot], count);
            if !thrown.is_empty() {
                self.thrown.push(thrown);
            }
        }
    }

    /// Double click: gather matching items onto the cursor, from the first
    /// slot (button 0) or the last. Part stacks go first, full ones after.
    fn gather(&mut self, slot: Option<usize>, button: i8) {
        let Some(slot) = slot else { return };
        if self.carried.is_empty() || !self.slots[slot].is_empty() {
            return;
        }
        let order: Vec<usize> = if button == 0 {
            (0..SLOT_COUNT).collect()
        } else {
            (0..SLOT_COUNT).rev().collect()
        };
        let full = max_size(&self.carried);
        // Part stacks first, so full ones are only broken into if needed.
        for skip_full in [true, false] {
            for &from in &order {
                let source = &self.slots[from];
                if self.carried.count() >= full
                    || from == RESULT
                    || !same_kind(source, &self.carried)
                    || skip_full && source.count() == full
                {
                    continue;
                }
                let moved = take(&mut self.slots[from], full - self.carried.count());
                self.carried = with_count(&self.carried, self.carried.count() + moved.count());
            }
        }
    }

    /// One packet of a drag. The button's low bits say start (0), add a
    /// slot (1) or finish (2); the next two say how to spread.
    fn drag(&mut self, slot: Option<usize>, button: i8) {
        let stage = button & 3;
        let spread = match (button >> 2) & 3 {
            0 => Spread::Evenly,
            1 => Spread::One,
            2 if self.creative => Spread::Full,
            _ => {
                self.drag = None;
                return;
            }
        };
        if self.carried.is_empty() {
            self.drag = None;
            return;
        }
        match (stage, &mut self.drag) {
            (0, None) => {
                self.drag = Some(Drag {
                    spread,
                    slots: Vec::new(),
                });
            }
            (1, Some(drag)) => {
                let Some(slot) = slot else { return };
                let target = &self.slots[slot];
                let fits = target.is_empty()
                    || same_kind(target, &self.carried)
                        && target.count() <= max_size(&self.carried);
                let enough =
                    drag.spread == Spread::Full || self.carried.count() > drag.slots.len() as i32;
                if fits
                    && enough
                    && slot != RESULT
                    && accepts(slot, &self.carried)
                    && !drag.slots.contains(&slot)
                {
                    drag.slots.push(slot);
                }
            }
            (2, Some(_)) => {
                let Some(drag) = self.drag.take() else { return };
                self.finish_drag(drag);
            }
            _ => self.drag = None,
        }
    }

    fn finish_drag(&mut self, drag: Drag) {
        match drag.slots[..] {
            [] => return,
            // A drag over one slot is a plain click on it.
            [slot] => {
                let button = if drag.spread == Spread::Evenly { 0 } else { 1 };
                return self.pickup(Some(slot), false, button);
            }
            _ => {}
        }
        let source = self.carried.clone();
        let share = match drag.spread {
            Spread::Evenly => source.count() / drag.slots.len() as i32,
            Spread::One => 1,
            Spread::Full => max_size(&source),
        };
        let mut left = source.count();
        for &slot in &drag.slots {
            let target = &self.slots[slot];
            let fits = target.is_empty()
                || same_kind(target, &source) && target.count() <= max_size(&source);
            let enough = drag.spread == Spread::Full || source.count() >= drag.slots.len() as i32;
            if !fits || !enough || !accepts(slot, &source) {
                continue;
            }
            let before = target.count();
            let cap = max_size(&source).min(limit(slot, &source));
            let after = (share + before).min(cap);
            left -= after - before;
            self.slots[slot] = with_count(&source, after);
        }
        self.carried = with_count(&source, left);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use patinamc_data::{ItemId, packets::play::clientbound};

    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    /// A stack as its item and count, for comparing.
    fn look(stack: &ItemStack) -> Option<(ItemId, i32)> {
        (!stack.is_empty()).then(|| (stack.item(), stack.count()))
    }

    fn hash(stack: &ItemStack) -> HashedStack {
        HashedStack::from_stack(stack).unwrap()
    }

    /// The ids of the packets an action sent.
    fn sent(action: impl FnOnce(&mut dyn FnMut(Bytes))) -> Vec<i32> {
        let mut ids = Vec::new();
        action(&mut |body: Bytes| {
            // Every play packet id here fits in one varint byte.
            assert!(body[0] < 0x80);
            ids.push(i32::from(body[0]));
        });
        ids
    }

    /// An inventory the client has just been sent, at state id 1.
    fn joined() -> Inventory {
        let mut inventory = Inventory::new();
        assert_eq!(
            sent(|send| inventory.send_all(&mut |b| send(b))),
            [clientbound::CONTAINER_SET_CONTENT]
        );
        inventory
    }

    fn click(
        input: ContainerInput,
        slot: i16,
        button: i8,
        changed: &[(i16, &ItemStack)],
        carried: &ItemStack,
    ) -> ContainerClick {
        ContainerClick {
            container_id: 0,
            state_id: 1,
            slot,
            button,
            input,
            changed_slots: changed
                .iter()
                .map(|&(slot, stack)| (slot, hash(stack)))
                .collect::<BTreeMap<_, _>>(),
            carried_item: hash(carried),
        }
    }

    #[test]
    fn creative_slots_take_valid_stacks_without_an_echo() {
        let mut inventory = joined();
        let mut set = |slot, stack| {
            let mut ok = false;
            let ids = sent(|send| ok = inventory.set_creative(slot, stack, &mut |b| send(b)));
            assert!(ids.is_empty());
            ok
        };
        assert!(set(36, stack("stone", 64)));
        // The crafting result and stacks over their size are refused.
        assert!(!set(0, stack("stone", 1)));
        assert!(!set(37, stack("stone", 65)));
        assert!(!set(37, stack("diamond_sword", 2)));
        assert_eq!(look(inventory.main_hand()), look(&stack("stone", 64)));
    }

    #[test]
    fn right_click_picks_up_the_bigger_half() {
        let mut inventory = joined();
        inventory.slots[9] = stack("stone", 5);
        inventory.known[9] = Known::Stack(stack("stone", 5));
        let left = stack("stone", 2);
        let carried = stack("stone", 3);
        let click = click(ContainerInput::Pickup, 9, 1, &[(9, &left)], &carried);
        // The client predicted the same result, so nothing needs correcting.
        assert!(sent(|send| assert!(inventory.click(&click, &mut |b| send(b)))).is_empty());
        assert_eq!(look(&inventory.slots[9]), look(&left));
        assert_eq!(look(&inventory.carried), look(&carried));
    }

    #[test]
    fn a_stale_click_resends_everything() {
        let mut inventory = joined();
        let mut stale = click(ContainerInput::Pickup, 9, 0, &[], &ItemStack::EMPTY);
        stale.state_id = 0;
        let ids = sent(|send| assert!(inventory.click(&stale, &mut |b| send(b))));
        assert_eq!(ids, [clientbound::CONTAINER_SET_CONTENT]);
    }

    #[test]
    fn a_wrong_prediction_is_corrected_slot_by_slot() {
        let mut inventory = joined();
        inventory.slots[9] = stack("stone", 5);
        inventory.known[9] = Known::Stack(stack("stone", 5));
        // The client thinks the left click left two behind.
        let click = click(
            ContainerInput::Pickup,
            9,
            0,
            &[(9, &stack("stone", 2))],
            &stack("stone", 3),
        );
        let ids = sent(|send| assert!(inventory.click(&click, &mut |b| send(b))));
        assert_eq!(
            ids,
            [
                clientbound::CONTAINER_SET_SLOT,
                clientbound::SET_CURSOR_ITEM
            ]
        );
    }

    #[test]
    fn an_even_drag_shares_the_stack_and_keeps_the_rest() {
        let mut inventory = joined();
        inventory.carried = stack("stone", 64);
        inventory.known_carried = Known::Stack(stack("stone", 64));
        // Left drag: start, three slots, end.
        let mut steps = vec![(-999, 0)];
        steps.extend([(9, 1), (10, 1), (11, 1)]);
        steps.push((-999, 2));
        for (slot, button) in steps {
            let step = ContainerClick {
                changed_slots: BTreeMap::new(),
                carried_item: hash(&inventory.carried),
                ..click(
                    ContainerInput::QuickCraft,
                    slot,
                    button,
                    &[],
                    &ItemStack::EMPTY,
                )
            };
            inventory.click(&step, &mut |_| {});
        }
        let shares: Vec<_> = inventory.slots[9..12].iter().map(look).collect();
        assert_eq!(shares, [look(&stack("stone", 21)); 3]);
        assert_eq!(look(&inventory.carried), look(&stack("stone", 1)));
    }

    #[test]
    fn pick_block_prefers_the_hotbar_then_an_empty_slot() {
        let mut inventory = joined();
        inventory.creative = true;
        inventory.slots[HOTBAR.start + 3] = stack("stone", 1);
        assert_eq!(inventory.pick(stack("stone", 1)), 3);
        // From the selected slot onwards, the first empty one.
        assert_eq!(inventory.pick(stack("dirt", 1)), 4);
        assert_eq!(look(inventory.main_hand()), look(&stack("dirt", 1)));
        // Something in the main inventory swaps into the hotbar.
        inventory.slots[MAIN.start] = stack("glass", 1);
        assert_eq!(inventory.pick(stack("glass", 1)), 5);
        assert!(inventory.slots[MAIN.start].is_empty());
    }

    #[test]
    fn pickups_fill_the_hand_then_the_first_free_slot() {
        let mut inventory = joined();
        inventory.slots[HOTBAR.start + 2] = stack("stone", 60);
        inventory.slots[MAIN.start] = stack("stone", 10);
        // The selected slot is 0 and empty, so the first stack with room fills first.
        assert!(inventory.add(stack("stone", 20)).is_empty());
        assert_eq!(inventory.slots[HOTBAR.start + 2].count(), 64);
        assert_eq!(inventory.slots[MAIN.start].count(), 26);
        // A full inventory leaves the rest, unless the player is creative.
        for slot in HOTBAR.chain(MAIN) {
            inventory.slots[slot] = stack("dirt", 64);
        }
        assert_eq!(inventory.add(stack("stone", 5)).count(), 5);
        inventory.creative = true;
        assert!(inventory.add(stack("stone", 5)).is_empty());
    }

    #[test]
    fn survival_players_cannot_conjure_stacks() {
        let mut inventory = joined();
        assert_eq!(inventory.pick(stack("stone", 1)), 0);
        assert!(inventory.main_hand().is_empty());
        inventory.slots[MAIN.start] = stack("stone", 3);
        let middle = click(
            ContainerInput::Clone,
            MAIN.start as i16,
            2,
            &[],
            &ItemStack::EMPTY,
        );
        inventory.click(&middle, &mut |_| {});
        assert!(inventory.carried.is_empty());
    }
}
