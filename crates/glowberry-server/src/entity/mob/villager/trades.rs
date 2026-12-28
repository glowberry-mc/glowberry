//! A villager's offers, drawn from vanilla's trade sets when it takes a
//! profession or a level.

use glowberry_data::{
    ItemId, StaticRegistry,
    enchantments::definition,
    tags,
    villagers::{Candidate, Cost, Modifier, Pool, Trade, needs_subject, pool},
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
    world::{Dimension, MapSearch, View, World, sequences::Turn},
};
use crate::{
    entity::mob::Mob,
    game::tables,
    loot::{ChestMaps, LootRandom},
};

impl EnchantRandom for Xoroshiro {
    fn below(&mut self, bound: u32) -> u32 {
        self.next_int_below(bound as i32) as u32
    }

    fn fraction(&mut self) -> f32 {
        self.next_float()
    }
}

/// Suspend a level at its map modifier. A failed search may need another
/// draw from the very same set, so later customers must wait their turn.
pub(crate) struct Draw {
    pub trader: i32,
    pub dimension: Dimension,
    pub customer: Option<i32>,
    pub missed: i32,
    profession: u8,
    kind: &'static str,
    origin: BlockPos,
    level: i32,
    set: Pool,
    remaining: Vec<Pool>,
    goal: usize,
    sequences: Vec<(Turn, Option<Xoroshiro>)>,
    stream: Option<crate::loot::Draw>,
    retry: Option<Candidate>,
    maps: ChestMaps,
    searches: usize,
    stopped: bool,
    offers: Vec<Offer>,
    waiting: Option<MapSearch>,
}

pub(crate) const MAX_DRAWS: usize = 64;

pub(crate) type Draws = std::collections::VecDeque<Draw>;

impl Mob {
    /// The evaluator borrows the merchant while its offers are being
    /// changed. Only a draw from a changed set needs a read-only copy.
    pub(crate) fn trade_subject(&self, levelling: bool) -> Option<Box<Self>> {
        let v = self.villager()?;
        if !levelling && v.offers.is_some() && !v.pending_level {
            return None;
        }
        let level = v.level.checked_sub(i32::from(v.offers.is_none()))?;
        needs_subject(v.profession_name(), usize::try_from(level).ok()?)
            .then(|| Box::new(self.save_snapshot()))
    }
}

impl Villager {
    fn draw(&self, world: &World, origin: BlockPos, trader: i32, level: i32, set: Pool) -> Draw {
        Draw {
            trader,
            dimension: world.dimension(),
            customer: None,
            missed: 0,
            profession: self.profession,
            kind: self.kind_name(),
            origin,
            level,
            stopped: false,
            goal: set.amount(),
            set,
            remaining: Vec::new(),
            sequences: Vec::new(),
            stream: None,
            retry: None,
            maps: ChestMaps {
                search: world.searches_maps(),
                ..Default::default()
            },
            searches: 0,
            offers: Vec::new(),
            waiting: None,
        }
    }

    pub fn wandering_offers(
        &mut self,
        world: &mut World,
        queue: &mut Draws,
        origin: BlockPos,
        mob: &Mob,
    ) {
        let [buying, uncommon, common] = [0, 1, 2].map(|level| {
            pool(crate::entity::mob::vanilla::mounts::WANDERER, level)
                .expect("baked wandering trades")
        });
        let mut draw = self.draw(world, origin, mob.id, 1, buying);
        draw.remaining = vec![common, uncommon];
        self.start(world, queue, draw, Some(mob));
    }

    fn start(
        &mut self,
        world: &mut World,
        queue: &mut Draws,
        mut draw: Draw,
        subject: Option<&Mob>,
    ) {
        if queue.len() >= MAX_DRAWS {
            self.pending_level = draw.level > self.level;
            return;
        }
        for id in std::iter::once(&draw.set)
            .chain(&draw.remaining)
            .filter_map(Pool::sequence)
        {
            if !draw.sequences.iter().any(|(turn, _)| turn.name() == id) {
                draw.sequences.push((world.queue_sequence(id), None));
            }
        }
        if !draw.advance(world, subject) {
            self.pending_level = draw.level > self.level;
            queue.push_back(draw);
        } else {
            draw.finish(self);
        }
    }

