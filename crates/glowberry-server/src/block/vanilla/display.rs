use super::{Actor, Behaviour, BlockWorld, flags, relative, set};
use crate::game::tables::Stage;
use crate::{
    block::{DirectionExt, Effect, HeldItemChange, redstone},
    block_entity::{
        BlockEntityData, Retry,
        display::{self, Contents},
    },
    world::World,
};
use glowberry_data::{
    BlockState,
    property::{
        CHEST_TYPE, ChestHalf, Direction, FACING, HAS_RECORD, PLAYLIST_MODE, POWERED, WATERLOGGED,
    },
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

/// What the pot at `pos` is still to be filled from, as `Display::pending`.
fn pending(world: &World, pos: BlockPos) -> Option<(&str, i64, &Retry)> {
    match &world.block_entity(pos)?.data {
        BlockEntityData::Display(d) => d.pending(),
        _ => None,
    }
}

/// Rolls what a pot is still to hold, and says whether it can be used. A
/// table that was stopped stays for the next try, which a `machine` has to
/// wait for as it does at a chest.
#[must_use]
pub fn unpack_pot(world: &mut World, pos: BlockPos, machine: bool) -> bool {
    let now = world.game_time();
    let Some((table, seed, retry)) = pending(world, pos) else {
        return true;
    };
    if machine && retry.holds_back(table, now) {
        return false;
    }
    let table = table.to_owned();
    let item = crate::loot::single_stack(world, &table, seed, 0., Stage::beside(pos));
    let Ok(item) = item else {
        if machine && let Some((_, _, retry)) = pending(world, pos) {
            retry.stopped(&table, now);
        }
        return false;
    };
    let BlockEntityData::Display(d) = &mut world.block_entity_mut(pos).unwrap().data else {
        unreachable!()
    };
    d.extra.remove("LootTable");
    d.extra.remove("LootTableSeed");
    d.contents = Contents::pot(item);
    true
}

pub fn write(world: &mut World, pos: BlockPos, slot: usize, stack: ItemStack) -> bool {
    let now = world.game_time();
    let Some(BlockEntityData::Display(d)) = world.block_entity_mut(pos).map(|be| &mut be.data)
    else {
        return false;
    };
    match &mut d.contents {
        Contents::Pot(item, _) => *item = stack,
        Contents::Shelf(items) => items[slot] = stack,
        Contents::Books { items, last } => {
            if !items[slot].is_empty() || !stack.is_empty() {
                items[slot] = stack;
                *last = slot as i32;
            }
        }
        Contents::Disc { position, .. } => {
            let position = *position;
            d.contents = d.contents.with_disc(stack, position, now);
            if d.contents.playing() {
                world.wake_inventory_at(pos);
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

/// The music stops, for whoever listens and then for the clients.
pub fn stop(level: &mut BlockWorld<'_>, pos: BlockPos) {
    level.emit_machine_event(pos, glowberry_data::game_event::JUKEBOX_STOP_PLAY);
    level.level_event(None, 1011, pos, 0);
}

/// Commit the visible state and comparator changes after a player or machine transfer.
pub fn changed(level: &mut BlockWorld<'_>, pos: BlockPos) {
    commit(level, pos, true);
}

/// Commit what a command put in the slots at `pos`. Unless the block's rules
/// have it `tell` the blocks around it, they only find out later.
pub fn commit(level: &mut BlockWorld<'_>, pos: BlockPos, tell: bool) {
    settle(level, pos, tell, false);
}

/// A book in the player's `hand` is their doing, which the click sends itself.
fn settle(level: &mut BlockWorld<'_>, pos: BlockPos, tell: bool, hand: bool) {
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
                if hand {
                    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, next);
                } else {
                    level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_CHANGE);
                }
            }
        }
        Some(Contents::Shelf(_) | Contents::Pot(..)) => level.sync_block_entity(pos),
        Some(Contents::Disc {
            item,
            song,
            stop_pending,
            ..
        }) => {
            let next = set(state, HAS_RECORD, !item.is_empty());
            let track = *song;
            let stopping = *stop_pending;
            level.set_block(pos, next, flags::SEND);
            // One disc can take the place of another.
            level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_CHANGE);
            if let Some(track) = track {
                level.level_event(None, 1010, pos, track.id);
            } else if stopping {
                stop(level, pos);
            }
            if next != state && tell {
                level.notify_neighbours(pos, state.block());
            }
        }
        None => {
            if let Some(world) = level.world_mut() {
                chest_changed(world, pos);
            }
        }
    }
    if tell {
        redstone::notify_comparators(level, pos);
    }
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
    if state.block() == glowberry_data::block::DECORATED_POT.block()
        && let Some(world) = level.world_mut()
        && !unpack_pot(world, pos, false)
    {
        return true;
    }
    let Some(contents) = level.world().and_then(|w| read(w, pos)) else {
        return false;
    };
    let mut slot = 0;
    if !matches!(contents, Contents::Pot(..))
        && let Some(face) = state.get(FACING)
    {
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
    let plays = matches!(contents, Contents::Disc { .. });
    let (new, change) = match contents {
        Contents::Pot(..) => {
            use crate::inventory::{max_size, same_kind};
            let accepts = !held.is_empty()
                && (old.is_empty() || (same_kind(old, held) && old.count() < max_size(old)));
            let count = old.count() + 1;
            // Heard whether or not anything goes in.
            level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, state);
            if !accepts {
                level.play_sound(
                    None,
                    pos,
                    "minecraft:block.decorated_pot.insert_fail",
                    1.,
                    1.,
                );
                level.queue_block_event(pos, 1, 1);
                return true;
            }
            level.queue_block_event(pos, 1, 0);
            let pitch = 0.7 + 0.5 * count as f32 / max_size(held) as f32;
            level.play_sound(None, pos, "minecraft:block.decorated_pot.insert", 1., pitch);
            level.effects.push(Effect::PotInsert(pos));
            actor.used(level, held);
            (
                held.with_count(count),
                (!actor.creative)
                    .then(|| HeldItemChange::Replace(held.with_count(held.count() - 1))),
            )
        }
        Contents::Shelf(_) => {
            if state.get(POWERED) == Some(true) {
                level.effects.push(Effect::SwapShelves {
                    entity_id: actor.entity_id,
                    pos,
                });
                return true;
            }
            let empty = (held.is_empty(), old.is_empty());
            let change =
                (!actor.creative || !old.is_empty()).then(|| HeldItemChange::Replace(old.clone()));
            // Heard whether or not anything changes hands, and nobody answers for it.
            level.emit_machine_event(pos, glowberry_data::game_event::ITEM_INTERACT_FINISH);
            sound = Some(match empty {
                (true, true) => return false,
                (true, false) => "minecraft:block.shelf.take_item",
                (false, true) => "minecraft:block.shelf.place_item",
                _ => "minecraft:block.shelf.single_swap",
            });
            (held.clone(), change)
        }
        Contents::Books { .. } => {
            let insert = old.is_empty();
            if insert && state.get_str(OCCUPIED[slot]) == Some("true") {
                // A command can set the bit without supplying a book.
                settle(level, pos, true, true);
                return true;
            }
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
            } else if state.get(HAS_RECORD) == Some(true) {
                return true;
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
    let inserted = plays && !new.is_empty();
    let taken = new.is_empty();
    write(level.world_mut().unwrap(), pos, slot, new);
    settle(level, pos, true, taken);
    if inserted {
        actor.award(level, glowberry_data::custom_stat::PLAY_RECORD);
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, state);
    }
    if let Some(sound) = sound {
        level.play_sound(None, pos, sound, 1., 1.);
    }
    if let Some(stack) = drop {
        let above = relative(pos, Direction::Up);
        let pos =
            if playlist_container(level.block(above)) && state.get(PLAYLIST_MODE) == Some(true) {
                relative(above, Direction::Up)
            } else {
                above
            };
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

fn shatter(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    hit: crate::block::ProjectileHit,
) {
    if !hit.is_impact() || !super::projectile_may_break(level, hit) {
        return;
    }
    let cracked = set(state, glowberry_data::property::CRACKED, true);
    level.level_event(
        None,
        glowberry_protocol::packets::block::LevelEvent::DESTROY_BLOCK,
        pos,
        i32::from(cracked.id()),
    );
    crate::loot::shed(level, pos, cracked);
    level.clear_block(pos);
    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_DESTROY, cracked);
}

pub static POT: Behaviour = Behaviour {
    projectile_hit: Some(shatter),
    placement: |p, id| {
        Some(set(
            set(id.default_state(), FACING, p.look_horizontal()),
            WATERLOGGED,
            p.in_water(),
        ))
    },
    interact_item: click,
    block_event: |_, _, _, kind, _| kind == 1,
    comparator_output: |level, pos, _, _| {
        level
            .world()
            .and_then(|w| read(w, pos))
            .map_or(0, |pot| crate::block::inventory_signal(pot.items()))
    },
    ..Behaviour::DEFAULT
};

pub static BOOKS: Behaviour = Behaviour {
    placement: |p, id| {
        Some(set(
            id.default_state(),
            FACING,
            p.look_horizontal().opposite(),
        ))
    },
    interact_item: click,
    comparator_output: |level, pos, _, _| match level.world().and_then(|w| read(w, pos)) {
        Some(Contents::Books { last, .. }) => (*last + 1) as u8,
        _ => 0,
    },
    ..Behaviour::DEFAULT
};

fn playlist_container(state: BlockState) -> bool {
    tags::block::JUKEBOX_CONTAINERS.contains(state.block().0)
        && state
            .get(CHEST_TYPE)
            .is_none_or(|half| half == ChestHalf::Single)
}

pub static JUKEBOX: Behaviour = Behaviour {
    placement: |p, id| {
        let above = p.level.block(relative(p.pos(), Direction::Up));
        Some(set(
            id.default_state(),
            PLAYLIST_MODE,
            playlist_container(above),
        ))
    },
    reshape: |_, change| {
        if change.direction != Direction::Up {
            return change.state;
        }
        let playlist = playlist_container(change.neighbour);
        set(change.state, PLAYLIST_MODE, playlist)
    },
    on_write: |level, pos, state, old| {
        if state.get(PLAYLIST_MODE) == Some(true)
            && old.get(PLAYLIST_MODE) != Some(true)
            && let Some(w) = level.world_mut()
        {
            w.wake_inventory_at(pos);
        }
    },
    // Even an empty one says so.
    gone: stop,
    interact_item: click,
    comparator_output: |level, pos, _, _| match level.world().and_then(|w| read(w, pos)) {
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
    comparator_output: |level, pos, state, direction| {
        if state.get(FACING) != Some(direction) {
            return 0;
        }
        let Some(Contents::Shelf(items)) = level.world().and_then(|w| read(w, pos)) else {
            return 0;
        };
        items.iter().enumerate().fold(0, |mask, (slot, item)| {
            mask | (u8::from(!item.is_empty()) << slot)
        })
    },
    interact_item: click,
    placement: |p, id| {
        let face = p.look_horizontal().opposite();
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
            level.play_sound(
                None,
                pos,
                if power {
                    "minecraft:block.shelf.activate"
                } else {
                    "minecraft:block.shelf.deactivate"
                },
                1.,
                1.,
            );
        }
    },
    on_write: |level, pos, state, old| {
        if state.get(POWERED) == Some(true) && old.get(POWERED) != Some(true) {
            join_shelves(level, pos, state);
        } else if state.block() == old.block() && state.get(POWERED) != old.get(POWERED) {
            split_shelves(level, pos, old);
        }
    },
    after_replacement: |level, pos, old, _| split_shelves(level, pos, old),
    ..Behaviour::DEFAULT
};

/// Only the links held by the departing shelf break. Its neighbours
/// wait for a fresh activation before joining another group.
fn split_shelves(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let face = state.get(FACING).unwrap();
    let side = state.get_str("side_chain");
    for (direction, end, own) in [
        (face.clockwise(), "left", "right"),
        (face.counter_clockwise(), "right", "left"),
    ] {
        if side != Some("center") && side != Some(own) {
            continue;
        }
        let at = relative(pos, direction);
        let other = level.block(at);
        if other.get(FACING) != Some(face) {
            continue;
        }
        let remaining = match other.get_str("side_chain") {
            Some("center") => own,
            Some(side) if side == end => "unconnected",
            _ => continue,
        };
        level.set_block(
            at,
            other.with_str("side_chain", remaining).unwrap(),
            flags::DEFAULT,
        );
    }
}

/// A shelf can bridge two singles or extend one pair. The existing
/// neighbours change first, starting on the left as seen from the front.
fn join_shelves(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let face = state.get(FACING).unwrap();
    let mut joined = "unconnected";
    let mut room = 2;
    for (direction, end, own) in [
        (face.clockwise(), "left", "right"),
        (face.counter_clockwise(), "right", "left"),
    ] {
        let at = relative(pos, direction);
        let other = level.block(at);
        if other.get(POWERED) != Some(true) || other.get(FACING) != Some(face) {
            continue;
        }
        let side = match other.get_str("side_chain") {
            Some("unconnected") => end,
            Some(side)
                if side == own
                    && room == 2
                    && level.block(relative(at, direction)).get_str("side_chain") == Some(end) =>
            {
                room -= 1;
                "center"
            }
            _ => continue,
        };
        level.set_block(
            at,
            other.with_str("side_chain", side).unwrap(),
            flags::DEFAULT,
        );
        joined = if joined == "unconnected" {
            own
        } else {
            "center"
        };
        room -= 1;
        if room == 0 {
            break;
        }
    }
    if joined != "unconnected" {
        level.set_block(
            pos,
            state.with_str("side_chain", joined).unwrap(),
            flags::DEFAULT,
        );
    }
}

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
    level.emit_machine_event(pos, glowberry_data::game_event::ENTITY_INTERACT);
    if changed_any {
        level.play_sound(None, pos, "minecraft:block.shelf.multi_swap", 1., 1.);
    }
}

