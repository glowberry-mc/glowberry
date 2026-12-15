use super::{Actor, Behaviour, BlockWorld, flags, relative, set};
use crate::{
    block::{DirectionExt, Effect, HeldItemChange, redstone},
    block_entity::{
        BlockEntityData,
        display::{self, Contents},
    },
    world::World,
};
use glowberry_data::{
    BlockState,
    property::{Direction, FACING, HAS_RECORD, POWERED, WATERLOGGED},
    tags,
};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos, Hand},
};

pub fn read(world: &World, pos: BlockPos) -> Option<&Contents> {
    match &world.block_entity(pos)?.data {
        BlockEntityData::Display(d) => Some(&d.contents),
        _ => None,
    }
}

pub fn write(world: &mut World, pos: BlockPos, slot: usize, stack: ItemStack) -> bool {
    let Some(BlockEntityData::Display(d)) = world.block_entity_mut(pos).map(|be| &mut be.data)
    else {
        return false;
    };
    match &mut d.contents {
        Contents::Shelf(items) => items[slot] = stack,
        Contents::Books { items, last } => {
            items[slot] = stack;
            *last = slot as i32;
        }
        Contents::Disc { .. } => {
            let song = display::song(&stack);
            d.contents = Contents::Disc {
                item: stack,
                song,
                elapsed: song.map(|_| 0),
            };
            if song.is_some() {
                world.start_record(pos);
            }
        }
    }
    true
}

const OCCUPIED: [&str; 6] = [
    "slot_0_occupied",
    "slot_1_occupied",
    "slot_2_occupied",
    "slot_3_occupied",
    "slot_4_occupied",
    "slot_5_occupied",
];

pub fn interrupt(level: &mut BlockWorld<'_>, pos: BlockPos, old: BlockState) {
    if old.get(HAS_RECORD) == Some(true) {
        level.level_event(None, 1011, pos, 0);
    }
}

/// Commit the visible state and comparator changes after a player or machine transfer.
pub fn changed(level: &mut BlockWorld<'_>, pos: BlockPos) {
    let state = level.block(pos);
    match level.world().and_then(|w| read(w, pos)) {
        Some(Contents::Books { items, .. }) => {
            let mut next = state;
            for (key, stack) in OCCUPIED.into_iter().zip(items) {
                next = next
                    .with_str(key, if stack.is_empty() { "false" } else { "true" })
                    .unwrap();
            }
            if next != state {
                level.set_block(pos, next, flags::DEFAULT);
            }
        }
        Some(Contents::Shelf(_)) => level.sync_block_entity(pos),
        Some(Contents::Disc { item, song, .. }) => {
            let next = set(state, HAS_RECORD, !item.is_empty());
            let track = *song;
            if next != state {
                level.set_block(pos, next, flags::SEND);
                if let Some(track) = track {
                    level.level_event(None, 1010, pos, track.id);
                } else {
                    level.level_event(None, 1011, pos, 0);
                }
                level.notify_neighbours(pos, state.block());
            }
        }
        None => {
            if let Some(world) = level.world_mut() {
                chest_changed(world, pos);
            }
        }
    }
    redstone::notify_comparators(level, pos);
}

