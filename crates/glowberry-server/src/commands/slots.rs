//! The numbered slots that commands know players, entities and containers by.
use super::*;
use crate::{
    block::display,
    block_entity::transfer::Container,
    entity::{
        ARROWS, BOATS, CARTS, Entities, FIREBALLS, FRAMES, ITEMS, LARGE_FIREBALLS, PROPS, STANDS,
        Slot,
        mob::{Mob, vanilla::mounts},
        prop::Kind,
        stand::{self, Stand},
    },
    inventory::{self, same_kind},
};
use arguments::Target;
use glowberry_data::{EquipmentSlot, ItemId};
use glowberry_nbt::{Compound, Tag};

type ResultOf<T> = Result<T, CommandError>;

pub(super) const NO_SOURCE: &str = "commands.item.source.not_a_container";

const MAIN_HAND: usize = 98;
const OFF_HAND: usize = 99;
const FEET: usize = 100;
const HEAD: usize = 103;
const BODY: usize = 105;
const SADDLE: usize = 106;
const ENDER: usize = 200;
const POCKETS: usize = 300;
/// A player's cursor, and the chest a donkey can carry.
const CURSOR: usize = 499;
/// The small crafting grid, and what is in a donkey's chest.
const PACK: usize = 500;

const RANGES: [(&str, usize, usize); 8] = [
    ("container.", 0, 54),
    ("hotbar.", 0, 9),
    ("inventory.", 9, 27),
    ("enderchest.", ENDER, 27),
    ("mob.inventory.", POCKETS, 8),
    ("horse.", PACK, 15),
    ("player.crafting.", PACK, 4),
    ("weapon.", MAIN_HAND, 2),
];

/// The slots a name covers, in the order they are used.
pub(in crate::game) fn numbers(name: &str) -> Option<Vec<usize>> {
    if let Some(prefix) = name.strip_suffix('*') {
        if prefix == "armor." {
            return Some(vec![HEAD, 102, 101, FEET, BODY]);
        }
        let &(_, start, len) = RANGES.iter().find(|(range, ..)| *range == prefix)?;
        return Some((start..start + len).collect());
    }
    number(name).map(|slot| vec![slot])
}

const NAMED: [(&str, usize); 12] = [
    ("contents", 0),
    ("player.cursor", CURSOR),
    ("horse.chest", CURSOR),
    ("weapon", MAIN_HAND),
    ("weapon.mainhand", MAIN_HAND),
    ("weapon.offhand", OFF_HAND),
    ("armor.feet", FEET),
    ("armor.legs", 101),
    ("armor.chest", 102),
    ("armor.head", HEAD),
    ("armor.body", BODY),
    ("saddle", SADDLE),
];

pub(in crate::game) fn number(name: &str) -> Option<usize> {
    if let Some(&(_, slot)) = NAMED.iter().find(|(key, _)| *key == name) {
        return Some(slot);
    }
    RANGES[..7].iter().find_map(|&(prefix, start, len)| {
        let index = name.strip_prefix(prefix)?.parse::<usize>().ok()?;
        // Only the plain way of writing a number is a name.
        (index < len && name.len() == prefix.len() + index.to_string().len()).then(|| start + index)
    })
}

pub(super) fn suggest(prefix: &str, multiple: bool, out: &mut Vec<Suggestion>) {
    let mut add = |name: &str| {
        if locate::fits(name, prefix) {
            out.push(suggestion(name));
        }
    };
    for (name, _) in NAMED {
        add(name);
    }
    if multiple {
        add("armor.*");
    }
    for (range, _, len) in RANGES {
        if multiple {
            add(&format!("{range}*"));
        }
        if range != "weapon." {
            for index in 0..len {
                add(&format!("{range}{index}"));
            }
        }
    }
}

pub(super) fn parse<'a>(reader: &mut Cursor<'a>) -> ResultOf<Argument<'a>> {
    let start = reader.pos;
    let name = reader.rest().split(' ').next().unwrap_or_default();
    if let Some(slots) = numbers(name) {
        reader.pos += name.len();
        return Ok(Argument::Slots(name, slots));
    }
    let raw = arguments::read_id(reader)?;
    if raw.is_empty() {
        return Err(reader.error("snbt.parser.expected_unquoted_string"));
    }
    let id = arguments::normalise_id(raw);
    Err(CommandError::with_args(
        "argument.resource_or_id.no_such_element",
        [
            id.into_owned().into(),
            "minecraft:slot_source".to_owned().into(),
        ],
        Some(start),
    ))
}