pub fn is_playlist(world: &World, pos: BlockPos) -> bool {
    world.block(pos).get(PLAYLIST_MODE) == Some(true)
        && playlist_container(world.block(relative(pos, Direction::Up)))
}

/// A changed chest wakes the jukebox for one selection pass.
pub fn chest_changed(world: &mut World, chest: BlockPos) {
    if tags::block::JUKEBOX_CONTAINERS.contains(world.block(chest).block().0) {
        let pos = relative(chest, Direction::Down);
        if is_playlist(world, pos) {
            world.wake_inventory_at(pos);
        }
    }
}

/// Swap the finished disc into the chosen slot. A manual eject has
/// already removed it, so the selected slot then becomes empty.
pub fn advance(level: &mut BlockWorld<'_>, pos: BlockPos) {
    let world = level.world_mut().unwrap();
    if !is_playlist(world, pos) {
        return;
    }
    let chest = relative(pos, Direction::Up);
    let Some(Contents::Disc { item, position, .. }) = read(world, pos) else {
        return;
    };
    let next = world
        .block_entity(chest)
        .and_then(|be| be.as_storage())
        .and_then(|storage| {
            let slots = storage.kind.slots();
            let start = position.saturating_add(1).rem_euclid(slots as i32) as usize;
            (start..slots)
                .chain(0..start)
                .find(|&i| display::song(&storage.items[i]).is_some())
        });
    let mut incoming = item.clone();
    if let Some(slot) = next {
        let storage = world
            .block_entity_mut(chest)
            .unwrap()
            .as_storage_mut()
            .unwrap();
        std::mem::swap(&mut storage.items[slot], &mut incoming);
        world.container_changes.push(chest);
    } else if incoming.is_empty() && *position == -1 {
        return;
    }
    let occupied = world.block(pos).get(HAS_RECORD) == Some(true);
    let now = world.game_time();
    let BlockEntityData::Display(d) = &mut world.block_entity_mut(pos).unwrap().data else {
        unreachable!()
    };
    d.contents = d
        .contents
        .with_disc(incoming, next.map_or(-1, |i| i as i32), now);
    if occupied
        && let Contents::Disc {
            song: Some(song), ..
        } = &d.contents
    {
        let id = song.id;
        level.level_event(None, 1010, pos, id);
        redstone::notify_comparators(level, pos);
    } else {
        changed(level, pos);
    }
}
