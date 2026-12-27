//! Inventory access for blocks that move items through a face.

use glowberry_data::{
    BlockId, BlockState,
    property::{Direction, ENABLED, FACING},
    tags,
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    BlockEntityData, STORAGE_SLOTS, StorageBlockEntity, StorageKind,
    furnace::{self, Furnace, FurnaceKind},
};
use crate::{
    block::{BlockWorld, Rules},
    container::resolve_chest_pair,
    inventory::{max_size, same_kind},
    world::World,
};

pub const HOPPER_DELAY: i32 = 8;

pub fn hopper_facing(state: BlockState) -> Option<Direction> {
    if state.get(ENABLED) == Some(true) {
        state.get(FACING)
    } else {
        None
    }
}

pub enum HopperContents {
    PendingLoot,
    Empty,
    Partial,
    Full,
}

impl HopperContents {
    pub fn read(storage: &StorageBlockEntity) -> Self {
        if storage
            .extra
            .as_deref()
            .and_then(|nbt| nbt.str("LootTable"))
            .is_some()
        {
            return Self::PendingLoot;
        }
        let items = &storage.items[..StorageKind::Hopper.slots()];
        if items.iter().all(ItemStack::is_empty) {
            Self::Empty
        } else if items
            .iter()
            .all(|stack| !stack.is_empty() && stack.count() == max_size(stack))
        {
            Self::Full
        } else {
            Self::Partial
        }
    }
}

