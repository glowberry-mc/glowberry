//! A villager's offers, drawn from vanilla's trade sets when it takes a
//! profession or a level.

use glowberry_data::{
    ItemId,
    enchantments::definition,
    tags,
    villagers::{Cost, MapTarget, Modifier, Trade, trade_sets},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::{Enchantment, ItemStack};
use glowberry_protocol::packets::block::BlockPos;
use glowberry_terrain::random::{Rng, Xoroshiro};

use super::{Offer, Villager};
use crate::{
    container::enchanting::{EnchantRandom, enchant_with_levels},
    dyes::{DYES, mix},
    effects::EffectId,
    enchantments,
    world::World,
};

impl EnchantRandom for Xoroshiro {
    fn below(&mut self, bound: u32) -> u32 {
        self.next_int_below(bound as i32) as u32
    }

    fn fraction(&mut self) -> f32 {
        self.next_float()
    }
}

impl Villager {
    pub fn ensure_offers(&mut self, world: &mut World, origin: BlockPos) {
        if self.offers.is_none() {
            self.add_level_offers(world, origin);
        }
    }

    /// The next villager of this profession continues this level's sequence.
    /// A failed modifier still spends its draw, but leaves room for another offer.
    pub fn add_level_offers(&mut self, world: &mut World, origin: BlockPos) {
        let kind = self.kind_name();
        let sets = trade_sets(self.profession_name());
        let offers = self.offers.get_or_insert_with(Vec::new);
        let Some(set) =
            sets.and_then(|sets| sets.get(usize::try_from(self.level).ok()?.checked_sub(1)?))
        else {
            return;
        };
        let mut rng = world.sequence(set.sequence);
        let mut left = set.trades.to_vec();
        let mut added = 0;
        while added < set.amount && !left.is_empty() {
            let trade = left.remove(rng.below(left.len() as u32) as usize);
            if let Some(offer) = offer(trade, kind, &mut rng, |target| {
                world.exploration_map(origin, target)
            }) {
                offers.push(offer);
                added += 1;
            }
        }
        world.store_sequence(set.sequence, rng);
    }
}

fn stack(cost: Cost) -> ItemStack {
    ItemStack::new(cost.item, cost.count, None)
}

/// What one trade offers this villager, or `None` when it doesn't.
fn offer(
    trade: &Trade,
    kind: &str,
    rng: &mut Xoroshiro,
    locate: impl FnOnce(MapTarget) -> Option<Compound>,
) -> Option<Offer> {
    if !trade.kinds.is_empty() && !trade.kinds.contains(&kind) {
        return None;
    }
    let (sell, mut extra) = modify(stack(trade.gives), &trade.modifier, rng, locate)?;
    if trade.double_price
        && enchantments::list(&sell, true).iter().any(|enchantment| {
            tags::enchantment::DOUBLE_TRADE_PRICE.contains(enchantment.id as u32)
        })
    {
        extra *= 2;
    }
    let cost = |cost: Cost, extra: i32| {
        let max = i32::from(stack(cost).max_stack_size());
        let count = (cost.count + extra).clamp(0, max);
        (count >= 1).then(|| ItemStack::new(cost.item, count, None))
    };
    let buy = cost(trade.wants, extra)?;
    let buy_b = match trade.additional {
        Some(additional) => cost(additional, 0)?,
        None => ItemStack::EMPTY,
    };
    Some(Offer {
        buy,
        buy_b,
        sell,
        uses: 0,
        max_uses: trade.max_uses.max(1),
        reward_exp: true,
        special_price: 0,
        demand: 0,
        price_multiplier: trade.discount.max(0.0),
        xp: trade.xp.max(0),
    })
}

/// Applies a trade's modifier, giving the result and the cost it adds.
/// Enchanting that adds nothing drops the offer, as the trade's filter does.
fn modify(
    stack: ItemStack,
    modifier: &Modifier,
    rng: &mut Xoroshiro,
    locate: impl FnOnce(MapTarget) -> Option<Compound>,
) -> Option<(ItemStack, i32)> {
    Some(match *modifier {
        Modifier::None => (stack, 0),
        Modifier::EnchantWithLevels {
            min,
            max,
            options,
            extra_cost,
        } => {
            let levels = min + rng.below((max - min + 1).max(1) as u32) as i32;
            let result = enchant_with_levels(rng, &stack, levels, options);
            if enchantments::list(&result, stores_enchantments(&result)).is_empty() {
                return None;
            }
            (result, if extra_cost && levels > 0 { levels } else { 0 })
        }
        Modifier::EnchantRandomly {
            options,
            only_compatible,
            extra_cost,
        } => {
            let book = stack.item().name() == "minecraft:book";
            let candidates: Vec<_> = options
                .iter()
                .filter_map(|&id| Some((id, definition(id as i32)?)))
                .filter(|(_, entry)| {
                    book || !only_compatible || entry.supported.contains_item(stack.item())
                })
                .collect();
            if candidates.is_empty() {
                return None;
            }
            let (id, entry) = candidates[rng.below(candidates.len() as u32) as usize];
            let level = if entry.max_level == 1 {
                1
            } else {
                1 + rng.below(u32::from(entry.max_level)) as u8
            };
            let target = if book {
                ItemStack::new(
                    ItemId::from_name("minecraft:enchanted_book").expect("enchanted book"),
                    1,
                    None,
                )
            } else {
                stack
            };
            let stored = stores_enchantments(&target);
            let mut list = enchantments::list(&target, stored).to_vec();
            list.retain(|enchantment| enchantment.id != id as i32);
            list.push(Enchantment {
                id: id as i32,
                level,
            });
            let result = enchantments::with_list(&target, stored, &list);
            let extra = if extra_cost {
                let level = i32::from(level);
                2 + rng.below((5 + level * 10) as u32) as i32 + 3 * level
            } else {
                0
            };
            (result, extra)
        }
        Modifier::RandomDyes { base, n, p } => {
            let rolls = base + (0..n).filter(|_| rng.next_float() < p).count() as i32;
            if rolls <= 0 {
                return Some((stack, 0));
            }
            let dyes: Vec<u32> = (0..rolls).map(|_| DYES[rng.below(16) as usize]).collect();
            (
                with_component(
                    &stack.with_count(1),
                    "minecraft:dyed_color",
                    Tag::Int(mix(&dyes)),
                )?,
                0,
            )
        }
        Modifier::StewEffect(effects) => {
            let (name, seconds) = effects[rng.below(effects.len() as u32) as usize];
            let instant = EffectId::named(name).is_some_and(EffectId::instant);
            let duration = if instant { seconds } else { seconds * 20 };
            let mut effect = Compound::new().with("id", name);
            if duration != 160 {
                effect.insert("duration", duration);
            }
            let effects = Tag::list(vec![Tag::compound(effect)]);
            (
                with_component(&stack, "minecraft:suspicious_stew_effects", effects)?,
                0,
            )
        }
        Modifier::RandomPotion(options) => {
            let potion = options[rng.below(options.len() as u32) as usize];
            let contents = Tag::compound(Compound::new().with("potion", potion));
            (
                with_component(&stack, "minecraft:potion_contents", contents)?,
                0,
            )
        }
        Modifier::ExplorationMap(target) => (with_components(&stack, locate(target)?)?, 0),
    })
}

/// Enchanted books keep their enchantments as stored ones.
fn stores_enchantments(stack: &ItemStack) -> bool {
    stack.item().name() == "minecraft:enchanted_book"
}

/// Rebuilds `stack` with one more component, written as a saved item would
/// hold it.
fn with_component(stack: &ItemStack, name: &str, value: Tag) -> Option<ItemStack> {
    with_components(stack, Compound::new().with(name, value))
}

fn with_components(stack: &ItemStack, components: Compound) -> Option<ItemStack> {
    ItemStack::from_nbt(
        &Compound::new()
            .with("id", stack.item().name())
            .with("count", stack.count())
            .with("components", components),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_dyes_match_vanilla_colours() {
        // A single dye keeps its colour; red and blue average and brighten.
        assert_eq!(mix(&[DYES[14]]), 0xB02E26);
        let red = [0xB0, 0x2E, 0x26];
        let blue = [0x3C, 0x44, 0xAA];
        let average = [0, 1, 2].map(|i| (red[i] + blue[i]) / 2);
        let scale = (0xB0 + 0xAA) as f32 / 2.0 / *average.iter().max().unwrap() as f32;
        let [r, g, b] = average.map(|c| (c as f32 * scale) as i32);
        assert_eq!(mix(&[DYES[14], DYES[11]]), (r << 16) | (g << 8) | b);
    }

    #[test]
    fn librarian_books_cost_their_levels() {
        // Every enchanted book from a librarian costs more than the base,
        // and a book with a treasure enchantment costs twice the extra.
        let mut rng = Xoroshiro::from_seed(11);
        let [first, ..] = trade_sets("minecraft:librarian").unwrap();
        let books: Vec<_> = first
            .trades
            .iter()
            .filter(|trade| matches!(trade.modifier, Modifier::EnchantRandomly { .. }))
            .collect();
        assert!(!books.is_empty());
        for _ in 0..200 {
            let Some(offer) = offer(books[0], "minecraft:plains", &mut rng, |_| None) else {
                continue;
            };
            assert_eq!(offer.sell.item().name(), "minecraft:enchanted_book");
            let [enchantment] = enchantments::list(&offer.sell, true) else {
                panic!("one stored enchantment");
            };
            let level = i32::from(enchantment.level);
            let extra = offer.buy.count() - books[0].wants.count;
            let treasure = tags::enchantment::DOUBLE_TRADE_PRICE.contains(enchantment.id as u32);
            let (low, high) = (2 + 3 * level, 2 + 5 + 13 * level - 1);
            let (low, high) = if treasure {
                (low * 2, high * 2)
            } else {
                (low, high)
            };
            assert!(
                offer.buy.count() == 64 || (low..=high).contains(&extra),
                "{extra} for level {level}"
            );
        }
    }
}
