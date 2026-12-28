//! The enchanting table's three offers are a pure function of its saved seed.

use glowberry_data::{
    BlockState, ItemId, TagKey,
    enchantments::{Enchantment as Definition, compatible, definition, table_order},
    tags,
};
use glowberry_protocol::{
    item::{Enchantment, ItemStack},
    packets::block::BlockPos,
};
use smallvec::SmallVec;

use crate::enchantments;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Offer {
    pub cost: i32,
    pub clue: Option<Enchantment>,
}

/// The randomness enchantment selection draws on: the table's own seeded
/// Java random, or the server's for anything not tied to a seed.
pub(crate) trait EnchantRandom {
    fn below(&mut self, bound: u32) -> u32;
    fn fraction(&mut self) -> f32;
}

/// The surcharge for a single randomly chosen enchantment.
pub(crate) fn trade_cost(rng: &mut impl EnchantRandom, level: u8) -> i32 {
    let level = i32::from(level);
    2 + rng.below((5 + level * 10) as u32) as i32 + 3 * level
}

impl EnchantRandom for crate::rng::Rng {
    fn below(&mut self, bound: u32) -> u32 {
        crate::rng::Rng::below(self, bound)
    }

    fn fraction(&mut self) -> f32 {
        self.next_f32()
    }
}

#[derive(Clone, Copy)]
struct JavaRandom(u64);

impl JavaRandom {
    const MASK: u64 = (1 << 48) - 1;
    const MULTIPLIER: u64 = 0x5DEECE66D;

    fn new(seed: i32) -> Self {
        Self((i64::from(seed) as u64 ^ Self::MULTIPLIER) & Self::MASK)
    }

    fn bits(&mut self, count: u8) -> u32 {
        self.0 = (self.0.wrapping_mul(Self::MULTIPLIER) + 11) & Self::MASK;
        (self.0 >> (48 - count)) as u32
    }
}

impl EnchantRandom for JavaRandom {
    fn below(&mut self, bound: u32) -> u32 {
        if bound.is_power_of_two() {
            return ((u64::from(self.bits(31)) * u64::from(bound)) >> 31) as u32;
        }
        loop {
            let bits = self.bits(31);
            let value = bits % bound;
            if u64::from(bits - value) + u64::from(bound - 1) <= i32::MAX as u64 {
                return value;
            }
        }
    }

    fn fraction(&mut self) -> f32 {
        self.bits(24) as f32 * (1.0 / 16_777_216.0)
    }
}

pub(super) fn shelves(pos: BlockPos, block_at: impl Fn(BlockPos) -> BlockState) -> u32 {
    let tagged = |state: BlockState, tag: TagKey| tag.contains(state.block().0);
    let mut count = 0;
    for y in 0..=1 {
        for z in -2i32..=2 {
            for x in -2i32..=2 {
                if (x.abs() == 2 || z.abs() == 2)
                    && tagged(
                        block_at(BlockPos::new(pos.x + x, pos.y + y, pos.z + z)),
                        tags::block::ENCHANTMENT_POWER_PROVIDER,
                    )
                    && tagged(
                        block_at(BlockPos::new(pos.x + x / 2, pos.y + y, pos.z + z / 2)),
                        tags::block::ENCHANTMENT_POWER_TRANSMITTER,
                    )
                {
                    count += 1;
                }
            }
        }
    }
    count
}

pub(super) fn offers(seed: i32, shelves: u32, stack: &ItemStack) -> [Offer; 3] {
    let mut offers = [Offer::default(); 3];
    if stack.is_empty()
        || enchantments::enchantability(stack) <= 0
        || !enchantments::list(stack, false).is_empty()
    {
        return offers;
    }
    let shelves = shelves.min(15);
    let mut rng = JavaRandom::new(seed);
    for (row, offer) in offers.iter_mut().enumerate() {
        let power = (rng.below(8) + 1 + shelves / 2 + rng.below(shelves + 1)) as i32;
        let cost = match row {
            0 => (power / 3).max(1),
            1 => power * 2 / 3 + 1,
            _ => power.max(2 * shelves as i32),
        };
        offer.cost = if cost > row as i32 { cost } else { 0 };
    }
    for (row, offer) in offers
        .iter_mut()
        .enumerate()
        .filter(|(_, offer)| offer.cost > 0)
    {
        rng = JavaRandom::new(seed.wrapping_add(row as i32));
        let options = table_selection(&mut rng, stack, offer.cost);
        if !options.is_empty() {
            offer.clue = Some(options[rng.below(options.len() as u32) as usize]);
        }
    }
    offers
}