/// A block with no inventory can still consume an item offered to a face
/// or provide one to a hopper below. The callback commits the transfer.
pub type PushOne = fn(&mut BlockWorld<'_>, BlockPos, Direction, &ItemStack) -> bool;
pub type PullBelow =
    fn(&mut BlockWorld<'_>, BlockPos, &mut dyn FnMut(&mut World, &ItemStack) -> bool) -> bool;

/// Hooks for a block registered through `Rules::register_container`.
/// The slot slice gives the order in which a machine sees that face.
pub struct ContainerRules {
    /// For blocks whose state represents the contents instead of slots.
    pub push_one: Option<PushOne>,
    pub pull_below: Option<PullBelow>,
    pub slot_count: usize,
    pub face_slots: Option<fn(Direction) -> &'static [usize]>,
    pub accepts: fn(Direction, usize, &ItemStack, &ItemStack) -> bool,
    pub limit: fn(usize) -> i32,
    pub can_pull: fn(Direction, usize, &ItemStack) -> bool,
    pub items: fn(&World, BlockPos) -> &[ItemStack],
    pub set: fn(&mut World, BlockPos, usize, ItemStack) -> bool,
    /// Rolls what loot is still to come, and says whether the slots can be
    /// used, as `World::roll_container_loot` does.
    pub unpack: Option<fn(&mut World, BlockPos) -> bool>,
    pub pair: bool,
    /// Whether comparators find out when a command puts this in a slot. For
    /// some blocks they don't until something else has them look.
    pub command_tells: fn(&ItemStack) -> bool,
}

impl ContainerRules {
    /// A container with no accessible slots still covers a hopper's pickup area.
    pub const OPAQUE: Self = Self {
        push_one: None,
        pull_below: None,
        slot_count: 0,
        face_slots: None,
        accepts: |_, _, _, _| true,
        limit: |_| 99,
        can_pull: |_, _, _| true,
        items: |_, _| &[],
        set: |_, _, _, _| false,
        unpack: None,
        pair: false,
        command_tells: |_| true,
    };
}

const STORAGE: ContainerRules = ContainerRules {
    slot_count: STORAGE_SLOTS,
    items: |world, pos| {
        world
            .block_entity(pos)
            .and_then(|entry| entry.as_storage())
            .map_or(&[], |storage| &storage.items[..storage.kind.slots()])
    },
    set: set_storage,
    unpack: Some(|world, pos| world.roll_container_loot(pos, 0.0, None, Default::default())),
    ..ContainerRules::OPAQUE
};
static CHEST: ContainerRules = ContainerRules {
    pair: true,
    ..STORAGE
};
static BARREL: ContainerRules = STORAGE;
static DISPENSER: ContainerRules = ContainerRules {
    slot_count: 9,
    ..STORAGE
};
static CRAFTER: ContainerRules = ContainerRules {
    slot_count: 9,
    ..STORAGE
};
static HOPPER: ContainerRules = ContainerRules {
    slot_count: 5,
    command_tells: |_| false,
    ..STORAGE
};
static STAND: ContainerRules = ContainerRules {
    slot_count: 5,
    face_slots: Some(|face| match face {
        Direction::Up => &[3],
        Direction::Down => &[0, 1, 2, 3],
        _ => &[0, 1, 2, 4],
    }),
    accepts: |_, slot, current, incoming| {
        (slot >= 3 || current.is_empty()) && super::brewing::accepts(slot, incoming)
    },
    limit: |slot| if slot < 3 { 1 } else { 99 },
    can_pull: |_, slot, stack| slot != 3 || stack.item() == glowberry_data::GLASS_BOTTLE,
    ..STORAGE
};
static SHULKER: ContainerRules = ContainerRules {
    accepts: |_, _, _, incoming| !tags::item::SHULKER_BOXES.contains(u32::from(incoming.item().0)),
    ..STORAGE
};
const FURNACE_RULES: ContainerRules = ContainerRules {
    slot_count: furnace::SLOTS,
    face_slots: Some(|face| match face {
        Direction::Up => &[furnace::INPUT],
        Direction::Down => &[furnace::OUTPUT, furnace::FUEL],
        _ => &[furnace::FUEL],
    }),
    can_pull: |face, slot, stack| {
        face != Direction::Down
            || slot != furnace::FUEL
            || tags::item::FURNACE_FUEL_BOTTOM_TAKEABLE.contains(u32::from(stack.item().0))
    },
    items: |world, pos| {
        world
            .block_entity(pos)
            .and_then(|entry| entry.as_furnace())
            .map_or(&[], |furnace| &furnace.items)
    },
    set: set_furnace,
    ..ContainerRules::OPAQUE
};
static FURNACE: ContainerRules = ContainerRules {
    accepts: |_, slot, current, stack| furnace_accepts(FurnaceKind::Furnace, slot, current, stack),
    ..FURNACE_RULES
};
static BLAST_FURNACE: ContainerRules = ContainerRules {
    accepts: |_, slot, current, stack| {
        furnace_accepts(FurnaceKind::BlastFurnace, slot, current, stack)
    },
    ..FURNACE_RULES
};
static SMOKER: ContainerRules = ContainerRules {
    accepts: |_, slot, current, stack| furnace_accepts(FurnaceKind::Smoker, slot, current, stack),
    ..FURNACE_RULES
};
const DISPLAY: ContainerRules = ContainerRules {
    items: |w, p| crate::block::display::read(w, p).map_or(&[], super::display::Contents::items),
    set: crate::block::display::write,
    ..ContainerRules::OPAQUE
};
static POT: ContainerRules = ContainerRules {
    unpack: Some(|world, pos| crate::block::display::unpack_pot(world, pos, true)),
    slot_count: 1,
    command_tells: |_| false,
    ..DISPLAY
};
static SHELF: ContainerRules = ContainerRules {
    slot_count: 3,
    ..DISPLAY
};
static BOOKS: ContainerRules = ContainerRules {
    slot_count: 6,
    limit: |_| 1,
    accepts: |_, _, current, item| {
        current.is_empty() && tags::item::BOOKSHELF_BOOKS.contains(item.item().0)
    },
    // Anything else is taken without a word and goes nowhere.
    set: |world, pos, slot, stack| {
        if stack.is_empty() || tags::item::BOOKSHELF_BOOKS.contains(stack.item().0) {
            return (DISPLAY.set)(world, pos, slot, stack);
        }
        true
    },
    ..DISPLAY
};
static JUKEBOX: ContainerRules = ContainerRules {
    slot_count: 1,
    limit: |_| 1,
    accepts: |_, _, current, item| current.is_empty() && super::display::song(item).is_some(),
    command_tells: |stack| !stack.is_empty(),
    ..DISPLAY
};

pub fn register_vanilla(rules: &mut Rules, block: BlockId) {
    let definition = match block.data().block_entity_type().map(|ty| ty.name()) {
        Some("minecraft:chest" | "minecraft:trapped_chest") => &CHEST,
        Some("minecraft:barrel") => &BARREL,
        Some("minecraft:dispenser" | "minecraft:dropper") => &DISPENSER,
        Some("minecraft:hopper") => &HOPPER,
        Some("minecraft:shulker_box") => &SHULKER,
        Some("minecraft:furnace") => &FURNACE,
        Some("minecraft:blast_furnace") => &BLAST_FURNACE,
        Some("minecraft:smoker") => &SMOKER,
        Some("minecraft:brewing_stand") => &STAND,
        Some("minecraft:crafter") => &CRAFTER,
        Some(super::display::POT) => &POT,
        Some("minecraft:shelf") => &SHELF,
        Some("minecraft:chiseled_bookshelf") => &BOOKS,
        Some("minecraft:jukebox") => &JUKEBOX,
        _ => return,
    };
    rules.register_container(block, definition);
}

/// A pair of chest halves is one inventory, in the same order as its menu.
#[derive(Clone, Copy)]
pub struct Container {
    first: BlockPos,
    second: Option<BlockPos>,
    pub(crate) rules: &'static ContainerRules,
}

impl Container {
    pub fn at(world: &World, rules: &Rules, pos: BlockPos) -> Option<Self> {
        Self::at_state(world, rules, pos, world.block(pos))
    }

    pub fn at_state(
        world: &World,
        rules: &Rules,
        pos: BlockPos,
        state: BlockState,
    ) -> Option<Self> {
        if state.data().is_air() {
            return None;
        }
        let rules = rules.container(state.block())?;
        let (first, second) = if rules.pair {
            resolve_chest_pair(pos, |at| if at == pos { state } else { world.block(at) })
        } else {
            (pos, None)
        };
        Some(Self {
            first,
            second,
            rules,
        })
    }

    /// Only what the block itself holds, even when it is half of a pair.
    pub fn single(world: &World, rules: &Rules, pos: BlockPos) -> Option<Self> {
        let rules = rules.container(world.block(pos).block())?;
        Some(Self {
            first: pos,
            second: None,
            rules,
        })
    }

    pub fn hopper(pos: BlockPos) -> Self {
        Self {
            first: pos,
            second: None,
            rules: &HOPPER,
        }
    }

    /// Has the loot in it rolled, and says whether its slots can be used.
    #[must_use]
    pub fn unpack(self, world: &mut World) -> bool {
        self.rules.unpack.is_none_or(|unpack| {
            let first = unpack(world, self.first);
            self.second.is_none_or(|second| unpack(world, second)) && first
        })
    }

    pub fn slots(self, face: Direction) -> &'static [usize] {
        const SLOTS: [usize; STORAGE_SLOTS * 2] = {
            let mut slots = [0; STORAGE_SLOTS * 2];
            let mut i = 0;
            while i < slots.len() {
                slots[i] = i;
                i += 1;
            }
            slots
        };
        if let Some(slots) = self.rules.face_slots {
            return slots(face);
        }
        &SLOTS[..self.rules.slot_count * (1 + usize::from(self.second.is_some()))]
    }

    fn location(self, slot: usize) -> (BlockPos, usize) {
        if let Some(second) = self.second
            && slot >= self.rules.slot_count
        {
            return (second, slot - self.rules.slot_count);
        }
        (self.first, slot)
    }

    pub fn get(self, world: &World, slot: usize) -> &ItemStack {
        let (pos, slot) = self.location(slot);
        (self.rules.items)(world, pos)
            .get(slot)
            .unwrap_or(&ItemStack::EMPTY)
    }

    /// Consume face entries up to the next item. A failed insert may change
    /// the world, so only the remaining slot numbers survive the attempt.
    pub(crate) fn next_pull<'a>(
        self,
        world: &'a World,
        slots: &mut &[usize],
    ) -> Option<(usize, &'a ItemStack)> {
        while let Some(&slot) = slots.first() {
            let (pos, index) = self.location(slot);
            let items = (self.rules.items)(world, pos);
            // Only the default face order is contiguous within each half.
            let count = if self.rules.face_slots.is_some() {
                1
            } else {
                self.rules.slot_count - index
            };
            let end = items.len().min(index.saturating_add(count));
            let available = items.get(index..end).unwrap_or_default();
            for (offset, stack) in available.iter().enumerate() {
                let slot = slot + offset;
                if !stack.is_empty() && self.can_pull(Direction::Down, slot, stack) {
                    *slots = &slots[offset + 1..];
                    return Some((slot, stack));
                }
            }
            *slots = &slots[count..];
        }
        None
    }

    pub fn set(self, world: &mut World, slot: usize, stack: ItemStack) -> bool {
        let (pos, slot) = self.location(slot);
        (self.rules.set)(world, pos, slot, stack)
    }

    pub fn positions(self) -> (BlockPos, Option<BlockPos>) {
        (self.first, self.second)
    }

    pub fn changed(self, world: &mut World) {
        world.container_changes.push(self.first);
        world.container_changes.extend(self.second);
    }

    fn contents<'a>(self, world: &'a World) -> impl Fn(usize) -> &'a ItemStack + Copy {
        let first = (self.rules.items)(world, self.first);
        let second = self
            .second
            .map_or(&[][..], |pos| (self.rules.items)(world, pos));
        move |slot| {
            if self.second.is_some() && slot >= self.rules.slot_count {
                second.get(slot - self.rules.slot_count)
            } else {
                first.get(slot)
            }
            .unwrap_or(&ItemStack::EMPTY)
        }
    }

    pub fn full(self, world: &World, face: Direction) -> bool {
        let get = self.contents(world);
        self.slots(face).iter().all(|&slot| {
            let stack = get(slot);
            !stack.is_empty() && stack.count() >= max_size(stack)
        })
    }

    pub fn can_pull(self, face: Direction, slot: usize, stack: &ItemStack) -> bool {
        (self.rules.can_pull)(face, slot, stack)
    }

    /// Loot checks the slot itself, without a hopper's face restrictions.
    pub fn accepts_loot(self, world: &World, slot: usize, incoming: &ItemStack) -> bool {
        let current = self.get(world, slot);
        if std::ptr::eq(self.rules, &CRAFTER)
            && let Some(storage) = world.block_entity(self.first).and_then(|e| e.as_storage())
            && let super::StorageItems::Crafter {
                slots, disabled, ..
            } = &*storage.items
        {
            let enabled = |i: usize| disabled & (1 << i) == 0;
            return enabled(slot)
                && (current.is_empty()
                    || current.count() < max_size(current)
                        && !slots.iter().enumerate().any(|(i, other)| {
                            enabled(i)
                                && (other.is_empty()
                                    || same_kind(other, incoming)
                                        && other.count() < current.count())
                        }));
        }
        (self.rules.accepts)(Direction::Up, slot, current, incoming)
    }

    /// A compatible stack counts as a successful merge even if it was full.
    pub fn insert_loot(self, world: &mut World, incoming: &ItemStack) -> bool {
        let mut left = incoming.count();
        let mut accepted = false;
        for slot in 0..self.rules.slot_count {
            if !self.accepts_loot(world, slot, incoming) {
                continue;
            }
            let current = self.get(world, slot);
            if !current.is_empty() && !same_kind(current, incoming) {
                continue;
            }
            let limit = max_size(incoming).min((self.rules.limit)(slot));
            let count = current.count();
            let added = left.min((limit - count).max(0));
            if added == 0 || self.set(world, slot, incoming.with_count(count + added)) {
                accepted = true;
                left -= added;
                if left == 0 {
                    break;
                }
            }
        }
        accepted
    }

    /// Inserts in slot order, returning the number of items accepted.
    pub fn insert(
        self,
        world: &mut World,
        face: Direction,
        incoming: &ItemStack,
        from_hopper: Option<u16>,
    ) -> i32 {
        if std::ptr::eq(self.rules, &CRAFTER) {
            let mut added = 0;
            while added < incoming.count() {
                let slot = match world.block_entity(self.first).and_then(|e| e.as_storage()) {
                    None => 0,
                    Some(storage) => {
                        let super::StorageItems::Crafter {
                            slots, disabled, ..
                        } = &*storage.items
                        else {
                            break;
                        };
                        let Some((slot, _)) = slots
                            .iter()
                            .enumerate()
                            .filter(|(i, s)| {
                                disabled & (1 << i) == 0
                                    && (s.is_empty()
                                        || same_kind(s, incoming) && s.count() < max_size(incoming))
                            })
                            .min_by_key(|(_, s)| s.count())
                        else {
                            break;
                        };
                        slot
                    }
                };
                let count = self.get(world, slot).count();
                if !self.set(world, slot, incoming.with_count(count + 1)) {
                    break;
                }
                added += 1;
            }
            return added;
        }
        let mut remaining = incoming.count();
        let mut slots = self.slots(face).iter();
        // Even a rejected write can change the inventory. Keep only the
        // remaining face slots between attempts.
        while !slots.as_slice().is_empty() {
            let get = self.contents(world);
            let Some((slot, current, added)) = slots.find_map(|&slot| {
                let current = get(slot);
                if !(current.is_empty() || same_kind(current, incoming))
                    || !(self.rules.accepts)(face, slot, current, incoming)
                {
                    return None;
                }
                let limit = max_size(incoming).min((self.rules.limit)(slot));
                let added = remaining.min(limit - current.count());
                (added > 0).then_some((slot, current, added))
            }) else {
                break;
            };
            let stack = incoming.with_count(current.count() + added);
            let empty_hopper = std::ptr::eq(self.rules, &HOPPER)
                && current.is_empty()
                && (self.rules.items)(world, self.first)
                    .iter()
                    .all(ItemStack::is_empty);
            if !self.set(world, slot, stack) {
                continue;
            }
            if empty_hopper {
                let tick = world.game_time() as u16;
                if let Some(hopper) = world
                    .block_entity(self.first)
                    .and_then(|be| be.as_storage())
                {
                    let clock = world.hopper_clock(hopper);
                    let already_ticked = from_hopper.is_some_and(|sender| {
                        tick.wrapping_sub(hopper.last_transfer_tick.get())
                            <= tick.wrapping_sub(sender)
                    });
                    if hopper.cooldown_at(clock) <= HOPPER_DELAY
                        && let Some(hopper) = world
                            .block_entity_mut(self.first)
                            .and_then(|be| be.as_storage_mut())
                    {
                        hopper.set_cooldown(clock, HOPPER_DELAY - i32::from(already_ticked));
                    }
                }
            }
            remaining -= added;
            if remaining == 0 {
                break;
            }
        }
        incoming.count() - remaining
    }
}