fn worn(slot: usize) -> Option<(&'static str, EquipmentSlot)> {
    Some(match slot {
        MAIN_HAND => ("mainhand", EquipmentSlot::Mainhand),
        OFF_HAND => ("offhand", EquipmentSlot::Offhand),
        FEET => ("feet", EquipmentSlot::Feet),
        101 => ("legs", EquipmentSlot::Legs),
        102 => ("chest", EquipmentSlot::Chest),
        HEAD => ("head", EquipmentSlot::Head),
        BODY => ("body", EquipmentSlot::Body),
        SADDLE => ("saddle", EquipmentSlot::Saddle),
        _ => return None,
    })
}

/// Hands and heads hold anything. The rest only take what is made for them.
fn fits(slot: usize, stack: &ItemStack) -> bool {
    matches!(slot, MAIN_HAND | OFF_HAND | HEAD)
        || stack.is_empty()
        || worn(slot).is_some_and(|(_, kind)| inventory::equipment_slot(stack) == Some(kind))
}

/// Whoever has the slots a command reads or writes. An entity's dimension has
/// to be the one the game is in.
#[derive(Clone, Copy)]
pub(super) enum Holder {
    Block(Container),
    Player(ConnId),
    Entity(Slot),
}

impl Holder {
    pub(super) fn of(target: Target) -> (Option<Dimension>, Self) {
        match target {
            Target::Player(conn) => (None, Self::Player(conn)),
            Target::Entity(dimension, slot) => (Some(dimension), Self::Entity(slot)),
        }
    }

    /// Loot that waits for somebody to look has to be there before it counts.
    /// If its table is stopped it stays as it is, and the command fails.
    pub(super) fn unpack(self, game: &mut Game) -> Result<(), CommandError> {
        let ready = match self {
            Self::Block(container) => container.unpack(&mut game.world),
            Self::Entity(slot) if matches!(slot.pool(), BOATS | CARTS) => {
                game.unpack_vehicle(slot, None)
            }
            _ => true,
        };
        ready
            .then_some(())
            .ok_or_else(|| CommandError::new("command.failed"))
    }

    /// Those of `slots` it has, with what is in them.
    pub(super) fn read(self, game: &mut Game, slots: &[usize]) -> Vec<(usize, ItemStack)> {
        match self {
            Self::Block(container) => list(slots, |i| {
                (i < container.rules.slot_count).then(|| container.get(&game.world, i).clone())
            }),
            Self::Player(conn) => {
                let player = game.all_players().find(|p| p.conn == conn);
                player.map_or_else(Vec::new, |player| of_player(player, slots))
            }
            Self::Entity(slot) => of_entity(&game.entities, slot, slots),
        }
    }

    /// Puts stacks in slots it has, and leaves `stacks` with those it took.
    pub(super) fn write(self, game: &mut Game, stacks: &mut Vec<(usize, ItemStack)>) {
        if stacks.is_empty() {
            return;
        }
        if self.unpack(game).is_err() {
            return stacks.clear();
        }
        match self {
            Self::Block(container) => {
                stacks.retain(|(i, stack)| container.set(&mut game.world, *i, stack.clone()));
                if !stacks.is_empty() {
                    let mut stacks = stacks.iter();
                    let tell = stacks.any(|(_, stack)| (container.rules.command_tells)(stack));
                    let (pos, _) = container.positions();
                    game.edit_blocks(|level| display::commit(level, pos, tell));
                }
            }
            Self::Player(conn) => {
                let Some(index) = game.locate(conn) else {
                    return stacks.clear();
                };
                let player = &mut game.players[index];
                let before = player.inventory.worn();
                let mut sounds = Vec::new();
                stacks.retain(|(i, stack)| {
                    let old = player_slot(player, *i);
                    let taken = set_player_slot(player, *i, stack);
                    if taken && old.is_none_or(|old| !same_kind(&old, stack)) {
                        sounds.extend(sound(*i, stack));
                    }
                    taken
                });
                let pos = player.position;
                game.wardrobe_events(index, before);
                for sound in sounds {
                    game.entity_sound_from(sound.name(), pos, 1., 1., 7);
                }
            }
            Self::Entity(slot) if matches!(slot.pool(), BOATS | CARTS) => {
                let slots = game.entities.cargo_mut(slot).slots_mut();
                for (i, stack) in stacks {
                    slots[*i] = stack.clone();
                }
            }
            Self::Entity(slot) if slot.pool() == STANDS => {
                stacks.retain(|(i, stack)| {
                    stack.is_empty() || stand_index(*i).is_some() && fits(*i, stack)
                });
                for (i, stack) in stacks {
                    if let Some(to) = stand_index(*i) {
                        game.dress_stand(slot, to, stack.clone());
                    }
                }
            }
            Self::Entity(slot) => self.rewrite(game, slot, stacks),
        }
    }

