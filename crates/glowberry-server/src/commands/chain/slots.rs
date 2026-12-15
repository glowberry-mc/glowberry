use super::*;
use crate::inventory;

fn indices(name: &str) -> ResultOf<std::ops::Range<usize>> {
    Ok(match name {
        "container.*" => 0..54,
        "hotbar.*" => 0..9,
        "inventory.*" => 9..36,
        "enderchest.*" => 200..227,
        "armor.*" => 100..104,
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
        200..=226 => inv.ender.as_ref()?.get(i - 200)?,
        499 => &inv.carried,
        500..=503 => inv.slot(inventory::CRAFTING.start + i - 500),
        _ => return None,
    })
}

pub(super) fn count(game: &Game, sender: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    let slots = indices(ctx.word("slots"))?;
    let item = ctx.has_literal("items").then(|| ctx.word("item_predicate"));
    let matches = |name: &str, count: i32| {
        let Some(test) = item else { return 1 };
        if count <= 0 {
            return 0;
        }
        let found = if let Some(tag) = test.strip_prefix('#') {
            glowberry_data::TagKey::lookup("minecraft:item", &arguments::normalise_id(tag))
                .is_some_and(|t| {
                    glowberry_data::ItemId::from_name(name).is_some_and(|id| t.contains(id.0))
                })
        } else {
            test == "*" || arguments::normalise_id(test) == name
        };
        if found { count } else { 0 }
    };
    let check = |stack: &ItemStack| matches(stack.item().name(), stack.count());
    if ctx.has_literal("block") {
        let pos = world::resolve_block_pos(game, sender, ctx, "source").unwrap();
        world::check_pos_loaded(game, pos)?;
        let be = game
            .world
            .block_entity(pos)
            .ok_or_else(|| CommandError::new("commands.item.source.not_a_container"))?;
        let stacks: &[ItemStack] = if let Some(container) = be.as_storage() {
            &container.items[..container.kind.slots()]
        } else if let Some(furnace) = be.as_furnace() {
            &furnace.items
        } else {
            return Ok(0);
        };
        return Ok(slots.filter_map(|i| stacks.get(i)).map(check).sum());
    }
    let mut total = 0i32;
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
                let Some((_, _, pool)) = game.entity_sets().find(|(d, _, _)| *d == dim) else {
                    continue;
                };
                if slot.is_mob() {
                    let equipment = pool
                        .mob(slot)
                        .extra
                        .as_deref()
                        .and_then(|n| n.compound("equipment"));
                    slots
                        .clone()
                        .filter_map(|i| {
                            let key = match i {
                                98 => "mainhand",
                                99 => "offhand",
                                100 => "feet",
                                101 => "legs",
                                102 => "chest",
                                103 => "head",
                                105 => "body",
                                106 => "saddle",
                                _ => return None,
                            };
                            let stack = equipment.and_then(|n| n.compound(key));
                            Some(stack.map_or(i32::from(item.is_none()), |s| {
                                matches(s.str("id").unwrap_or(""), s.int("count").unwrap_or(1))
                            }))
                        })
                        .sum()
                } else if slot.pool() == crate::entity::ITEMS && slots.contains(&0) {
                    check(&pool.item(slot).stack)
                } else {
                    0
                }
            }
        };
        total = total.saturating_add(n);
    }
    Ok(total)
}
