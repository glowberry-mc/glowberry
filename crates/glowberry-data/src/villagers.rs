//! Vanilla's villager trades and daily schedule, baked from the data
//! generator's `trade_set`, `villager_trade` and `timeline` folders.

use crate::{
    ItemId, TagKey,
    bake::gameplay::villagers::{schedule_data, trade_data},
};

/// The offers a profession adds at one level: `amount` of `trades`, each
/// picked at most once.
pub struct TradeSet {
    pub sequence: Option<&'static str>,
    pub amount: u8,
    pub trades: &'static [&'static Trade],
}

#[derive(Debug)]
pub struct Trade {
    pub wants: Cost,
    pub additional: Option<Cost>,
    pub gives: Cost,
    pub max_uses: i32,
    pub xp: i32,
    pub discount: f32,
    /// The villager types that offer it, or every type when empty.
    pub kinds: &'static [&'static str],
    pub modifier: Modifier,
    /// Whether a treasure enchantment on the result doubles its extra cost.
    pub double_price: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Cost {
    pub water: bool,
    pub item: ItemId,
    pub count: i32,
}

/// What a trade does to its result before offering it. An enchanting
/// modifier that adds nothing, or a map that finds nothing, drops the offer.
#[derive(Debug)]
pub enum Modifier {
    None,
    /// Enchants as a table would at a level drawn from `min..=max`, from
    /// the enchantments of a tag, in its order.
    EnchantWithLevels {
        min: i32,
        max: i32,
        options: TagKey,
        extra_cost: bool,
    },
    /// One enchantment from the list at a random level.
    EnchantRandomly {
        options: TagKey,
        only_compatible: bool,
        extra_cost: bool,
    },
    /// `base` plus a binomial draw of `n` tries at `p` dyes.
    RandomDyes {
        base: i32,
        n: i32,
        p: f32,
    },
    /// One of these effects, with its duration in seconds.
    StewEffect(&'static [(&'static str, i32)]),
    Potion(&'static str),
    RandomPotion(TagKey),
    /// A map to the nearest structure of a kind.
    ExplorationMap(MapTarget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapTarget {
    pub structures: &'static [&'static str],
    pub decoration: &'static str,
    pub radius: i32,
    pub zoom: u8,
    pub skip_known: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Work,
    Meet,
    Rest,
    Play,
}

/// The trade sets for levels 1 to 5 of a profession.
pub fn trade_sets(profession: &str) -> Option<&'static [TradeSet; 5]> {
    trade_data()
        .0
        .iter()
        .find(|(name, _)| *name == profession)
        .map(|(_, sets)| sets)
}