    /// The rest take a stack as they would take on edited data.
    fn rewrite(self, game: &mut Game, slot: Slot, stacks: &mut Vec<(usize, ItemStack)>) {
        let key = only_slot(&game.entities, slot);
        if slot.is_mob() {
            let mob = game.entities.mob(slot);
            stacks.retain(|(i, stack)| match *i {
                _ if stack.is_empty() => true,
                BODY => {
                    mob.ty
                        .hooks
                        .body_items
                        .is_some_and(|items| items.contains(stack.item().0))
                        || fits(*i, stack) && mounts::bears(mob, "body")
                }
                SADDLE => fits(*i, stack) && mounts::bears(mob, "saddle"),
                CURSOR => Some(stack.item()) == ItemId::from_name("minecraft:chest"),
                i => worn(i).is_none() || fits(i, stack),
            });
            if let Some(villager) = game.entities.mob_mut(slot).villager_mut() {
                for (i, stack) in &*stacks {
                    if let Some(i) = i.checked_sub(POCKETS).filter(|&i| i < 8) {
                        villager.inventory.store_equipment(i as u8, stack.clone());
                    }
                }
            }
        }
        let Some((_, last)) = stacks.last() else {
            return;
        };
        // A new stack doesn't set a display interpolating, as other edits do.
        if slot.pool() == PROPS
            && let prop = game.entities.prop_mut(slot)
            && let Kind::Item { stack: shown, .. } = &mut prop.kind
        {
            *shown = last.clone();
            prop.dirty |= 1 << play::DISPLAY_CONTENT;
            return;
        }
        let Some(mut data) = game.entities.snapshot_data(slot) else {
            return stacks.clear();
        };
        let mut changes = Vec::new();
        let single = matches!(slot.pool(), FRAMES | FIREBALLS | LARGE_FIREBALLS);
        for (i, stack) in &*stacks {
            let saved = if single && !stack.is_empty() {
                stack.with_count(1).to_nbt(|_| {})
            } else {
                stack.to_nbt(|_| {})
            };
            if let Some(key) = key {
                match saved {
                    Some(saved) => data.insert(key, saved),
                    None => data.remove(key),
                };
            } else if let Some((name, _)) = worn(*i) {
                if data.compound("equipment").is_none() {
                    data.insert("equipment", Compound::new());
                }
                let gear = data.compound_mut("equipment").unwrap();
                match saved {
                    Some(saved) => gear.insert(name, saved),
                    None => gear.remove(name),
                };
                if slot.is_mob() {
                    let old = game.entities.mob(slot).equipment(name);
                    changes.push((*i, old, stack.clone()));
                }
            } else if *i == CURSOR {
                data.insert("ChestedHorse", !stack.is_empty());
                data.remove("Items");
            } else if *i >= PACK {
                let mut items = data.list("Items").unwrap_or_default().to_vec();
                let slot = (*i - PACK) as i8;
                items.retain(|item| item.as_compound().and_then(|c| c.byte("Slot")) != Some(slot));
                items.extend(saved.map(|saved| Tag::compound(saved.with("Slot", slot))));
                data.insert("Items", Tag::List(items.into()));
            } else if game.entities.mob(slot).villager().is_none() {
                // The saved list has no gaps, so a stack can end up further down.
                let mut items = data.list("Inventory").unwrap_or_default().to_vec();
                let at = (*i - POCKETS).min(items.len());
                if at < items.len() {
                    items.remove(at);
                }
                if let Some(saved) = saved {
                    items.insert(at, Tag::compound(saved));
                }
                data.insert("Inventory", Tag::List(items.into()));
            }
        }
        let (_, _, pos) = game.entities.identity(slot);
        game.edit_entity(slot, data);
        if slot.pool() == FRAMES {
            game.frame_changed(slot);
        }
        for (i, old, stack) in changes {
            if game.gear_event(slot, &old, &stack)
                && let Some(sound) = sound(i, &stack)
            {
                game.entity_sound_from(sound.name(), pos, 1., 1., 6);
            }
        }
    }
}

