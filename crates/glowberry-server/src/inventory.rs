//! A player's inventory, numbered the way the client's inventory screen
//! numbers it, and the container click and sync engine shared by the player
//! inventory and any open container menu.
//!
//! Player inventory slots: 0 is the crafting result, 1 to 4 the crafting grid,
//! 5 to 8 armour (head to feet), 9 to 35 the main inventory, 36 to 44 the
//! hotbar and 45 the off hand.

pub(crate) mod bundle;
pub(crate) mod equipment;
use std::ops::Range;

use bytes::Bytes;
use glowberry_data::{EquipmentSlot, recipe_book::BookRecipe};
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType, ComponentValue, HashedStack, ItemStack},
    packets::inventory::{
        ContainerClick, ContainerInput, ContainerSetContent, ContainerSetSlot, SetCursorItem,
        SetPlayerInventory,
    },
};

use crate::recipe_book::{Grid, Placed, Pockets, RecipeBook};

pub const SLOT_COUNT: usize = 46;
pub const RESULT: usize = 0;
pub const CRAFTING: Range<usize> = 1..5;
pub const ARMOUR: Range<usize> = 5..9;
pub const MAIN: Range<usize> = 9..36;
pub const HOTBAR: Range<usize> = 36..45;
pub const OFF_HAND: usize = 45;
/// The player's inventory screen is always open as container 0.
pub const PLAYER_CONTAINER: i32 = 0;
/// Where a click lands when it falls outside the window.
const OUTSIDE: i16 = -999;

/// What the client is believed to hold in a slot: a stack we sent, or the
/// hash of one it reported.
#[derive(Clone, Debug)]
pub enum Known {
    Stack(ItemStack),
    Hash(HashedStack),
    /// The client highlighted a stack in this preview. Replacing the slot clears it.
    Selected(ItemStack, usize),
}