/// What a villager does at this time of day, from vanilla's timeline.
pub fn activity(day_time: i64, baby: bool) -> Activity {
    let data = schedule_data();
    let schedule = if baby { data.baby } else { data.adult };
    let time = day_time.rem_euclid(i64::from(data.period)) as u32;
    // Before the first keyframe the day's last one still holds.
    schedule
        .iter()
        .rev()
        .find(|(start, _)| *start <= time)
        .or(schedule.last())
        .map_or(Activity::Idle, |(_, activity)| *activity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn farmers_trade_vanilla_crops_at_level_one() {
        let [first, ..] = trade_sets("minecraft:farmer").unwrap();
        assert_eq!(first.amount, 2);
        let wheat = first
            .trades
            .iter()
            .find(|trade| trade.wants.item.name() == "minecraft:wheat")
            .unwrap();
        assert_eq!(
            (
                wheat.wants.count,
                wheat.gives.item.name(),
                wheat.max_uses,
                wheat.xp
            ),
            (20, "minecraft:emerald", 16, 2)
        );
        assert_eq!(wheat.discount, 0.05);
        // Armorers share the common smith trades, listed first.
        let [armorer, ..] = trade_sets("minecraft:armorer").unwrap();
        assert_eq!(armorer.trades.len(), 5);
    }

    #[test]
    fn farmer_and_weaponsmith_use_the_26_4_offers() {
        let cake = trade_sets("minecraft:farmer").unwrap()[3]
            .trades
            .iter()
            .find(|trade| trade.gives.item.name() == "minecraft:cake")
            .unwrap();
        assert_eq!(
            (cake.wants.item.name(), cake.wants.count, cake.max_uses),
            ("minecraft:emerald", 1, 12)
        );
        let sword = trade_sets("minecraft:weaponsmith").unwrap()[0]
            .trades
            .iter()
            .find(|trade| trade.gives.item.name() == "minecraft:iron_sword")
            .unwrap();
        assert_eq!(sword.max_uses, 3);
        assert!(matches!(
            sword.modifier,
            Modifier::EnchantWithLevels {
                min: 5,
                max: 19,
                ..
            }
        ));
    }

    #[test]
    fn schedule_follows_the_villager_timeline() {
        assert_eq!(activity(5, false), Activity::Rest);
        assert_eq!(activity(2000, false), Activity::Work);
        assert_eq!(activity(9500, false), Activity::Meet);
        assert_eq!(activity(11_500, false), Activity::Idle);
        assert_eq!(activity(24_000 + 12_000, false), Activity::Rest);
        assert_eq!(activity(4000, true), Activity::Play);
    }
}

pub(crate) const WANDERING_SETS: [&str; 3] = ["buying", "uncommon", "common"];

/// Only the sets that differ from the baked ones. Trade and set files
/// stay fixed until restart. Their tags can change on each reload.
#[derive(Clone, PartialEq)]
pub(crate) struct Book {
    pub files: std::sync::Arc<[File]>,
    pub sets: Box<[Changed]>,
}

#[derive(PartialEq)]
pub(crate) struct File {
    pub path: Box<str>,
    pub text: Option<Box<str>>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Changed {
    pub profession: Box<str>,
    pub level: usize,
    pub sequence: Option<Box<str>>,
    pub amount: u8,
    pub trades: Box<[Index]>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Index {
    Stock(u16),
    Pack(u16),
}

pub enum Candidate {
    Stock(&'static Trade),
    Pack {
        path: &'static str,
        text: &'static str,
    },
}

pub struct Pool {
    pub sequence: Option<&'static str>,
    pub amount: u8,
    choices: Choices,
}

enum Choices {
    Stock(&'static TradeSet),
    Changed(&'static Book, &'static Changed),
}

impl Pool {
    pub fn changed(&self) -> bool {
        matches!(self.choices, Choices::Changed(..))
    }

    pub fn candidates(&self) -> usize {
        match self.choices {
            Choices::Stock(set) => set.trades.len(),
            Choices::Changed(_, set) => set.trades.len(),
        }
    }

    pub fn candidate(&self, at: usize) -> Candidate {
        match self.choices {
            Choices::Stock(set) => Candidate::Stock(set.trades[at]),
            Choices::Changed(book, set) => match set.trades[at] {
                Index::Stock(id) => Candidate::Stock(&trade_data().1[usize::from(id)]),
                Index::Pack(id) => {
                    let file = &book.files[usize::from(id)];
                    Candidate::Pack {
                        path: &file.path,
                        text: file.text.as_deref().expect("visible trade"),
                    }
                }
            },
        }
    }
}

/// Zero-based level, or the position of a wandering trader's set.
pub fn pool(profession: &str, level: usize) -> Option<Pool> {
    if let Some(book) = crate::generation::current().trades
        && let Some(set) = book
            .sets
            .iter()
            .find(|s| s.level == level && &*s.profession == profession)
    {
        return Some(Pool {
            sequence: set.sequence.as_deref(),
            amount: set.amount,
            choices: Choices::Changed(book, set),
        });
    }
    let set = trade_sets(profession)?.get(level)?;
    Some(Pool {
        sequence: set.sequence,
        amount: set.amount,
        choices: Choices::Stock(set),
    })
}
