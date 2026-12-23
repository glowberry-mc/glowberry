use super::*;
use crate::{
    entity::{
        PROPS, STANDS,
        mob::{
            Mob,
            vanilla::{illager, mounts, nether},
        },
        stand::Stand,
    },
    inventory,
};

fn indices(name: &str) -> ResultOf<std::ops::Range<usize>> {
    Ok(match name {
        "container.*" => 0..54,
        "hotbar.*" => 0..9,
        "inventory.*" => 9..36,
        "enderchest.*" => 200..227,
        "armor.*" => 100..106,
        "horse.*" => 500..515,
        "mob.inventory.*" => 300..308,
        "weapon.*" => 98..100,
        "player.crafting.*" => 500..504,
        _ => {
            let id = loot::slot_id(name)?;
            id..id + 1
        }
    })
}

fn player_slot(p: &Player, i: usize) -> Option<&ItemStack> {
    let inv = &p.inventory;
    Some(match i {
        0..=8 => inv.slot(inventory::HOTBAR.start + i),
        9..=35 => inv.slot(i),
        98 => inv.main_hand(),
        99 => inv.off_hand(),
        100..=103 => inv.slot(108 - i),
        105 | 106 => &ItemStack::EMPTY,
        200..=226 => inv
            .ender
            .as_ref()
            .map_or(&ItemStack::EMPTY, |s| &s[i - 200]),
        499 => &inv.carried,
        500..=503 => inv.slot(inventory::CRAFTING.start + i - 500),
        _ => return None,
    })
}

enum Base {
    Any,
    Item(glowberry_data::ItemId),
    Tag(glowberry_data::TagKey),
}

pub(in crate::game::commands) struct Predicate {
    base: Base,
    count: Option<i32>,
    damage: Option<i32>,
}

impl Predicate {
    pub(in crate::game::commands) fn parse(text: &str) -> ResultOf<Self> {
        let invalid = || CommandError::new("Unsupported item predicate");
        let (id, tests) = match text.split_once('[') {
            Some((id, tests)) => (id, tests.strip_suffix(']').ok_or_else(invalid)?),
            None => (text, ""),
        };
        let base = if id == "*" {
            Base::Any
        } else if let Some(tag) = id.strip_prefix('#') {
            Base::Tag(
                glowberry_data::TagKey::lookup("minecraft:item", &arguments::normalise_id(tag))
                    .ok_or_else(invalid)?,
            )
        } else {
            Base::Item(
                glowberry_data::ItemId::from_name(&arguments::normalise_id(id))
                    .ok_or_else(invalid)?,
            )
        };
        let mut this = Self {
            base,
            count: None,
            damage: None,
        };
        for test in tests.split_terminator(',') {
            let (key, value) = test.split_once('=').ok_or_else(invalid)?;
            let field = match key.strip_prefix("minecraft:").unwrap_or(key) {
                "count" => &mut this.count,
                "damage" => &mut this.damage,
                _ => return Err(invalid()),
            };
            if field
                .replace(value.parse().map_err(|_| invalid())?)
                .is_some()
            {
                return Err(invalid());
            }
        }
        Ok(this)
    }

    fn matches(&self, stack: &ItemStack) -> bool {
        !stack.is_empty()
            && match self.base {
                Base::Any => true,
                Base::Item(id) => stack.item() == id,
                Base::Tag(tag) => tag.contains(stack.item().0),
            }
            && self.count.is_none_or(|n| n == stack.count())
            && self.damage.is_none_or(|n| {
                stack.integer_component("minecraft:damage", stack.item().max_damage().map(|_| 0))
                    == Some(n)
            })
    }
}