fn click(
    level: &mut BlockWorld<'_>,
    hit: BlockHit,
    state: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    held: &ItemStack,
) -> bool {
    let pos = hit.pos;
    let Some(contents) = level.world().and_then(|w| read(w, pos)) else {
        return false;
    };
    let mut slot = 0;
    if let Some(face) = state.get(FACING) {
        if hit.face != face {
            return false;
        }
        let [x, y, z] = hit.cursor;
        let across = match face {
            Direction::North => 1. - x,
            Direction::South => x,
            Direction::East => 1. - z,
            Direction::West => z,
            _ => return false,
        };
        slot = if across < 0.375 {
            0
        } else if across < 0.6875 {
            1
        } else {
            2
        };
        if matches!(contents, Contents::Books { .. }) && y < 0.5 {
            slot += 3;
        }
    }
    let Some(old) = contents.items().get(slot) else {
        return false;
    };
    let mut sound = None;
    let mut drop = None;
    let (new, change) = match contents {
        Contents::Shelf(_) => {
            if state.get(POWERED) == Some(true) {
                level.effects.push(Effect::SwapShelves {
                    entity_id: actor.entity_id,
                    pos,
                });
                return true;
            }
            sound = Some(match (held.is_empty(), old.is_empty()) {
                (true, true) => return false,
                (true, false) => "minecraft:block.shelf.take_item",
                (false, true) => "minecraft:block.shelf.place_item",
                _ => "minecraft:block.shelf.single_swap",
            });
            (held.clone(), Some(HeldItemChange::Replace(old.clone())))
        }
        Contents::Books { .. } => {
            let insert = old.is_empty();
            if insert && !tags::item::BOOKSHELF_BOOKS.contains(held.item().0) {
                return true;
            }
            let enchanted =
                if insert { held } else { old }.item().name() == "minecraft:enchanted_book";
            sound = Some(match (insert, enchanted) {
                (true, true) => "minecraft:block.chiseled_bookshelf.insert.enchanted",
                (false, true) => "minecraft:block.chiseled_bookshelf.pickup.enchanted",
                (true, false) => "minecraft:block.chiseled_bookshelf.insert",
                (false, false) => "minecraft:block.chiseled_bookshelf.pickup",
            });
            if insert {
                (
                    held.with_count(1),
                    (!actor.creative)
                        .then(|| HeldItemChange::Replace(held.with_count(held.count() - 1))),
                )
            } else {
                (ItemStack::EMPTY, Some(HeldItemChange::Give(old.clone())))
            }
        }
        Contents::Disc { .. } => {
            if !old.is_empty() {
                drop = Some(old.clone());
                (ItemStack::EMPTY, None)
            } else if display::song(held).is_some() {
                (
                    held.with_count(1),
                    (!actor.creative)
                        .then(|| HeldItemChange::Replace(held.with_count(held.count() - 1))),
                )
            } else {
                return false;
            }
        }
    };
    write(level.world_mut().unwrap(), pos, slot, new);
    changed(level, pos);
    if let Some(sound) = sound {
        level.play_sound(None, pos, sound, 1., 1.);
    }
    if let Some(stack) = drop {
        level.effects.push(Effect::DropItem { pos, stack });
    }
    if let Some(change) = change {
        level.effects.push(Effect::ChangeHeldItem {
            entity_id: actor.entity_id,
            hand,
            change,
        });
    }
    true
}

pub static BOOKS: Behaviour = Behaviour {
    placement: |p, id| {
        Some(set(
            id.default_state(),
            FACING,
            p.look_horizontal().opposite(),
        ))
    },
    interact_item: click,
    comparator_output: |level, pos, _| match level.world().and_then(|w| read(w, pos)) {
        Some(Contents::Books { last, .. }) => (*last + 1) as u8,
        _ => 0,
    },
    ..Behaviour::DEFAULT
};

pub static JUKEBOX: Behaviour = Behaviour {
    reshape: |_, change| {
        if change.direction != Direction::Up {
            return change.state;
        }
        let playlist = tags::block::JUKEBOX_CONTAINERS.contains(change.neighbour.block().0);
        set(
            change.state,
            glowberry_data::property::PLAYLIST_MODE,
            playlist,
        )
    },
    on_write: |level, pos, state, old| {
        if state.get(glowberry_data::property::PLAYLIST_MODE) == Some(true)
            && old.get(glowberry_data::property::PLAYLIST_MODE) != Some(true)
            && let Some(w) = level.world_mut()
        {
            w.start_record(pos);
        }
    },
    after_replacement: |level, pos, old, _| interrupt(level, pos, old),
    interact_item: click,
    comparator_output: |level, pos, _| match level.world().and_then(|w| read(w, pos)) {
        Some(Contents::Disc {
            song: Some(song), ..
        }) => song.signal,
        _ => 0,
    },
    power: |level, pos, _, _| {
        15 * u8::from(
            level
                .world()
                .and_then(|w| read(w, pos))
                .is_some_and(Contents::playing),
        )
    },
    ..Behaviour::DEFAULT
};

pub static SHELF: Behaviour = Behaviour {
    interact_item: click,
    placement: |p, id| {
        let face = if p.face().is_horizontal() {
            p.face()
        } else {
            p.look_horizontal().opposite()
        };
        Some(set(
            set(
                set(id.default_state(), FACING, face),
                WATERLOGGED,
                p.in_water(),
            ),
            POWERED,
            p.level.is_powered(p.pos()),
        ))
    },
    neighbour_changed: |level, pos, state| {
        let power = level.is_powered(pos);
        if state.get(POWERED) != Some(power) {
            let next = set(state, POWERED, power)
                .with_str("side_chain", "unconnected")
                .unwrap();
            level.set_block(pos, next, flags::DEFAULT);
            level.sound_after_updates(
                pos,
                if power {
                    "minecraft:block.shelf.activate"
                } else {
                    "minecraft:block.shelf.deactivate"
                },
            );
        }
    },
    reshape: |level, change| {
        let state = change.state;
        if state.get(POWERED) != Some(true) {
            return state;
        }
        let face = state.get(FACING).unwrap();
        let joins = |dir| {
            let other = level.block(relative(change.pos, dir));
            other.get(POWERED) == Some(true)
                && other.get(FACING) == Some(face)
                && other.get_str("side_chain").is_some()
        };
        let chain = match (joins(face.clockwise()), joins(face.counter_clockwise())) {
            (true, true) => "center",
            (true, false) => "right",
            (false, true) => "left",
            _ => "unconnected",
        };
        state.with_str("side_chain", chain).unwrap()
    },
    ..Behaviour::DEFAULT
};

