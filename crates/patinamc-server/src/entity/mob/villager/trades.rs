//! A villager's offers, drawn from vanilla's trade sets when it takes a
//! profession or a level.
//!
//! Vanilla draws them from a random sequence named by the trade set; these
//! come from the server's random instead, so the same seed gives other
//! trades.

use patinamc_data::{
    ItemId,
    enchantments::definition,
    villagers::{Cost, Modifier, Trade, trade_sets},
};
use patinamc_nbt::{Compound, Tag};
use patinamc_protocol::item::{Enchantment, ItemStack};

use super::{Offer, Villager};
use crate::{
    container::enchanting::enchant_with_levels, effects::EffectId, enchantments, rng::Rng,
};

const DYES: [u32; 16] = [
    0xF9FFFE, 0xF9801D, 0xC74EBD, 0x3AB3DA, 0xFED83D, 0x80C71F, 0xF38BAA, 0x474F52, 0x9D9D97,
    0x169C9C, 0x8932B8, 0x3C44AA, 0x835432, 0x5E7C16, 0xB02E26, 0x1D1D21,
];

impl Villager {
    /// Adds the offers for its current level, each trade at most once,
    /// skipping any the trade itself turns down.
    pub fn add_level_offers(&mut self, rng: &mut Rng) {
        let offers = self.offers.get_or_insert_with(Vec::new);
        let Some(set) = trade_sets(registry_name_of(self.profession))
            .and_then(|sets| sets.get(usize::try_from(self.level - 1).ok()?))
        else {
            return;
        };
        let kind = super::registry_name("minecraft:villager_type", self.kind);
        let mut left = set.trades.to_vec();
        let mut added = 0;
        while added < set.amount && !left.is_empty() {
            let trade = left.remove(rng.below(left.len() as u32) as usize);
            if let Some(offer) = offer(trade, kind, rng) {
                offers.push(offer);
                added += 1;
            }
        }
    }

    /// Its offers, made for its level if it has none yet.
    pub fn offers(&mut self, rng: &mut Rng) -> &mut Vec<Offer> {
        if self.offers.is_none() {
            self.add_level_offers(rng);
        }
        self.offers.get_or_insert_with(Vec::new)
    }
}

fn registry_name_of(profession: u8) -> &'static str {
    super::registry_name("minecraft:villager_profession", profession)
}

fn stack(cost: Cost) -> ItemStack {
    ItemStack::new(cost.item, cost.count, None)
}

/// What one trade offers this villager, or `None` when it doesn't.
pub(super) fn offer(trade: &Trade, kind: &str, rng: &mut Rng) -> Option<Offer> {
    if !trade.kinds.is_empty() && !trade.kinds.contains(&kind) {
        return None;
    }
    let (sell, mut extra) = modify(stack(trade.gives), &trade.modifier, rng)?;
    if trade.double_price
        && enchantments::list(&sell, true).iter().any(|enchantment| {
            patinamc_data::tag("minecraft:enchantment", "minecraft:double_trade_price")
                .is_some_and(|ids| ids.binary_search(&(enchantment.id as u32)).is_ok())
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
fn modify(stack: ItemStack, modifier: &Modifier, rng: &mut Rng) -> Option<(ItemStack, i32)> {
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
            let level = 1 + rng.below(u32::from(entry.max_level)) as u8;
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
            let rolls = base + (0..n).filter(|_| rng.next_f32() < p).count() as i32;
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
            let effect = Compound::new().with("id", name).with("duration", duration);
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
        // PatinaMC can't search for structures to draw yet, and vanilla
        // drops a map trade that finds nothing.
        Modifier::ExplorationMap => return None,
    })
}

/// Enchanted books keep their enchantments as stored ones.
fn stores_enchantments(stack: &ItemStack) -> bool {
    stack.item().name() == "minecraft:enchanted_book"
}

/// Rebuilds `stack` with one more component, written as a saved item would
/// hold it.
fn with_component(stack: &ItemStack, name: &str, value: Tag) -> Option<ItemStack> {
    ItemStack::from_nbt(
        &Compound::new()
            .with("id", stack.item().name())
            .with("count", stack.count())
            .with("components", Compound::new().with(name, value)),
    )
    .ok()
}

/// Mixes dye colours as a dyed item does: the average colour, brightened
/// back to the average of each colour's brightest channel.
fn mix(dyes: &[u32]) -> i32 {
    let channels = |rgb: u32| [(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff].map(|c| c as i32);
    let mut total = [0; 3];
    let mut intensity = 0;
    for &dye in dyes {
        let rgb = channels(dye);
        intensity += rgb.iter().copied().max().unwrap_or(0);
        for (sum, channel) in total.iter_mut().zip(rgb) {
            *sum += channel;
        }
    }
    let count = dyes.len() as i32;
    let average = total.map(|sum| sum / count);
    let average_intensity = intensity as f32 / count as f32;
    let result_intensity = average.iter().copied().max().unwrap_or(0) as f32;
    let [r, g, b] =
        average.map(|channel| (channel as f32 * average_intensity / result_intensity) as i32);
    (r << 16) | (g << 8) | b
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
    fn level_one_farmers_get_two_different_crop_offers() {
        let mut rng = Rng::seeded(7);
        for _ in 0..50 {
            let mut villager = Villager::new();
            villager.set_profession("minecraft:farmer");
            let offers = villager.offers(&mut rng).clone();
            assert_eq!(offers.len(), 2);
            assert_ne!(offers[0].buy.item(), offers[1].buy.item());
            for offer in &offers {
                assert_eq!(offer.uses, 0);
                assert!(offer.max_uses >= 1);
            }
        }
    }

    #[test]
    fn librarian_books_cost_their_levels() {
        // Every enchanted book from a librarian costs more than the base,
        // and a book with a treasure enchantment costs twice the extra.
        let mut rng = Rng::seeded(11);
        let [first, ..] = trade_sets("minecraft:librarian").unwrap();
        let books: Vec<_> = first
            .trades
            .iter()
            .filter(|trade| matches!(trade.modifier, Modifier::EnchantRandomly { .. }))
            .collect();
        assert!(!books.is_empty());
        for _ in 0..200 {
            let Some(offer) = offer(books[0], "minecraft:plains", &mut rng) else {
                continue;
            };
            assert_eq!(offer.sell.item().name(), "minecraft:enchanted_book");
            let [enchantment] = enchantments::list(&offer.sell, true) else {
                panic!("one stored enchantment");
            };
            let level = i32::from(enchantment.level);
            let extra = offer.buy.count() - books[0].wants.count;
            let treasure =
                patinamc_data::tag("minecraft:enchantment", "minecraft:double_trade_price")
                    .unwrap()
                    .binary_search(&(enchantment.id as u32))
                    .is_ok();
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