pub(super) fn count(game: &mut Game, sender: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    use crate::entity::{BOATS, CARTS, FRAMES, ITEMS};
    let slots = indices(ctx.word("slots"))?;
    let item = ctx.get("item_predicate");
    let check = |stack: &ItemStack| match item {
        Some(Argument::ItemPredicate(test)) => {
            if test.matches(stack) {
                stack.count()
            } else {
                0
            }
        }
        _ => 1,
    };
    let read = |stacks: &[ItemStack]| {
        slots
            .clone()
            .filter_map(|i| stacks.get(i))
            .map(check)
            .sum::<i32>()
    };
    if ctx.has_literal("block") {
        let pos = world::resolve_block_pos(game, sender, ctx, "source").unwrap();
        world::check_pos_loaded(game, pos)?;
        if item.is_some() {
            game.world.roll_container_loot(pos, 0.0);
            crate::block::display::unpack_pot(&mut game.world, pos);
        }
        let be = game.world.block_entity(pos);
        if let Some(container) = be.and_then(|b| b.as_storage()) {
            return Ok(read(&container.items[..container.kind.slots()]));
        }
        if let Some(furnace) = be.and_then(|b| b.as_furnace()) {
            return Ok(read(&furnace.items));
        }
        if let Some(contents) = crate::block::display::read(&game.world, pos) {
            return Ok(read(contents.items()));
        }
        if game.world.block(pos).block() == glowberry_data::block::CRAFTER.block() {
            let mut stacks = [const { ItemStack::EMPTY }; 9];
            let data = be.and_then(|b| b.data.metadata());
            crate::block_entity::load_items(
                data.and_then(|d| d.get("Items")).cloned(),
                &mut stacks,
            );
            return Ok(read(&stacks));
        }
        return Err(CommandError::with_args(
            "commands.item.source.not_a_container",
            [pos.x.into(), pos.y.into(), pos.z.into()],
            None,
        ));
    }
    let mut total = 0i32;
    let home = game.dimension();
    for target in ctx.selection("source", game, sender) {
        let n: i32 = match target {
            Target::Player(conn) => {
                let Some(p) = game.all_players().find(|p| p.conn == conn) else {
                    continue;
                };
                slots
                    .clone()
                    .filter_map(|i| player_slot(p, i))
                    .map(check)
                    .sum()
            }
            Target::Entity(dim, slot) => {
                game.enter(dim);
                if item.is_some() && matches!(slot.pool(), BOATS | CARTS) {
                    game.unpack_vehicle(slot, 0.);
                }
                let pool = &game.entities;
                match slot.pool() {
                    ITEMS if slots.contains(&0) => check(&pool.item(slot).stack),
                    PROPS if slots.contains(&0) => pool.prop(slot).stack().map_or(0, &check),
                    FRAMES if slots.contains(&0) => check(&pool.frame(slot).item),
                    BOATS | CARTS => {
                        let cargo = pool.cargo(slot);
                        cargo.kind.map_or(0, |kind| {
                            slots
                                .clone()
                                .filter(|&i| i < kind.slots())
                                .map(|i| {
                                    check(cargo.items.as_ref().map_or(&ItemStack::EMPTY, |s| &s[i]))
                                })
                                .sum()
                        })
                    }
                    STANDS => slots
                        .clone()
                        .filter_map(|i| stand_slot(pool.stand(slot), i))
                        .map(check)
                        .sum(),
                    _ if slot.is_mob() => {
                        mob_slots(pool.mob(slot), slots.clone(), item.is_some(), check)
                    }
                    _ => 0,
                }
            }
        };
        total = total.saturating_add(n);
    }
    game.enter(home);
    Ok(total)
}

fn stand_slot(stand: &Stand, index: usize) -> Option<&ItemStack> {
    let slot = match index {
        98 | 99 => index - 98,
        100..=103 => index - 100 + crate::entity::stand::FEET,
        105 | 106 => index - 105 + crate::entity::stand::HEAD + 1,
        _ => return None,
    };
    Some(stand.worn(slot))
}

fn mob_slots(
    mob: &Mob,
    slots: std::ops::Range<usize>,
    items: bool,
    check: impl Fn(&ItemStack) -> i32,
) -> i32 {
    if slots.start >= 500 && mob.ty.hooks.mount.is_some() {
        let size = usize::from(mounts::columns(mob)) * 3;
        if !items || size == 0 {
            return slots.filter(|i| *i < 500 + size).count() as i32;
        }
        let menu = mounts::Menu::read(mob);
        return slots
            .filter_map(|i| menu.pack_slots().get(i - 500))
            .map(check)
            .sum();
    }
    slots
        .map(|i| {
            let key = match i {
                98 => "mainhand",
                99 => "offhand",
                100 => "feet",
                101 => "legs",
                102 => "chest",
                103 => "head",
                105 => "body",
                106 => "saddle",
                300..=307 => {
                    let index = i - 300;
                    if let Some(v) = mob.villager() {
                        return check(&v.inventory.slots()[index]);
                    }
                    let size = match mob.type_id.name() {
                        nether::PIGLIN | mounts::WANDERER => 8,
                        illager::PILLAGER => 5,
                        _ => return 0,
                    };
                    if index >= size || !items {
                        return i32::from(index < size);
                    }
                    let stack = mob
                        .extra
                        .as_ref()
                        .and_then(|data| data.list("Inventory"))
                        .and_then(|list| list.get(index))
                        .and_then(|entry| entry.as_compound())
                        .and_then(|data| ItemStack::from_nbt(data).ok())
                        .unwrap_or(ItemStack::EMPTY);
                    return check(&stack);
                }
                499 if mob.ty.hooks.mount.is_some_and(mounts::Kind::pack) => {
                    if mounts::columns(mob) == 0 {
                        return check(&ItemStack::EMPTY);
                    }
                    let chest = glowberry_data::ItemId::from_name("minecraft:chest").unwrap();
                    return check(&ItemStack::new(chest, 1, None));
                }
                _ => return 0,
            };
            if items { check(&mob.equipment(key)) } else { 1 }
        })
        .sum()
}