pub fn swap(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    inventory: &mut crate::inventory::Inventory,
) {
    use crate::inventory::HOTBAR;
    let Some(face) = level.block(pos).get(FACING) else {
        return;
    };
    let mut start = pos;
    for _ in 0..2 {
        if !matches!(
            level.block(start).get_str("side_chain"),
            Some("center" | "right")
        ) {
            break;
        }
        start = relative(start, face.clockwise());
    }
    // The rightmost shelf takes the final three hotbar slots.
    let first = match level.block(start).get_str("side_chain") {
        Some("left")
            if level
                .block(relative(start, face.counter_clockwise()))
                .get_str("side_chain")
                == Some("center") =>
        {
            0
        }
        Some("left") => 1,
        _ => 2,
    };
    let mut changed_any = false;
    for group in first..3 {
        let Some(Contents::Shelf(stored)) = level.world().and_then(|w| read(w, start)) else {
            break;
        };
        let stacks = stored.clone();
        for (i, stack) in stacks.into_iter().enumerate() {
            let slot = HOTBAR.start + 3 * group + i;
            let held = inventory.slot(slot);
            if held.is_empty() && stack.is_empty() {
                continue;
            }
            write(level.world_mut().unwrap(), start, i, held.clone());
            inventory.set_slot(slot, stack);
            changed_any = true;
        }
        changed(level, start);
        if !matches!(
            level.block(start).get_str("side_chain"),
            Some("center" | "left")
        ) {
            break;
        }
        start = relative(start, face.counter_clockwise());
    }
    if changed_any {
        level.play_sound(None, pos, "minecraft:block.shelf.multi_swap", 1., 1.);
    }
}

pub fn is_playlist(world: &World, pos: BlockPos) -> bool {
    world
        .block(pos)
        .get(glowberry_data::property::PLAYLIST_MODE)
        == Some(true)
        && tags::block::JUKEBOX_CONTAINERS
            .contains(world.block(relative(pos, Direction::Up)).block().0)
}

pub fn next(world: &World, chest: BlockPos) -> Option<usize> {
    let storage = world.block_entity(chest)?.as_storage()?;
    storage
        .items
        .iter()
        .position(|stack| display::song(stack).is_some())
}

/// A changed chest wakes the jukebox for one selection pass.
pub fn chest_changed(world: &mut World, chest: BlockPos) {
    if tags::block::JUKEBOX_CONTAINERS.contains(world.block(chest).block().0) {
        let pos = relative(chest, Direction::Down);
        if is_playlist(world, pos) {
            world.start_record(pos);
        }
    }
}

/// At a natural boundary the old disc rejoins the queue. A manual eject
/// has already removed it, so only the remaining chest slots participate.
pub fn advance(level: &mut BlockWorld<'_>, pos: BlockPos) {
    let world = level.world_mut().unwrap();
    if !is_playlist(world, pos) {
        return;
    }
    let chest = relative(pos, Direction::Up);
    let Some(Contents::Disc { item, .. }) = read(world, pos) else {
        return;
    };
    let old = item.clone();
    let incoming = if let Some(slot) = next(world, chest) {
        let Some(storage) = world
            .block_entity_mut(chest)
            .and_then(|be| be.as_storage_mut())
        else {
            return;
        };
        let items = &mut storage.items[..storage.kind.slots()];
        let incoming = std::mem::take(&mut items[slot]);
        if !old.is_empty() {
            let tail = items
                .iter()
                .rposition(|stack| !stack.is_empty())
                .map_or(slot, |i| i + 1);
            let target = if tail < items.len() { tail } else { slot };
            items[target] = old;
        }
        world.container_changes.push(chest);
        incoming
    } else if !old.is_empty() {
        old
    } else {
        return;
    };
    let occupied = world.block(pos).get(HAS_RECORD) == Some(true);
    write(world, pos, 0, incoming);
    if occupied
        && let Some(Contents::Disc {
            song: Some(song), ..
        }) = read(world, pos)
    {
        let id = song.id;
        level.level_event(None, 1010, pos, id);
        redstone::notify_comparators(level, pos);
    } else {
        changed(level, pos);
    }
}