fn sound(slot: usize, stack: &ItemStack) -> Option<glowberry_data::SoundEventId> {
    let (_, kind) = worn(slot)?;
    (!stack.is_empty() && inventory::equipment_slot(stack) == Some(kind))
        .then(|| inventory::equipment::sound(stack))?
}

fn list(
    slots: &[usize],
    mut get: impl FnMut(usize) -> Option<ItemStack>,
) -> Vec<(usize, ItemStack)> {
    slots.iter().filter_map(|&i| Some((i, get(i)?))).collect()
}

/// Those of `slots` a player has, with what is in them.
pub(in crate::game) fn of_player(player: &Player, slots: &[usize]) -> Vec<(usize, ItemStack)> {
    list(slots, |i| player_slot(player, i))
}

/// The same for any other entity.
pub(in crate::game) fn of_entity(
    pool: &Entities,
    slot: Slot,
    slots: &[usize],
) -> Vec<(usize, ItemStack)> {
    match slot.pool() {
        BOATS | CARTS => {
            let cargo = pool.cargo(slot);
            let size = cargo.kind.map_or(0, |kind| kind.slots());
            list(slots, |i| {
                (i < size)
                    .then(|| cargo.items.as_ref().map(|s| s[i].clone()))
                    .map(Option::unwrap_or_default)
            })
        }
        STANDS => list(slots, |i| stand_slot(pool.stand(slot), i)),
        _ if slot.is_mob() => of_mob(pool.mob(slot), slots),
        _ => {
            let Some(key) = only_slot(pool, slot).filter(|_| slots.contains(&0)) else {
                return Vec::new();
            };
            let data = pool.snapshot_data(slot).unwrap_or_default();
            let stack = data
                .compound(key)
                .and_then(|stack| ItemStack::from_nbt(stack).ok());
            vec![(0, stack.unwrap_or_default())]
        }
    }
}

/// Where the one stack an entity is made of is saved.
fn only_slot(pool: &Entities, slot: Slot) -> Option<&'static str> {
    match slot.pool() {
        ITEMS | FRAMES => Some("Item"),
        FIREBALLS | LARGE_FIREBALLS => pool.fireball(slot).holds_item().then_some("Item"),
        ARROWS => Some("item"),
        PROPS => pool.prop(slot).stack().map(|_| "item"),
        _ => None,
    }
}

fn player_index(player: &Player, slot: usize) -> Option<usize> {
    Some(match slot {
        0..=8 => inventory::HOTBAR.start + slot,
        9..=35 => slot,
        MAIN_HAND => inventory::HOTBAR.start + player.inventory.selected(),
        OFF_HAND => inventory::OFF_HAND,
        FEET..=HEAD => 108 - slot,
        500..=503 => inventory::CRAFTING.start + slot - PACK,
        _ => return None,
    })
}

fn player_slot(player: &Player, slot: usize) -> Option<ItemStack> {
    let inventory = &player.inventory;
    Some(match slot {
        BODY | SADDLE => ItemStack::EMPTY,
        CURSOR => match &player.open_container {
            Some(menu) => menu.carried.clone(),
            None => inventory.carried.clone(),
        },
        200..=226 => match (&inventory.ender, &player.data) {
            (Some(slots), _) => slots[slot - ENDER].clone(),
            // Nobody has opened it since they joined.
            (None, Some(data)) => data
                .ender_items()
                .find(|(i, _)| usize::from(*i) == slot - ENDER)
                .and_then(|(_, saved)| ItemStack::from_nbt(saved).ok())
                .unwrap_or_default(),
            (None, None) => ItemStack::EMPTY,
        },
        _ => inventory.slot(player_index(player, slot)?).clone(),
    })
}

fn set_player_slot(player: &mut Player, slot: usize, stack: &ItemStack) -> bool {
    if worn(slot).is_some() && !fits(slot, stack) {
        return false;
    }
    match slot {
        // Nothing keeps these for a player.
        BODY | SADDLE => return stack.is_empty(),
        CURSOR => *player.cursor() = stack.clone(),
        200..=226 => {
            let inventory = &mut player.inventory;
            crate::player_data::open_ender(inventory, player.data.as_ref());
            inventory.ender.as_mut().unwrap()[slot - ENDER] = stack.clone();
        }
        _ => {
            let Some(index) = player_index(player, slot) else {
                return false;
            };
            if let Some(draw) = &mut player.draw
                && draw.slot == index
            {
                draw.replaced = stack.is_empty();
            }
            player.inventory.set_slot(index, stack.clone());
            if inventory::CRAFTING.contains(&index) {
                player.inventory.refresh_result();
            }
        }
    }
    true
}