impl Known {
    /// Whether the client's copy matches `stack`. A hash that matches turns
    /// into the stack, so the next check is cheap.
    fn agrees(&mut self, stack: &ItemStack) -> bool {
        let agrees = match self {
            Known::Selected(known, _) => return same_stack(known, stack),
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
pub struct Drag {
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

/// Per-menu client synchronisation and drag state, parameterised by slot storage
/// so the player's own inventory stays inline (no heap) while open containers
/// can size their slice to the menu.
pub struct MenuSync<S> {
    pub container_id: i32,
    pub state_id: i32,
    pub known: S,
    pub known_carried: Known,
    pub drag: Option<Drag>,
}

impl<S: AsMut<[Known]>> MenuSync<S> {
    pub fn new(container_id: i32, known: S) -> Self {
        Self {
            container_id,
            state_id: 0,
            known,
            known_carried: Known::Stack(ItemStack::EMPTY),
            drag: None,
        }
    }

    pub(crate) fn select_bundle(&mut self, slot: i32, index: i32) {
        let Some(known) = self.known.as_mut().get_mut(slot as usize) else {
            return;
        };
        let (Known::Stack(stack) | Known::Selected(stack, _)) = known else {
            return;
        };
        let Some(items) = bundle::contents(stack) else {
            return;
        };
        if index == -1 {
            *known = Known::Stack(stack.clone());
        } else if (index as usize) < items.len() {
            *known = Known::Selected(stack.clone(), index as usize);
        }
    }

    pub fn next_state_id(&mut self) -> i32 {
        self.state_id = (self.state_id + 1) & 0x7FFF;
        self.state_id
    }

    /// Sends every slot and the cursor stack, forgetting what the client had.
    pub fn send_all<M: MenuSlots + ?Sized>(
        &mut self,
        menu: &M,
        carried: &ItemStack,
        send: &mut impl FnMut(Bytes),
    ) {
        let state_id = self.next_state_id();
        let items: Vec<ItemStack> = (0..menu.len()).map(|i| menu.get(i).clone()).collect();
        send(encode(&ContainerSetContent {
            container_id: self.container_id,
            state_id,
            items: &items,
            carried_item: carried,
        }));
        for (known, stack) in self.known.as_mut().iter_mut().zip(items) {
            *known = Known::Stack(stack);
        }
        self.known_carried = Known::Stack(carried.clone());
    }

    /// Sends whatever changed since the client last heard.
    pub fn send_changes<M: MenuSlots + ?Sized>(
        &mut self,
        menu: &M,
        carried: &ItemStack,
        send: &mut impl FnMut(Bytes),
    ) {
        let len = menu.len();
        for slot in 0..len {
            let stack = menu.get(slot);
            if self.known.as_mut()[slot].agrees(stack) {
                continue;
            }
            let state_id = self.next_state_id();
            send(encode(&ContainerSetSlot {
                container_id: self.container_id,
                state_id,
                slot: slot as i16,
                item: stack,
            }));
            self.known.as_mut()[slot] = Known::Stack(stack.clone());
        }
        if !self.known_carried.agrees(carried) {
            send(encode(&SetCursorItem(carried)));
            self.known_carried = Known::Stack(carried.clone());
        }
    }

    /// Applies one `ContainerClick` to `menu` and `carried`, takes the client's
    /// hashes for what it predicted, then corrects any mismatch (or resends the
    /// whole menu if the state id was stale).
    pub fn click<M: MenuSlots + ?Sized>(
        &mut self,
        menu: &mut M,
        carried: &mut ItemStack,
        click: &ContainerClick,
        send: &mut impl FnMut(Bytes),
    ) -> ClickResult {
        let mut result = ClickResult::default();
        if click.container_id != self.container_id {
            return result;
        }
        let slot = click.slot;
        let len = menu.len() as i16;
        if slot != -1 && slot != OUTSIDE && !(0..len).contains(&slot) {
            return result;
        }
        let stale = click.state_id != self.state_id;
        let slot = usize::try_from(slot).ok();
        let selected = if let Some(i) = slot
            && let Known::Selected(stack, index) = &self.known.as_mut()[i]
            && same_stack(stack, menu.get(i))
        {
            *index
        } else {
            0
        };
        match click.input {
            ContainerInput::QuickCraft => drag(
                menu,
                &mut result,
                carried,
                &mut self.drag,
                slot,
                click.button,
            ),
            // Any other click during a drag only cancels the drag.
            _ if self.drag.take().is_some() => {}
            ContainerInput::Pickup => pickup(
                menu,
                &mut result,
                carried,
                slot,
                selected,
                click.slot == OUTSIDE,
                click.button,
            ),
            ContainerInput::QuickMove => {
                if let Some(slot) = slot {
                    quick_move(menu, &mut result, slot);
                }
            }
            ContainerInput::Swap => swap(menu, &mut result, slot, click.button),
            ContainerInput::Clone => clone_full(menu, carried, slot),
            ContainerInput::Throw => throw(menu, &mut result, carried, slot, click.button),
            ContainerInput::PickupAll => gather(menu, carried, slot, click.button),
        }
        let known = self.known.as_mut();
        for (&slot, hash) in &click.changed_slots {
            if let Ok(slot) = usize::try_from(slot)
                && slot < known.len()
            {
                known[slot] = Known::Hash(hash.clone());
            }
        }
        self.known_carried = Known::Hash(click.carried_item.clone());
        if stale {
            self.send_all(menu, carried, send);
        } else {
            self.send_changes(menu, carried, send);
        }
        result.handled = true;
        result
    }
}

/// A shift-click can take several stacks, all of the same item.
#[derive(Debug, Default, PartialEq)]
pub struct ClickResult {
    pub handled: bool,
    pub sound: Option<&'static str>,
    pub empty_craft: bool,
    pub output: Option<(glowberry_data::ItemId, i32)>,
    pub furnace: Option<glowberry_protocol::packets::block::BlockPos>,
}

impl ClickResult {
    fn take(
        &mut self,
        menu: &mut (impl MenuSlots + ?Sized),
        item: glowberry_data::ItemId,
        count: i32,
    ) {
        let output = self.output.get_or_insert((item, 0));
        debug_assert_eq!(output.0, item);
        output.1 = output.1.saturating_add(count);
        menu.on_take_result();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TakeMode {
    Single,
    Merge,
    QuickMove,
}

/// Slot operations for any container menu (player inventory, crafting table,
/// chest, barrel). Implementing this lets every vanilla click mode run through
/// one implementation.
pub trait MenuSlots {
    fn len(&self) -> usize;
    fn get(&self, slot: usize) -> &ItemStack;
    fn set(&mut self, slot: usize, stack: ItemStack);

    /// Whether `slot` is a crafting result slot: items cannot be placed into
    /// it, taking from it takes the whole stack at once, and taking consumes
    /// ingredients via [`on_take_result`].
    fn is_result(&self, _slot: usize) -> bool {
        false
    }

    /// Whether a double click can gather items from this slot.
    fn can_gather(&self, slot: usize) -> bool {
        !self.is_result(slot)
    }

    /// Whether `stack` may be placed into `slot` by a click.
    fn can_take(&self, _slot: usize) -> bool {
        true
    }

    fn accepts(&self, slot: usize, _stack: &ItemStack) -> bool {
        !self.is_result(slot)
    }

    /// Maximum count of `stack` that fits in `slot`.
    fn limit(&self, _slot: usize, stack: &ItemStack) -> i32 {
        max_size(stack)
    }

    /// Reads the player's hotbar slot (button 0..=8) or off hand (button 40)
    /// for a Swap click, returning `None` for any other button.
    fn get_swap(&self, button: i8) -> Option<&ItemStack>;

    /// Writes the player's hotbar slot (button 0..=8) or off hand (button 40).
    fn set_swap(&mut self, button: i8, stack: ItemStack);

    /// Whether menu slot `slot` aliases the same underlying storage as swap
    /// `button`, in which case swapping them is a no-op.
    fn is_same_swap_slot(&self, _slot: usize, _button: i8) -> bool {
        false
    }

    /// Puts `stack` into the player's inventory, or throws whatever didn't fit.
    fn add_or_throw(&mut self, stack: ItemStack);

    /// Throws `stack` into the world.
    fn throw(&mut self, stack: ItemStack);

    /// Whether the clicking player is in creative mode.
    fn creative(&self) -> bool;

    /// Menu-specific shift-click routing for a non-empty, non-result slot.
    fn quick_move_slot(&mut self, slot: usize);

    /// Destination range for shift-clicking the crafting result slot, if this
    /// menu has one.
    fn result_quick_move_target(&self) -> Option<Range<usize>> {
        None
    }

    /// Called after a crafting result stack is taken from the result slot.
    /// Consumes ingredients from the grid and updates the result slot.
    fn on_take_result(&mut self) {}

    /// Finalise a preview once the result has somewhere to go. A failed
    /// map allocation must leave the paper and original map untouched.
    fn finish_result(&mut self, stack: ItemStack, _mode: TakeMode) -> Option<ItemStack> {
        Some(stack)
    }

    /// Called after a non-result slot changes, so crafting grids can update
    /// their result slot.
    fn on_slot_changed(&mut self, _slot: usize) {}
}

/// Same item, same count, same components.
pub fn same_stack(a: &ItemStack, b: &ItemStack) -> bool {
    a == b
}

/// Same item and components, whatever the count. Empty stacks are all alike.
pub fn same_kind(a: &ItemStack, b: &ItemStack) -> bool {
    a.same_kind(b)
}

pub fn with_count(stack: &ItemStack, count: i32) -> ItemStack {
    ItemStack::new(stack.item(), count, stack.patch().cloned())
}

pub fn max_size(stack: &ItemStack) -> i32 {
    i32::from(stack.max_stack_size())
}

/// Takes up to `count` items off `stack`, returning them.
pub fn take(stack: &mut ItemStack, count: i32) -> ItemStack {
    let count = count.min(stack.count());
    let taken = with_count(stack, count);
    *stack = with_count(stack, stack.count() - count);
    taken
}

/// Moves as much of `stack` as fits into `range`: onto matching stacks first,
/// then into the first empty slot that accepts it. Returns true if anything
/// moved.
pub fn move_into<M: MenuSlots + ?Sized>(
    menu: &mut M,
    stack: &mut ItemStack,
    range: Range<usize>,
    backwards: bool,
) -> bool {
    let before = stack.count();
    let order: Vec<usize> = if backwards {
        range.rev().collect()
    } else {
        range.collect()
    };
    for &slot in &order {
        if stack.is_empty() {
            return stack.count() != before;
        }
        let target = menu.get(slot);
        if !target.is_empty() && same_kind(target, stack) {
            let room = max_size(stack).min(menu.limit(slot, stack)) - target.count();
            if room > 0 {
                let moved = take(stack, room);
                let updated = with_count(target, target.count() + moved.count());
                menu.set(slot, updated);
                menu.on_slot_changed(slot);
            }
        }
    }
    for &slot in &order {
        if stack.is_empty() {
            return stack.count() != before;
        }
        if menu.get(slot).is_empty() && menu.accepts(slot, stack) {
            let count = menu.limit(slot, stack);
            let moved = take(stack, count);
            menu.set(slot, moved);
            menu.on_slot_changed(slot);
            return true;
        }
    }
    stack.count() != before
}

/// Left (button 0) or right (button 1) click: pick up, put down, merge or
/// swap with the cursor.
fn pickup<M: MenuSlots + ?Sized>(
    menu: &mut M,
    result: &mut ClickResult,
    carried: &mut ItemStack,
    slot: Option<usize>,
    selected: usize,
    outside: bool,
    button: i8,
) {
    if button != 0 && button != 1 {
        return;
    }
    let whole = button == 0;
    if outside {
        let count = if whole { carried.count() } else { 1 };
        let thrown = take(carried, count);
        if !thrown.is_empty() {
            menu.throw(thrown);
        }
        return;
    }
    let Some(slot) = slot else { return };
    if !menu.can_take(slot) {
        if whole
            && !menu.is_result(slot)
            && !menu.get(slot).is_empty()
            && bundle::contents(carried).is_some()
        {
            result.sound = Some("minecraft:item.bundle.insert_fail");
        }
        return;
    }
    if menu.is_result(slot) {
        let target = menu.get(slot).clone();
        if target.is_empty() {
            return;
        }
        let mode = if carried.is_empty() {
            TakeMode::Single
        } else if same_kind(&target, carried)
            && carried.count() + target.count() <= max_size(carried)
        {
            TakeMode::Merge
        } else {
            return;
        };
        let Some(target) = menu.finish_result(target, mode) else {
            return;
        };
        *carried = with_count(&target, carried.count() + target.count());
        menu.set(slot, ItemStack::EMPTY);
        result.take(menu, target.item(), target.count());
        return;
    }

    let mut cur = std::mem::take(carried);
    let mut target = menu.get(slot).clone();
    if bundle::click(menu, slot, &mut cur, &mut target, whole, selected, result) {
        // Both stacks are now ready for the usual slot notifications.
    } else if target.is_empty() {
        if !cur.is_empty() && menu.accepts(slot, &cur) {
            let count = if whole { cur.count() } else { 1 };
            let count = count.min(menu.limit(slot, &cur));
            target = take(&mut cur, count);
        }
    } else if cur.is_empty() {
        // Right click takes the bigger half.
        let count = if whole {
            target.count()
        } else {
            (target.count() + 1) / 2
        };
        cur = take(&mut target, count);
    } else if menu.accepts(slot, &cur) {
        if same_kind(&target, &cur) {
            let room = menu.limit(slot, &cur) - target.count();
            let count = if whole { cur.count() } else { 1 }.min(room).max(0);
            let moved = take(&mut cur, count);
            target = with_count(&target, target.count() + moved.count());
        } else if cur.count() <= menu.limit(slot, &cur) {
            std::mem::swap(&mut target, &mut cur);
        }
    } else if same_kind(&target, &cur) {
        // A slot that won't take the stack still gives to it.
        let room = max_size(&cur) - cur.count();
        let moved = take(&mut target, room.max(0));
        cur = with_count(&cur, cur.count() + moved.count());
    }
    menu.set(slot, target);
    *carried = cur;
    menu.on_slot_changed(slot);
}

/// Shift-click on `slot`. For a crafting result slot, repeats crafting while
/// the same result is produced and at least one item fits, dropping any
/// partial remainder on the final craft as vanilla does.
fn quick_move<M: MenuSlots + ?Sized>(menu: &mut M, result: &mut ClickResult, slot: usize) {
    if menu.get(slot).is_empty() || !menu.can_take(slot) {
        return;
    }
    if menu.is_result(slot) {
        let Some(target) = menu.result_quick_move_target() else {
            return;
        };
        let initial = menu.get(slot).clone();
        // Cap iterations defensively so a buggy recipe can never loop forever.
        for _ in 0..1024 {
            let current = menu.get(slot).clone();
            if current.is_empty() || !same_kind(&current, &initial) {
                break;
            }
            let Some(mut moving) = menu.finish_result(current, TakeMode::QuickMove) else {
                break;
            };
            let before = moving.count();
            move_into(menu, &mut moving, target.clone(), true);
            if moving.count() == before {
                break;
            }
            if !moving.is_empty() {
                menu.throw(moving);
            }
            menu.set(slot, ItemStack::EMPTY);
            result.take(menu, initial.item(), before);
        }
        return;
    }
    menu.quick_move_slot(slot);
}

/// Number key (0 to 8) or off-hand key (40) over a slot: swaps that slot with
/// the player's hotbar slot or off hand.
fn swap<M: MenuSlots + ?Sized>(
    menu: &mut M,
    result: &mut ClickResult,
    slot: Option<usize>,
    button: i8,
) {
    let Some(slot) = slot.filter(|&slot| menu.can_take(slot)) else {
        return;
    };
    let Some(held_ref) = menu.get_swap(button) else {
        return;
    };
    if menu.is_same_swap_slot(slot, button) {
        return;
    }
    let mut held = held_ref.clone();
    let mut target = menu.get(slot).clone();
    if menu.is_result(slot) {
        if held.is_empty() && !target.is_empty() {
            let Some(target) = menu.finish_result(target, TakeMode::Single) else {
                return;
            };
            let item = target.item();
            let count = target.count();
            menu.set_swap(button, target);
            menu.set(slot, ItemStack::EMPTY);
            result.take(menu, item, count);
        }
        return;
    }
    if held.is_empty() {
        std::mem::swap(&mut held, &mut target);
    } else if menu.accepts(slot, &held) {
        let lim = menu.limit(slot, &held);
        if held.count() <= lim {
            std::mem::swap(&mut held, &mut target);
        } else if target.is_empty() {
            target = take(&mut held, lim);
        } else {
            // Too many to swap whole: part goes in, the old stack finds room.
            let displaced = std::mem::replace(&mut target, take(&mut held, lim));
            menu.set_swap(button, held);
            menu.set(slot, target);
            menu.on_slot_changed(slot);
            menu.add_or_throw(displaced);
            return;
        }
    }
    menu.set_swap(button, held);
    menu.set(slot, target);
    menu.on_slot_changed(slot);
}

/// Creative middle click: puts a full stack of the slot's item on the cursor.
fn clone_full<M: MenuSlots + ?Sized>(menu: &mut M, carried: &mut ItemStack, slot: Option<usize>) {
    if let Some(slot) = slot
        && menu.creative()
        && carried.is_empty()
        && !menu.get(slot).is_empty()
    {
        let stack = menu.get(slot);
        *carried = with_count(stack, max_size(stack));
    }
}

/// Q over a slot: throws one item (button 0) or the whole stack (button 1).
/// Results are indivisible. Ctrl+Q repeats while the menu offers the same item.
fn throw<M: MenuSlots + ?Sized>(
    menu: &mut M,
    result: &mut ClickResult,
    carried: &ItemStack,
    slot: Option<usize>,
    button: i8,
) {
    if button != 0 && button != 1 {
        return;
    }
    let Some(slot) = slot.filter(|&slot| menu.can_take(slot)) else {
        return;
    };
    if !carried.is_empty() {
        return;
    }
    let mut target = menu.get(slot).clone();
    if target.is_empty() {
        return;
    }
    if menu.is_result(slot) {
        let item = target.item();
        // Bound a faulty recipe that keeps returning its own ingredients.
        for _ in 0..1024 {
            let Some(drop) = menu.finish_result(target, TakeMode::Single) else {
                break;
            };
            menu.set(slot, ItemStack::EMPTY);
            result.take(menu, drop.item(), drop.count());
            menu.throw(drop);
            if button == 0 || !menu.can_take(slot) {
                break;
            }
            let next = menu.get(slot);
            if next.is_empty() || next.item() != item {
                break;
            }
            target = next.clone();
        }
        return;
    }
    let count = if button == 0 { 1 } else { target.count() };
    let thrown = take(&mut target, count);
    menu.set(slot, target);
    menu.on_slot_changed(slot);
    if !thrown.is_empty() {
        menu.throw(thrown);
    }
}

/// Double click: gathers matching items onto the cursor, from the first slot
/// (button 0) or the last. Part stacks go first, full ones after.
fn gather<M: MenuSlots + ?Sized>(
    menu: &mut M,
    carried: &mut ItemStack,
    slot: Option<usize>,
    button: i8,
) {
    let Some(slot) = slot else { return };
    if carried.is_empty() || !menu.get(slot).is_empty() {
        return;
    }
    let len = menu.len();
    let order: Vec<usize> = if button == 0 {
        (0..len).collect()
    } else {
        (0..len).rev().collect()
    };
    let full = max_size(carried);
    // Part stacks first, so full ones are only broken into if needed.
    for skip_full in [true, false] {
        for &from in &order {
            if carried.count() >= full || !menu.can_gather(from) {
                continue;
            }
            let source = menu.get(from);
            if !same_kind(source, carried) || (skip_full && source.count() == full)
                // A slot which refuses the remainder can only be emptied whole.
                || (source.count() > full - carried.count() && !menu.accepts(from, source))
            {
                continue;
            }
            let mut source = source.clone();
            let moved = take(&mut source, full - carried.count());
            menu.set(from, source);
            menu.on_slot_changed(from);
            *carried = with_count(carried, carried.count() + moved.count());
        }
    }
}

/// One packet of a drag. The button's low bits say start (0), add a slot (1)
/// or finish (2); the next two say how to spread.
fn drag<M: MenuSlots + ?Sized>(
    menu: &mut M,
    result: &mut ClickResult,
    carried: &mut ItemStack,
    state: &mut Option<Drag>,
    slot: Option<usize>,
    button: i8,
) {
    let stage = button & 3;
    let spread = match (button >> 2) & 3 {
        0 => Spread::Evenly,
        1 => Spread::One,
        2 if menu.creative() => Spread::Full,
        _ => {
            *state = None;
            return;
        }
    };
    if carried.is_empty() {
        *state = None;
        return;
    }
    match (stage, state.as_mut()) {
        (0, None) => {
            *state = Some(Drag {
                spread,
                slots: Vec::new(),
            });
        }
        (1, Some(drag)) => {
            let Some(slot) = slot else { return };
            let target = menu.get(slot);
            let fits = target.is_empty()
                || (same_kind(target, carried) && target.count() <= max_size(carried));
            let enough = drag.spread == Spread::Full || carried.count() > drag.slots.len() as i32;
            if fits
                && enough
                && !menu.is_result(slot)
                && menu.accepts(slot, carried)
                && !drag.slots.contains(&slot)
            {
                drag.slots.push(slot);
            }
        }
        (2, Some(_)) => {
            let Some(drag) = state.take() else { return };
            finish_drag(menu, result, carried, drag);
        }
        _ => *state = None,
    }
}

fn finish_drag<M: MenuSlots + ?Sized>(
    menu: &mut M,
    result: &mut ClickResult,
    carried: &mut ItemStack,
    drag: Drag,
) {
    match drag.slots[..] {
        [] => return,
        // A drag over one slot is a plain click on it (creative full drag
        // passes button 2 to pickup, which vanilla ignores).
        [slot] => {
            let button = match drag.spread {
                Spread::Evenly => 0,
                Spread::One => 1,
                Spread::Full => 2,
            };
            return pickup(menu, result, carried, Some(slot), 0, false, button);
        }
        _ => {}
    }
    let source = carried.clone();
    let share = match drag.spread {
        Spread::Evenly => source.count() / drag.slots.len() as i32,
        Spread::One => 1,
        Spread::Full => max_size(&source),
    };
    let mut left = source.count();
    for &slot in &drag.slots {
        let target = menu.get(slot);
        let fits = target.is_empty()
            || (same_kind(target, &source) && target.count() <= max_size(&source));
        let enough = drag.spread == Spread::Full || source.count() >= drag.slots.len() as i32;
        if !fits || !enough || !menu.accepts(slot, &source) {
            continue;
        }
        let before = target.count();
        let cap = max_size(&source).min(menu.limit(slot, &source));
        let after = (share + before).min(cap);
        // Creative fills every slot, but still subtracts what fitted from the cursor.
        left -= after - before;
        menu.set(slot, with_count(&source, after));
        menu.on_slot_changed(slot);
    }
    *carried = with_count(&source, left);
}

/// The slot a stack is worn in, from its `equippable` component.
pub(crate) fn equipment_slot(stack: &ItemStack) -> Option<EquipmentSlot> {
    let patched =
        ComponentType::from_name("minecraft:equippable").and_then(|kind| stack.patch()?.get(kind));
    match patched {
        None => stack.item().data().equipment_slot,
        Some(None) => None,
        // The record starts with the slot's network id.
        Some(Some(Component::Other(ComponentValue::Record(fields)))) => match fields.first() {
            Some(ComponentValue::VarInt(0)) => Some(EquipmentSlot::Mainhand),
            Some(ComponentValue::VarInt(1)) => Some(EquipmentSlot::Feet),
            Some(ComponentValue::VarInt(2)) => Some(EquipmentSlot::Legs),
            Some(ComponentValue::VarInt(3)) => Some(EquipmentSlot::Chest),
            Some(ComponentValue::VarInt(4)) => Some(EquipmentSlot::Head),
            Some(ComponentValue::VarInt(5)) => Some(EquipmentSlot::Offhand),
            Some(ComponentValue::VarInt(6)) => Some(EquipmentSlot::Body),
            Some(ComponentValue::VarInt(7)) => Some(EquipmentSlot::Saddle),
            _ => None,
        },
        Some(Some(_)) => None,
    }
}

/// The armour slot a stack goes in, if it is armour a player can wear.
pub(crate) fn armour_slot(stack: &ItemStack) -> Option<usize> {
    match equipment_slot(stack)? {
        EquipmentSlot::Head => Some(5),
        EquipmentSlot::Chest => Some(6),
        EquipmentSlot::Legs => Some(7),
        EquipmentSlot::Feet => Some(8),
        _ => None,
    }
}

pub fn is_enchanted(stack: &ItemStack) -> bool {
    let kind = ComponentType::from_name("minecraft:enchantments");
    matches!(
        kind.and_then(|kind| stack.patch()?.get(kind)),
        Some(Some(Component::Enchantments(list))) if !list.is_empty()
    )
}

/// Whether the recipe book may move `stack` into a crafting grid: worn,
/// enchanted or renamed items stay put, as vanilla keeps them.
pub fn usable_for_crafting(stack: &ItemStack) -> bool {
    let damaged = stack.item().max_damage().is_some()
        && stack
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0)
            > 0;
    let named = ComponentType::from_name("minecraft:custom_name")
        .is_some_and(|kind| matches!(stack.patch().and_then(|p| p.get(kind)), Some(Some(_))));
    !stack.is_empty() && !damaged && !is_enchanted(stack) && !named
}

/// Whether `stack` may go in `slot` of the player inventory by a click.
fn player_accepts(slot: usize, stack: &ItemStack) -> bool {
    match slot {
        RESULT => false,
        s if ARMOUR.contains(&s) => {
            armour_slot(stack) == Some(s) && equipment::player_wearable(stack).is_some()
        }
        _ => true,
    }
}

/// How many of `stack` fit in `slot` of the player inventory at most.
fn player_limit(slot: usize, stack: &ItemStack) -> i32 {
    if ARMOUR.contains(&slot) {
        1
    } else {
        max_size(stack)
    }
}

/// Player inventory slots without the sync state, so `MenuSync::click` can
/// borrow both mutably at once.
struct PlayerSlots {
    slots: [ItemStack; SLOT_COUNT],
    selected: usize,
    creative: bool,
    thrown: Vec<ItemStack>,
    book: RecipeBook,
}

impl PlayerSlots {
    fn add(
        &mut self,
        mut stack: ItemStack,
        mut changed: impl FnMut(usize, &ItemStack),
    ) -> ItemStack {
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
            let with_room = |slots: &[ItemStack; SLOT_COUNT], slot: usize| {
                let target = &slots[slot];
                !target.is_empty() && same_kind(target, &stack) && target.count() < max_size(target)
            };
            let merge = if damaged {
                None
            } else {
                [hand, OFF_HAND]
                    .into_iter()
                    .chain(HOTBAR.chain(MAIN))
                    .find(|&slot| with_room(&self.slots, slot))
            };
            if let Some(slot) = merge {
                let room = max_size(&stack) - self.slots[slot].count();
                let moved = take(&mut stack, room);
                let target = &mut self.slots[slot];
                *target = with_count(target, target.count() + moved.count());
                changed(slot, target);
            } else if let Some(free) = HOTBAR.chain(MAIN).find(|&s| self.slots[s].is_empty()) {
                let count = if damaged {
                    stack.count()
                } else {
                    max_size(&stack)
                };
                self.slots[free] = take(&mut stack, count);
                changed(free, &self.slots[free]);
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
        let left = self.add(stack, |_, _| {});
        if !left.is_empty() {
            self.thrown.push(left);
        }
    }
}

impl MenuSlots for PlayerSlots {
    fn len(&self) -> usize {
        SLOT_COUNT
    }

    fn get(&self, slot: usize) -> &ItemStack {
        &self.slots[slot]
    }

    fn set(&mut self, slot: usize, stack: ItemStack) {
        self.slots[slot] = stack;
    }

    fn is_result(&self, slot: usize) -> bool {
        slot == RESULT
    }

    fn can_take(&self, slot: usize) -> bool {
        self.creative
            || !ARMOUR.contains(&slot)
            || !crate::enchantments::enabled(
                &self.slots[slot],
                crate::enchantments::armour_mask(slot),
                glowberry_data::enchantments::Action::Binding,
            )
    }

    fn can_gather(&self, slot: usize) -> bool {
        slot != RESULT && self.can_take(slot)
    }

    fn accepts(&self, slot: usize, stack: &ItemStack) -> bool {
        player_accepts(slot, stack)
    }

    fn limit(&self, slot: usize, stack: &ItemStack) -> i32 {
        player_limit(slot, stack)
    }

    fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        match button {
            0..=8 => Some(&self.slots[HOTBAR.start + button as usize]),
            40 => Some(&self.slots[OFF_HAND]),
            _ => None,
        }
    }

    fn set_swap(&mut self, button: i8, stack: ItemStack) {
        match button {
            0..=8 => self.slots[HOTBAR.start + button as usize] = stack,
            40 => self.slots[OFF_HAND] = stack,
            _ => {}
        }
    }

    fn is_same_swap_slot(&self, slot: usize, button: i8) -> bool {
        match button {
            0..=8 => slot == HOTBAR.start + button as usize,
            40 => slot == OFF_HAND,
            _ => false,
        }
    }

    fn add_or_throw(&mut self, stack: ItemStack) {
        PlayerSlots::add_or_throw(self, stack);
    }

    fn throw(&mut self, stack: ItemStack) {
        self.thrown.push(stack);
    }

    fn creative(&self) -> bool {
        self.creative
    }

    fn result_quick_move_target(&self) -> Option<Range<usize>> {
        Some(9..45)
    }

    fn on_slot_changed(&mut self, slot: usize) {
        if CRAFTING.contains(&slot) {
            self.slots[RESULT] =
                crate::crafting::evaluate_grid(2, 2, &self.slots[CRAFTING], &self.book);
        }
    }

    fn on_take_result(&mut self) {
        let mut remainders = Vec::new();
        crate::crafting::consume_grid(&mut self.slots[CRAFTING], &mut self.book, &mut |rem| {
            remainders.push(rem)
        });
        for rem in remainders {
            self.add_or_throw(rem);
        }
        self.slots[RESULT] =
            crate::crafting::evaluate_grid(2, 2, &self.slots[CRAFTING], &self.book);
    }

    fn quick_move_slot(&mut self, slot: usize) {
        let stack = self.slots[slot].clone();
        if stack.is_empty() {
            return;
        }
        let armour = armour_slot(&stack).filter(|&s| self.slots[s].is_empty());
        let off_hand = equipment_slot(&stack) == Some(EquipmentSlot::Offhand)
            && self.slots[OFF_HAND].is_empty();
        let targets = match slot {
            s if CRAFTING.contains(&s) || ARMOUR.contains(&s) => 9..45,
            _ if armour.is_some() => {
                let to = armour.unwrap_or(5);
                to..to + 1
            }
            _ if off_hand => OFF_HAND..OFF_HAND + 1,
            s if MAIN.contains(&s) => HOTBAR,
            s if HOTBAR.contains(&s) => MAIN,
            _ => 9..45,
        };
        let mut moving = std::mem::take(&mut self.slots[slot]);
        let before = moving.count();
        move_into(self, &mut moving, targets, false);
        let moved = moving.count() != before;
        self.slots[slot] = moving;
        if CRAFTING.contains(&slot) && moved {
            self.on_slot_changed(slot);
        }
        // Armour that stacks (carved pumpkins) fills the armour slot with
        // one, then the rest moves on as usual.
        if moved && !self.slots[slot].is_empty() {
            self.quick_move_slot(slot);
        }
    }
}

pub struct Inventory {
    pub(crate) took_potion: bool,
    inner: PlayerSlots,
    /// The saved list stays in the player file until the first open.
    pub(crate) ender: Option<Box<[ItemStack; crate::block_entity::STORAGE_SLOTS]>>,
    /// The stack on the cursor in container 0.
    pub(crate) carried: ItemStack,
    pub(crate) sync: MenuSync<[Known; SLOT_COUNT]>,
}

impl Inventory {
    pub fn new() -> Self {
        Self {
            ender: None,
            took_potion: false,
            inner: PlayerSlots {
                slots: std::array::from_fn(|_| ItemStack::EMPTY),
                selected: 0,
                creative: false,
                thrown: Vec::new(),
                book: RecipeBook::default(),
            },
            carried: ItemStack::EMPTY,
            sync: MenuSync::new(
                PLAYER_CONTAINER,
                std::array::from_fn(|_| Known::Stack(ItemStack::EMPTY)),
            ),
        }
    }

    pub fn creative(&self) -> bool {
        self.inner.creative
    }

    pub fn set_creative_mode(&mut self, creative: bool) {
        self.inner.creative = creative;
    }

    pub fn recipe_book(&self) -> &RecipeBook {
        &self.inner.book
    }

    pub fn recipe_book_mut(&mut self) -> &mut RecipeBook {
        &mut self.inner.book
    }

    pub fn watched_slots(&self) -> &[ItemStack] {
        &self.inner.slots[ARMOUR.start..SLOT_COUNT]
    }

    /// Recomputes the 2x2 result, after the book was placed into the grid
    /// or `limited_crafting` changed.
    pub fn refresh_result(&mut self) {
        self.inner.on_slot_changed(CRAFTING.start);
    }

    /// Places a recipe from the book into `grid`, or into the 2x2 grid
    /// when `grid` is `None`.
    pub fn place_recipe(
        &mut self,
        recipe: &BookRecipe,
        grid: Option<Grid<'_>>,
        use_max: bool,
    ) -> Placed {
        let inner = &mut self.inner;
        let (own, rest) = inner.slots.split_at_mut(ARMOUR.start);
        let mut pockets = Pockets {
            slots: rest,
            selected: inner.selected,
            thrown: &mut inner.thrown,
        };
        let mut grid = match grid {
            Some(grid) => grid,
            None => Grid {
                width: 2,
                height: 2,
                cells: &mut own[CRAFTING],
                furnace: None,
            },
        };
        crate::recipe_book::place(recipe, &mut grid, &mut pockets, use_max, inner.creative)
    }

    pub fn take_thrown(&mut self) -> Vec<ItemStack> {
        std::mem::take(&mut self.inner.thrown)
    }

    pub fn push_thrown(&mut self, stack: ItemStack) {
        if !stack.is_empty() {
            self.inner.thrown.push(stack);
        }
    }

    pub fn selected(&self) -> usize {
        self.inner.selected
    }

    pub fn main_hand(&self) -> &ItemStack {
        &self.inner.slots[HOTBAR.start + self.inner.selected]
    }

    pub fn off_hand(&self) -> &ItemStack {
        &self.inner.slots[OFF_HAND]
    }

    pub fn slot(&self, slot: usize) -> &ItemStack {
        &self.inner.slots[slot]
    }

    /// What the player has on, from the head down.
    pub fn worn(&self) -> [ItemStack; 4] {
        std::array::from_fn(|i| self.slot(ARMOUR.start + i).clone())
    }

    pub fn set_slot(&mut self, slot: usize, stack: ItemStack) {
        self.inner.slots[slot] = stack;
    }

    /// Reads the player's hotbar slot (0..=8) or off hand (40) for Swap clicks.
    pub fn get_swap(&self, button: i8) -> Option<&ItemStack> {
        self.inner.get_swap(button)
    }

    /// Writes the player's hotbar slot (0..=8) or off hand (40) for Swap clicks.
    pub fn set_swap(&mut self, button: i8, stack: ItemStack) {
        self.inner.set_swap(button, stack);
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
                self.inner.slots[slot] = stack;
            }
        }
        self.inner.selected = selected.min(HOTBAR.len() - 1);
    }

    /// Closes the inventory screen: the cursor and the crafting grid go back
    /// into the inventory, as vanilla does. What doesn't fit is thrown.
    pub fn close(&mut self, send: &mut impl FnMut(Bytes)) {
        self.sync.drag = None;
        for known in &mut self.sync.known {
            if let Known::Selected(stack, _) = known {
                *known = Known::Stack(stack.clone());
            }
        }
        let carried = std::mem::take(&mut self.carried);
        self.return_stack(carried, send);
        for slot in CRAFTING {
            let stack = std::mem::take(&mut self.inner.slots[slot]);
            self.return_stack(stack, send);
        }
        self.inner.slots[RESULT] = ItemStack::EMPTY;
    }

    /// Closing a menu also updates the destination by inventory index,
    /// before the normal menu synchronisation.
    pub fn return_stack(&mut self, stack: ItemStack, send: &mut impl FnMut(Bytes)) {
        let left = self.inner.add(stack, |slot, stack| {
            let slot = match slot {
                OFF_HAND => 40,
                s if HOTBAR.contains(&s) => s - HOTBAR.start,
                s => s,
            };
            send(encode(&SetPlayerInventory {
                slot: slot as u8,
                stack,
            }));
        });
        if !left.is_empty() {
            self.inner.thrown.push(left);
        }
    }

    /// Empties every slot a player drops on death, the main inventory first
    /// (hotbar, then the rest), then armour and the off hand.
    pub fn take_all(&mut self) -> Vec<ItemStack> {
        let mut taken = Vec::new();
        for slot in HOTBAR.chain(MAIN).chain(ARMOUR.rev()).chain([OFF_HAND]) {
            let stack = std::mem::take(&mut self.inner.slots[slot]);
            if !stack.is_empty() {
                taken.push(stack);
            }
        }
        taken.extend(self.close_leftovers());
        taken
    }

    /// The cursor and crafting grid, emptied.
    fn close_leftovers(&mut self) -> Vec<ItemStack> {
        self.sync.drag = None;
        let mut taken = vec![std::mem::take(&mut self.carried)];
        taken.extend(CRAFTING.map(|slot| std::mem::take(&mut self.inner.slots[slot])));
        self.inner.slots[RESULT] = ItemStack::EMPTY;
        taken.retain(|stack| !stack.is_empty());
        taken
    }

    /// Takes `count` items out of a hand after they were used, as placing a
    /// block does. Creative players keep theirs.
    pub fn consume(&mut self, off_hand: bool, count: i32) {
        if self.inner.creative {
            return;
        }
        let slot = if off_hand {
            OFF_HAND
        } else {
            HOTBAR.start + self.inner.selected
        };
        take(&mut self.inner.slots[slot], count);
    }

    /// Sends the whole inventory, and forgets what the client had.
    pub fn send_all(&mut self, send: &mut impl FnMut(Bytes)) {
        self.sync.send_all(&self.inner, &self.carried, send);
    }

    /// Sends whatever changed since the client last heard.
    pub fn send_changes(&mut self, send: &mut impl FnMut(Bytes)) {
        self.sync.send_changes(&self.inner, &self.carried, send);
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
                self.inner.thrown.push(stack);
                return true;
            }
            return false;
        };
        if !(1..SLOT_COUNT).contains(&slot) || !valid_stack {
            return false;
        }
        // The client already shows it, so only other changes go back.
        self.sync.known[slot] = Known::Stack(stack.clone());
        self.inner.slots[slot] = stack;
        self.inner.on_slot_changed(slot);
        self.send_changes(send);
        true
    }

    /// Selects a hotbar slot. Returns false for anything outside 0 to 8.
    pub fn select(&mut self, slot: i16) -> bool {
        match usize::try_from(slot) {
            Ok(slot) if slot < HOTBAR.len() => {
                self.inner.selected = slot;
                true
            }
            _ => false,
        }
    }

    /// Takes one item, or the whole stack, out of the hand to throw. The
    /// client already took it, so nothing is sent back.
    pub fn drop_from_hand(&mut self, all: bool) -> ItemStack {
        let slot = HOTBAR.start + self.inner.selected;
        if self.inner.slots[slot].is_empty() {
            return ItemStack::EMPTY;
        }
        let count = if all {
            self.inner.slots[slot].count()
        } else {
            1
        };
        let dropped = take(&mut self.inner.slots[slot], count);
        self.sync.known[slot] = Known::Stack(self.inner.slots[slot].clone());
        dropped
    }

    /// Swaps the stacks in the two hands.
    pub fn swap_hands(&mut self) {
        self.inner
            .slots
            .swap(HOTBAR.start + self.inner.selected, OFF_HAND);
    }

    /// Pick block: select the hotbar slot holding `stack`, or bring it to the
    /// hotbar from the main inventory, or (creative) conjure one up. Returns
    /// the selected slot afterwards.
    pub fn pick(&mut self, stack: ItemStack) -> usize {
        // The hotbar comes first, then the main inventory.
        let found = HOTBAR
            .chain(MAIN)
            .find(|&slot| same_kind(&self.inner.slots[slot], &stack));
        match found {
            Some(slot) if HOTBAR.contains(&slot) => self.inner.selected = slot - HOTBAR.start,
            Some(slot) => {
                self.inner.selected = self.hotbar_slot_to_replace();
                self.inner
                    .slots
                    .swap(slot, HOTBAR.start + self.inner.selected);
            }
            None if !self.inner.creative => {}
            None => {
                self.inner.selected = self.hotbar_slot_to_replace();
                let hand = HOTBAR.start + self.inner.selected;
                if !self.inner.slots[hand].is_empty()
                    && let Some(free) = HOTBAR.chain(MAIN).find(|&s| self.inner.slots[s].is_empty())
                {
                    self.inner.slots.swap(hand, free);
                }
                self.inner.slots[hand] = stack;
            }
        }
        self.inner.selected
    }

    /// The hotbar slot pick block fills: the first empty one from the
    /// selected slot onwards, else the first not enchanted, else the selected.
    fn hotbar_slot_to_replace(&self) -> usize {
        let from_selected = (0..9).map(|i| (self.inner.selected + i) % 9);
        let hotbar = |i: usize| &self.inner.slots[HOTBAR.start + i];
        from_selected
            .clone()
            .find(|&i| hotbar(i).is_empty())
            .or_else(|| from_selected.clone().find(|&i| !is_enchanted(hotbar(i))))
            .unwrap_or(self.inner.selected)
    }

    /// A click in the player's own inventory screen (container 0).
    pub fn click(&mut self, click: &ContainerClick, send: &mut impl FnMut(Bytes)) -> ClickResult {
        self.sync
            .click(&mut self.inner, &mut self.carried, click, send)
    }

    /// Adds a stack as vanilla's inventory does when picking up. Returns what
    /// didn't fit.
    pub fn add(&mut self, stack: ItemStack) -> ItemStack {
        self.inner.add(stack, |_, _| {})
    }

    /// Adds a stack, throwing whatever didn't fit.
    pub fn add_or_throw(&mut self, stack: ItemStack) {
        self.inner.add_or_throw(stack);
    }
}

#[cfg(test)]
mod crafting_probe;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use glowberry_data::{ItemId, packets::play::clientbound};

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
    fn nested_bundle_in_a_full_inventory_survives_a_hotbar_swap() {
        let mut inventory = joined();
        for slot in 9..45 {
            inventory.set_slot(slot, stack("stone", 64));
        }
        inventory.set_slot(9, stack("red_bundle", 1));
        inventory.set_slot(10, stack("bundle", 1));
        inventory.set_slot(11, stack("ender_pearl", 3));
        for slot in [11, 10, 9, 10, 10, 12, 10] {
            inventory.click(
                &click(ContainerInput::Pickup, slot, 0, &[], &ItemStack::EMPTY),
                &mut |_| {},
            );
        }
        assert_eq!(inventory.carried.count(), 16);
        inventory.click(
            &click(ContainerInput::Pickup, 12, 0, &[], &ItemStack::EMPTY),
            &mut |_| {},
        );
        inventory.click(
            &click(ContainerInput::Swap, 10, 0, &[], &ItemStack::EMPTY),
            &mut |_| {},
        );
        assert_eq!(inventory.slot(10).count(), 64);
        inventory.sync.select_bundle(36, 1);
        inventory.click(
            &click(ContainerInput::Pickup, 36, 1, &[], &ItemStack::EMPTY),
            &mut |_| {},
        );
        assert_eq!(inventory.carried.item().name(), "minecraft:bundle");
        let [ComponentValue::Stack(pearls)] = bundle::contents(&inventory.carried).unwrap() else {
            panic!()
        };
        assert_eq!(pearls.count(), 3);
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
    fn a_placed_recipe_crafts_from_the_2x2_grid() {
        let mut inventory = joined();
        inventory.inner.slots[HOTBAR.start] = stack("minecraft:oak_log", 1);
        let planks = glowberry_data::recipe_book::book_recipe("minecraft:oak_planks").unwrap();
        let recipe = &glowberry_data::recipe_book::book_recipe_at(planks);
        assert_eq!(inventory.place_recipe(recipe, None, false), Placed::Filled);
        inventory.refresh_result();
        assert_eq!(
            look(&inventory.inner.slots[1]),
            look(&stack("minecraft:oak_log", 1))
        );
        assert_eq!(
            look(&inventory.inner.slots[RESULT]),
            look(&stack("minecraft:oak_planks", 4))
        );
        sent(|send| inventory.send_changes(&mut |b| send(b)));
        let quick = ContainerClick {
            state_id: inventory.sync.state_id,
            ..click(ContainerInput::QuickMove, 0, 0, &[], &ItemStack::EMPTY)
        };
        sent(|send| assert!(inventory.click(&quick, &mut |b| send(b)).handled));
        assert!(
            inventory.inner.slots[CRAFTING]
                .iter()
                .all(ItemStack::is_empty)
        );
        assert_eq!(
            look(&inventory.inner.slots[44]),
            look(&stack("minecraft:oak_planks", 4))
        );
    }

    #[test]
    fn ctrl_q_stops_when_sticks_turn_into_a_button() {
        let mut inv = joined();
        inv.set_slot(1, stack("minecraft:oak_planks", 3));
        inv.set_slot(3, stack("minecraft:oak_planks", 2));
        inv.refresh_result();
        let q = click(ContainerInput::Throw, 0, 1, &[], &ItemStack::EMPTY);
        let result = inv.click(&q, &mut |_| {});
        let sticks = stack("minecraft:stick", 4);
        assert_eq!(result.output, Some((sticks.item(), 8)));
        assert_eq!(
            inv.take_thrown().iter().map(look).collect::<Vec<_>>(),
            [look(&sticks); 2]
        );
        assert_eq!(inv.slot(1).count(), 1);
        assert!(inv.slot(3).is_empty());
        assert_eq!(inv.slot(RESULT).item().name(), "minecraft:oak_button");
    }

    #[test]
    fn right_click_picks_up_the_bigger_half() {
        let mut inventory = joined();
        inventory.inner.slots[9] = stack("stone", 5);
        inventory.sync.known[9] = Known::Stack(stack("stone", 5));
        let left = stack("stone", 2);
        let carried = stack("stone", 3);
        let click = click(ContainerInput::Pickup, 9, 1, &[(9, &left)], &carried);
        // The client predicted the same result, so nothing needs correcting.
        assert!(sent(|send| assert!(inventory.click(&click, &mut |b| send(b)).handled)).is_empty());
        assert_eq!(look(&inventory.inner.slots[9]), look(&left));
        assert_eq!(look(&inventory.carried), look(&carried));
    }

    #[test]
    fn a_stale_click_resends_everything() {
        let mut inventory = joined();
        let mut stale = click(ContainerInput::Pickup, 9, 0, &[], &ItemStack::EMPTY);
        stale.state_id = 0;
        let ids = sent(|send| assert!(inventory.click(&stale, &mut |b| send(b)).handled));
        assert_eq!(ids, [clientbound::CONTAINER_SET_CONTENT]);
    }

    #[test]
    fn a_wrong_prediction_is_corrected_slot_by_slot() {
        let mut inventory = joined();
        inventory.inner.slots[9] = stack("stone", 5);
        inventory.sync.known[9] = Known::Stack(stack("stone", 5));
        // The client thinks the left click left two behind.
        let click = click(
            ContainerInput::Pickup,
            9,
            0,
            &[(9, &stack("stone", 2))],
            &stack("stone", 3),
        );
        let ids = sent(|send| assert!(inventory.click(&click, &mut |b| send(b)).handled));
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
        inventory.sync.known_carried = Known::Stack(stack("stone", 64));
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
        let shares: Vec<_> = inventory.inner.slots[9..12].iter().map(look).collect();
        assert_eq!(shares, [look(&stack("stone", 21)); 3]);
        assert_eq!(look(&inventory.carried), look(&stack("stone", 1)));
    }

    #[test]
    fn right_and_creative_full_drags_follow_vanilla() {
        let mut inventory = joined();
        inventory.carried = stack("stone", 10);
        for (slot, button) in [(-999, 4), (9, 5), (10, 5), (11, 5), (-999, 6)] {
            let step = click(
                ContainerInput::QuickCraft,
                slot,
                button,
                &[],
                &ItemStack::EMPTY,
            );
            inventory.click(&step, &mut |_| {});
        }
        assert_eq!(
            inventory.inner.slots[9..12]
                .iter()
                .map(look)
                .collect::<Vec<_>>(),
            [look(&stack("stone", 1)); 3]
        );
        assert_eq!(look(&inventory.carried), look(&stack("stone", 7)));

        // Creative middle drag fills both stacks even when the cursor runs out.
        inventory.set_creative_mode(true);
        inventory.carried = stack("dirt", 5);
        for (slot, button) in [(-999, 8), (12, 9), (13, 9), (-999, 10)] {
            let step = click(
                ContainerInput::QuickCraft,
                slot,
                button,
                &[],
                &ItemStack::EMPTY,
            );
            inventory.click(&step, &mut |_| {});
        }
        assert_eq!(
            inventory.inner.slots[12..14]
                .iter()
                .map(look)
                .collect::<Vec<_>>(),
            [look(&stack("dirt", 64)); 2]
        );
        assert!(inventory.carried.is_empty());
    }

    #[test]
    fn throw_swap_and_double_click_gather() {
        let mut inventory = joined();
        inventory.inner.slots[9] = stack("stone", 10);
        inventory.inner.slots[10] = stack("stone", 64);
        inventory.inner.slots[36] = stack("dirt", 3);

        // Q throws one, Ctrl+Q throws the rest.
        let q = click(ContainerInput::Throw, 9, 0, &[], &ItemStack::EMPTY);
        inventory.click(&q, &mut |_| {});
        assert_eq!(look(&inventory.inner.slots[9]), look(&stack("stone", 9)));
        assert_eq!(
            inventory.take_thrown().iter().map(look).collect::<Vec<_>>(),
            [look(&stack("stone", 1))]
        );

        let ctrl_q = click(ContainerInput::Throw, 9, 1, &[], &ItemStack::EMPTY);
        inventory.click(&ctrl_q, &mut |_| {});
        assert!(inventory.inner.slots[9].is_empty());
        assert_eq!(
            inventory.take_thrown().iter().map(look).collect::<Vec<_>>(),
            [look(&stack("stone", 9))]
        );

        // Number key 0 swaps slot 10 with hotbar slot 36; button 40 swaps with off hand.
        let num = click(ContainerInput::Swap, 10, 0, &[], &ItemStack::EMPTY);
        inventory.click(&num, &mut |_| {});
        assert_eq!(look(&inventory.inner.slots[36]), look(&stack("stone", 64)));
        assert_eq!(look(&inventory.inner.slots[10]), look(&stack("dirt", 3)));

        let offhand = click(ContainerInput::Swap, 10, 40, &[], &ItemStack::EMPTY);
        inventory.click(&offhand, &mut |_| {});
        assert_eq!(look(inventory.off_hand()), look(&stack("dirt", 3)));
        assert!(inventory.inner.slots[10].is_empty());

        // Double click gathers part stacks before full stacks.
        inventory.inner.slots[11] = stack("stone", 10);
        inventory.carried = stack("stone", 50);
        let dbl = click(ContainerInput::PickupAll, 9, 0, &[], &ItemStack::EMPTY);
        inventory.click(&dbl, &mut |_| {});
        assert_eq!(look(&inventory.carried), look(&stack("stone", 64)));
        // Part stack (slot 11) was emptied first, then 4 taken from full stack (slot 36).
        assert!(inventory.inner.slots[11].is_empty());
        assert_eq!(look(&inventory.inner.slots[36]), look(&stack("stone", 60)));
    }

    #[test]
    fn quick_move_equips_armour_and_swaps_main_and_hotbar() {
        let mut inventory = joined();
        inventory.inner.slots[9] = stack("iron_helmet", 1);
        inventory.inner.slots[10] = stack("stone", 12);
        inventory.inner.slots[36] = stack("dirt", 7);

        let eq = click(ContainerInput::QuickMove, 9, 0, &[], &ItemStack::EMPTY);
        inventory.click(&eq, &mut |_| {});
        assert_eq!(
            look(&inventory.inner.slots[5]),
            look(&stack("iron_helmet", 1))
        );

        let to_hotbar = click(ContainerInput::QuickMove, 10, 0, &[], &ItemStack::EMPTY);
        inventory.click(&to_hotbar, &mut |_| {});
        assert_eq!(look(&inventory.inner.slots[37]), look(&stack("stone", 12)));

        let to_main = click(ContainerInput::QuickMove, 36, 0, &[], &ItemStack::EMPTY);
        inventory.click(&to_main, &mut |_| {});
        assert_eq!(look(&inventory.inner.slots[9]), look(&stack("dirt", 7)));
    }

    #[test]
    fn pick_block_prefers_the_hotbar_then_an_empty_slot() {
        let mut inventory = joined();
        inventory.set_creative_mode(true);
        inventory.inner.slots[HOTBAR.start + 3] = stack("stone", 1);
        assert_eq!(inventory.pick(stack("stone", 1)), 3);
        // From the selected slot onwards, the first empty one.
        assert_eq!(inventory.pick(stack("dirt", 1)), 4);
        assert_eq!(look(inventory.main_hand()), look(&stack("dirt", 1)));
        // Something in the main inventory swaps into the hotbar.
        inventory.inner.slots[MAIN.start] = stack("glass", 1);
        assert_eq!(inventory.pick(stack("glass", 1)), 5);
        assert!(inventory.inner.slots[MAIN.start].is_empty());
    }

    #[test]
    fn pickups_fill_the_hand_then_the_first_free_slot() {
        let mut inventory = joined();
        inventory.inner.slots[HOTBAR.start + 2] = stack("stone", 60);
        inventory.inner.slots[MAIN.start] = stack("stone", 10);
        // The selected slot is 0 and empty, so the first stack with room fills first.
        assert!(inventory.add(stack("stone", 20)).is_empty());
        assert_eq!(inventory.inner.slots[HOTBAR.start + 2].count(), 64);
        assert_eq!(inventory.inner.slots[MAIN.start].count(), 26);
        // A full inventory leaves the rest, unless the player is creative.
        for slot in HOTBAR.chain(MAIN) {
            inventory.inner.slots[slot] = stack("dirt", 64);
        }
        assert_eq!(inventory.add(stack("stone", 5)).count(), 5);
        inventory.set_creative_mode(true);
        assert!(inventory.add(stack("stone", 5)).is_empty());
    }

    #[test]
    fn survival_players_cannot_conjure_stacks() {
        let mut inventory = joined();
        assert_eq!(inventory.pick(stack("stone", 1)), 0);
        assert!(inventory.main_hand().is_empty());
        inventory.inner.slots[MAIN.start] = stack("stone", 3);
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