fn set_storage(world: &mut World, pos: BlockPos, slot: usize, stack: ItemStack) -> bool {
    if let Some(storage) = world
        .block_entity_mut(pos)
        .and_then(|be| be.as_storage_mut())
    {
        storage.set_slot(slot, stack);
        return true;
    }
    if world.block_entity(pos).is_some() {
        return false;
    }
    let Some(kind) = StorageKind::for_block(world.block(pos).block()) else {
        return false;
    };
    let mut storage = StorageBlockEntity::new(kind);
    storage.set_slot(slot, stack);
    world.set_block_entity(pos, BlockEntityData::Storage(storage));
    true
}

fn set_furnace(world: &mut World, pos: BlockPos, slot: usize, stack: ItemStack) -> bool {
    if let Some(furnace) = world
        .block_entity_mut(pos)
        .and_then(|be| be.as_furnace_mut())
    {
        furnace.set_slot(slot, stack);
        return true;
    }
    if world.block_entity(pos).is_some() {
        return false;
    }
    let Some(kind) = FurnaceKind::from_id(world.block(pos).block().name()) else {
        return false;
    };
    let mut furnace = Furnace::new(kind);
    furnace.set_slot(slot, stack);
    world.set_block_entity(pos, BlockEntityData::Furnace(Box::new(furnace)));
    true
}

fn furnace_accepts(
    kind: FurnaceKind,
    slot: usize,
    current: &ItemStack,
    incoming: &ItemStack,
) -> bool {
    match slot {
        furnace::INPUT => true,
        furnace::FUEL => kind.is_fuel(incoming) || is_bucket(incoming) && !is_bucket(current),
        _ => false,
    }
}

fn is_bucket(stack: &ItemStack) -> bool {
    stack.item().name() == "minecraft:bucket"
}