fn stand_index(slot: usize) -> Option<usize> {
    Some(match slot {
        MAIN_HAND | OFF_HAND => slot - MAIN_HAND,
        FEET..=HEAD => slot - FEET + stand::FEET,
        _ => return None,
    })
}

fn stand_slot(stand: &Stand, slot: usize) -> Option<ItemStack> {
    Some(match slot {
        BODY | SADDLE => stand.worn(slot - BODY + stand::HEAD + 1).clone(),
        _ => stand.worn(stand_index(slot)?).clone(),
    })
}

pub(in crate::game) fn of_mob(mob: &Mob, slots: &[usize]) -> Vec<(usize, ItemStack)> {
    let mount = mob.ty.hooks.mount;
    let pack = (slots.iter().any(|&i| i >= PACK) && mounts::columns(mob) > 0)
        .then(|| mounts::Menu::read(mob));
    let pockets = mob.ty.hooks.pockets;
    list(slots, |i| {
        Some(match i {
            CURSOR if mount.is_some_and(mounts::Kind::pack) => {
                if mounts::columns(mob) == 0 {
                    ItemStack::EMPTY
                } else {
                    ItemStack::new(ItemId::from_name("minecraft:chest")?, 1, None)
                }
            }
            PACK.. => pack.as_ref()?.pack_slots().get(i - PACK)?.clone(),
            POCKETS..CURSOR => {
                let i = i - POCKETS;
                if let Some(villager) = mob.villager() {
                    return villager.inventory.slots().get(i).cloned();
                }
                (i < pockets).then(|| {
                    mob.extra
                        .as_ref()
                        .and_then(|data| data.list("Inventory")?.get(i)?.as_compound())
                        .and_then(|data| ItemStack::from_nbt(data).ok())
                        .unwrap_or_default()
                })?
            }
            _ => mob.equipment(worn(i)?.0),
        })
    })
}

/// What `execute if items` and `execute if slots` come to.
pub(super) fn count(game: &mut Game, sender: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    let (_, slots) = ctx.slots("slots");
    let check = |game: &mut Game, holder: Holder| {
        let Some(Argument::ItemPredicate(test)) = ctx.get("item_predicate") else {
            return Ok(holder.read(game, slots).len() as i32);
        };
        holder.unpack(game)?;
        let stacks = holder.read(game, slots);
        let found = stacks.iter().filter(|(_, stack)| test.matches(stack));
        Ok(found
            .map(|(_, stack)| stack.count())
            .fold(0, i32::saturating_add))
    };
    if ctx.has_literal("block") {
        let holder = Holder::block(game, sender, ctx, "source", NO_SOURCE)?;
        return check(game, holder);
    }
    let mut total = 0i32;
    let home = game.dimension();
    let targets = ctx.selection("source", game, sender);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    for target in targets {
        let (dimension, holder) = Holder::of(target);
        game.enter(dimension.unwrap_or(home));
        let count = check(game, holder);
        game.enter(home);
        total = total.saturating_add(count?);
    }
    Ok(total)
}

impl Holder {
    /// The container named by an argument, or `missing` if there is none.
    pub(super) fn block(
        game: &Game,
        sender: Sender,
        ctx: &Context<'_>,
        key: &str,
        missing: &'static str,
    ) -> ResultOf<Self> {
        let pos = world::resolve_block_pos(game, sender, ctx, key).unwrap();
        world::check_pos_loaded(game, pos)?;
        Container::single(&game.world, &game.rules, pos)
            .filter(|container| container.rules.slot_count > 0)
            .map(Self::Block)
            .ok_or_else(|| {
                CommandError::with_args(missing, [pos.x.into(), pos.y.into(), pos.z.into()], None)
            })
    }

    pub(super) fn name(self, game: &Game) -> Text {
        match self {
            Self::Player(conn) => game
                .all_players()
                .find(|p| p.conn == conn)
                .map(|p| display_name(game.world.board(), p))
                .unwrap_or_default(),
            Self::Entity(slot) => entity_display_name(game.world.board(), &game.entities, slot),
            Self::Block(_) => Text::default(),
        }
    }
}

impl Context<'_> {
    pub(super) fn slots(&self, key: &str) -> (&str, &[usize]) {
        match self.get(key) {
            Some(Argument::Slots(name, slots)) => (name, slots),
            _ => unreachable!("missing {key}"),
        }
    }
}