    pub fn add_level_offers(
        &mut self,
        world: &mut World,
        queue: &mut Draws,
        trader: i32,
        origin: BlockPos,
        level: i32,
        subject: Option<&Mob>,
    ) {
        let Some(set) = usize::try_from(level)
            .ok()
            .and_then(|l| l.checked_sub(1))
            .and_then(|level| pool(self.profession_name(), level))
        else {
            self.offers.get_or_insert_default();
            return;
        };
        if queue.iter().any(|draw| draw.trader == trader) {
            return;
        }
        let draw = self.draw(world, origin, trader, level, set);
        self.start(world, queue, draw, subject);
    }
}

impl Draw {
    /// Whether a pack's trade ran out of steps, so there is nothing to offer.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    pub fn load_view(&self) -> Option<View> {
        self.waiting.as_ref()?.load_view()
    }

    pub fn still_valid(&self, villager: &Villager) -> bool {
        villager.profession == self.profession
            && villager.kind_name() == self.kind
            && self.level
                == villager
                    .level
                    .saturating_add(i32::from(villager.offers.is_some()))
    }

    pub fn finish(mut self, villager: &mut Villager) {
        if self.stopped {
            villager.pending_level = self.level > villager.level;
            return;
        }
        for offer in &mut self.offers {
            offer.demand = offer
                .demand
                .wrapping_sub(offer.max_uses.wrapping_mul(self.missed));
        }
        villager.level = self.level;
        villager.pending_level = false;
        match &mut villager.offers {
            Some(existing) => existing.extend(self.offers),
            None => villager.offers = Some(self.offers),
        }
    }

    pub fn advance(&mut self, world: &mut World, subject: Option<&Mob>) -> bool {
        if !self.sequences.iter().all(|(turn, _)| turn.ready(world)) {
            return false;
        }
        if let Some(search) = &mut self.waiting {
            let std::task::Poll::Ready(answer) = world.poll_map(search) else {
                return false;
            };
            self.maps
                .answers
                .push((self.maps.waiting.take().unwrap(), answer));
            self.waiting = None;
        }
        // All three wandering sets share one transaction. A later set may
        // use the same sequence, or stop the whole menu.
        let mut level = self
            .stream
            .take()
            .unwrap_or_else(|| crate::loot::Draw::Level(world.rng.clone(), 0));
        loop {
            let result = if let Some(id) = self.set.sequence() {
                let index = self
                    .sequences
                    .iter()
                    .position(|(turn, _)| turn.name() == id)
                    .unwrap();
                let (turn, saved) = &mut self.sequences[index];
                let mut rng = saved.take().unwrap_or_else(|| {
                    turn.begin(world);
                    world.sequence(id)
                });
                let result = self.roll(world, subject, &mut rng);
                self.sequences[index].1 = Some(rng);
                result
            } else {
                self.roll(world, subject, &mut level)
            };
            if result.is_err() || self.maps.over_limit.get() {
                self.stopped = true;
                return true;
            }
            if let Some(target) = self.maps.waiting.get() {
                self.searches += 1;
                if self.searches > crate::loot::MAPS {
                    self.stopped = true;
                    return true;
                }
                self.stream = Some(level);
                self.waiting = Some(world.search_map(self.origin, target));
                return false;
            }
            let Some(next) = self.remaining.pop() else {
                break;
            };
            self.goal = self.offers.len() + next.amount();
            self.set = next;
        }
        if self.searches == 0 {
            level.commit(world, "");
        } else {
            level.finish_later(world, "");
        }
        for (turn, rng) in self.sequences.drain(..) {
            if turn.current(world) {
                world.store_sequence(turn.name(), rng.unwrap());
            }
        }
        true
    }

    fn roll(
        &mut self,
        world: &World,
        subject: Option<&Mob>,
        rng: &mut (impl LootRandom + Clone),
    ) -> tables::Ran {
        let changed = self.set.changed();
        let mut run = || {
            while self.offers.len() < self.goal {
                let candidate = if let Some(retry) = self.retry.take() {
                    retry
                } else if self.set.remaining() > 0 {
                    if changed {
                        tables::spend(20)?;
                    }
                    self.set
                        .take(rng.below(self.set.remaining() as u32) as usize)
                } else {
                    break;
                };
                self.maps.used.borrow_mut().clear();
                let result = match &candidate {
                    Candidate::Pack { path, text } => {
                        // Retry only this modifier chain. The choice itself
                        // has already been drawn, even when the map fails.
                        let mut tentative = rng.clone();
                        let result = tables::trades::offer(
                            path,
                            text,
                            subject.ok_or(tables::Stopped)?,
                            world,
                            &mut tentative,
                            &self.maps,
                        )?;
                        if self.maps.waiting.get().is_none() {
                            *rng = tentative;
                        }
                        result
                    }
                    Candidate::Stock(trade) => {
                        if !trade.kinds.is_empty() && !trade.kinds.contains(&self.kind) {
                            continue;
                        }
                        let map = match trade.modifier {
                            Modifier::ExplorationMap(target) => self.maps.answer(target).cloned(),
                            _ => None,
                        };
                        offer(trade, rng, map)
                    }
                };
                if self.maps.waiting.get().is_some() {
                    self.retry = Some(candidate);
                    break;
                }
                self.maps.answers.clear();
                if let Some(offer) = result {
                    self.offers.push(offer);
                }
            }
            Ok(())
        };
        if changed { tables::limited(run) } else { run() }
    }
}