pub(super) fn apply(seed: i32, row: usize, cost: i32, stack: &ItemStack) -> Option<ItemStack> {
    let mut rng = JavaRandom::new(seed.wrapping_add(row as i32));
    let chosen = table_selection(&mut rng, stack, cost);
    if chosen.is_empty() {
        return None;
    }
    let book = stack.item().name() == "minecraft:book";
    let output = if book {
        ItemStack::new(
            ItemId::from_name("minecraft:enchanted_book").expect("enchanted book"),
            stack.count(),
            stack.patch().cloned(),
        )
    } else {
        stack.clone()
    };
    Some(enchantments::with_list(&output, book, &chosen))
}

/// The table's pick, which drops one enchantment at random from a book's.
fn table_selection(
    rng: &mut JavaRandom,
    stack: &ItemStack,
    cost: i32,
) -> SmallVec<[Enchantment; 4]> {
    let mut chosen = selection(rng, stack, cost, table_order());
    if stack.item().name() == "minecraft:book" && chosen.len() > 1 {
        let index = rng.below(chosen.len() as u32) as usize;
        chosen.remove(index);
    }
    chosen
}

/// Enchants `stack` at `cost` levels. A stack of books becomes one enchanted
/// book even when none of the options fit.
pub(crate) fn enchant_with_levels(
    rng: &mut impl EnchantRandom,
    stack: &ItemStack,
    cost: i32,
    options: &[u16],
) -> ItemStack {
    let chosen = selection(rng, stack, cost, options);
    let book = stack.item().name() == "minecraft:book";
    let output = if book {
        ItemStack::new(
            ItemId::from_name("minecraft:enchanted_book").expect("enchanted book"),
            1,
            stack.patch().cloned(),
        )
    } else {
        stack.clone()
    };
    if chosen.is_empty() {
        return output;
    }
    let stored = output.item().name() == "minecraft:enchanted_book";
    enchantments::with_list(&output, stored, &chosen)
}

/// Picks enchantments for `cost` levels from `options`, in their order.
fn selection(
    rng: &mut impl EnchantRandom,
    stack: &ItemStack,
    cost: i32,
    options: &[u16],
) -> SmallVec<[Enchantment; 4]> {
    let mut chosen = SmallVec::new();
    let enchantability = enchantments::enchantability(stack);
    if enchantability <= 0 {
        return chosen;
    }
    let book = stack.item().name() == "minecraft:book";
    let bound = enchantability as u32 / 4 + 1;
    let power = cost.saturating_add(1 + (rng.below(bound) + rng.below(bound)) as i32);
    let variation = (rng.fraction() + rng.fraction() - 1.0) * 0.15;
    let mut power = ((power as f32 + power as f32 * variation) + 0.5)
        .floor()
        .max(1.0) as i32;
    let mut candidates = SmallVec::<[(Enchantment, u16); 32]>::new();
    for &id in options {
        let Some(entry) = definition(id as i32) else {
            continue;
        };
        if !book && !entry.primary.contains_item(stack.item()) {
            continue;
        }
        if let Some(level) = (1..=entry.max_level).rev().find(|&level| {
            (Definition::cost_at(entry.min_cost, level)
                ..=Definition::cost_at(entry.max_cost, level))
                .contains(&power)
        }) {
            candidates.push((
                Enchantment {
                    id: id as i32,
                    level,
                },
                entry.weight,
            ));
        }
    }
    let mut weight = candidates
        .iter()
        .map(|&(_, weight)| u32::from(weight))
        .sum::<u32>();
    while weight > 0 {
        let mut roll = rng.below(weight);
        let index = candidates
            .iter()
            .position(|&(_, weight)| {
                if roll < u32::from(weight) {
                    true
                } else {
                    roll -= u32::from(weight);
                    false
                }
            })
            .expect("enchantment weight within total");
        let selected = candidates[index].0;
        chosen.push(selected);
        if rng.below(50) > power as u32 {
            break;
        }
        candidates.retain(|(entry, _)| compatible(selected.id, entry.id));
        weight = candidates
            .iter()
            .map(|&(_, weight)| u32::from(weight))
            .sum();
        power /= 2;
    }
    chosen
}