fn stack(cost: Cost) -> ItemStack {
    ItemStack::new(cost.item, cost.count, None)
}

/// What one trade offers this villager, or `None` when it doesn't.
fn offer(trade: &Trade, rng: &mut impl EnchantRandom, map: Option<Compound>) -> Option<Offer> {
    let (sell, mut extra) = modify(stack(trade.gives), &trade.modifier, rng, map)?;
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
    let mut buy = cost(trade.wants, extra)?;
    if trade.wants.water {
        buy = with_component(
            &buy,
            "minecraft:potion_contents",
            Tag::compound(Compound::new().with("potion", "minecraft:water")),
        )?;
    }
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
    rng: &mut impl EnchantRandom,
    map: Option<Compound>,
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
            let result = enchant_with_levels(rng, &stack, levels, options.ids());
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
                .ids()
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
            let rolls = base + (0..n).filter(|_| rng.fraction() < p).count() as i32;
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
        Modifier::Potion(potion) => (
            with_component(
                &stack,
                "minecraft:potion_contents",
                Tag::compound(Compound::new().with("potion", potion)),
            )?,
            0,
        ),
        Modifier::RandomPotion(options) => {
            let options = options.ids();
            if options.is_empty() {
                return None;
            }
            let id = options[rng.below(options.len() as u32) as usize];
            let potion = StaticRegistry::get("minecraft:potion")?.entries[usize::from(id)];
            let contents = Tag::compound(Compound::new().with("potion", potion));
            (
                with_component(&stack, "minecraft:potion_contents", contents)?,
                0,
            )
        }
        Modifier::ExplorationMap(_) => (with_components(&stack, map?)?, 0),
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
        let [first, ..] = glowberry_data::villagers::trade_sets("minecraft:librarian").unwrap();
        let books: Vec<_> = first
            .trades
            .iter()
            .filter(|trade| matches!(trade.modifier, Modifier::EnchantRandomly { .. }))
            .collect();
        assert!(!books.is_empty());
        let mut offers = 0;
        for _ in 0..200 {
            let Some(offer) = offer(books[0], &mut rng, None) else {
                continue;
            };
            offers += 1;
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
        assert!(offers > 0, "no enchanted books offered in 200 attempts");
    }
}
