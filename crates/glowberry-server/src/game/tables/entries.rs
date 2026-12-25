//! Loot tables from packs. A roll draws its randoms in the order the baked
//! ones do in `crate::loot`.

use glowberry_data::{ItemId, definitions::Kind};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::ItemStack;
use smallvec::SmallVec;

use super::{
    Definition, Ran, Ref, Roll, all, any,
    conditions::{Test, clear},
    decode::{
        Decoded, Decoder, Map, Names, entry, identifier, integer, list, plain, text, unknown_type,
    },
    functions::{Changes, Stack},
    numbers::Number,
    slots::Source,
};
use crate::{container::enchanting::EnchantRandom, loot};

/// Takes each stack as it is made.
pub(crate) type Out<'a> = dyn FnMut(Stack, &mut Roll<'_>) -> Ran + 'a;

pub(crate) struct Table {
    /// The sequence of randoms it draws from, if it names one.
    pub sequence: Option<Box<str>>,
    /// What it is for, which says what a roll of it can count on.
    pub kind: Option<Box<str>>,
    pools: Vec<Pool>,
    changes: Changes,
}

struct Pool {
    entries: Vec<Entry>,
    test: Option<Test>,
    rolls: Number<i32>,
    bonus: Number<f32>,
    changes: Changes,
}

pub(super) struct Entry {
    test: Option<Test>,
    part: Part,
}

enum Part {
    /// Every child.
    Group(Vec<Entry>),
    /// Children until one's test fails.
    Sequence(Vec<Entry>),
    /// The first child whose test passes.
    Alternatives(Vec<Entry>),
    Leaf(Leaf),
    /// Each item of a tag, on its own.
    Items(Names, Leaf),
}

struct Leaf {
    weight: i32,
    quality: i32,
    changes: Changes,
    make: Make,
}

enum Make {
    Nothing,
    Item(ItemId),
    Items(Names),
    Table(Ref<Table>),
    Inline(Box<Table>),
    Slots(Source),
    Dynamic(Box<str>),
}

/// A leaf that can come up, and which of a tag's items it stands for.
type Candidate<'t> = (&'t Leaf, Option<ItemId>);

impl Definition for Table {
    const KIND: Kind = Kind::LootTable;

    fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        decoder.nest(|decoder| {
            let kind = map.maybe("type", |tag| {
                Ok(tag.as_str().and_then(|n| identifier(n).ok()))
            })?;
            let sequence = map.maybe("random_sequence", |tag| identifier(text(tag)?))?;
            let pools = map.maybe("pools", list)?.unwrap_or_default().iter();
            let pools = pools.map(|tag| Pool::read(decoder, tag));
            Ok(Self {
                sequence: sequence.map(Into::into),
                kind: kind.flatten().map(Into::into),
                pools: pools.collect::<Decoded<_>>()?,
                changes: Changes::of(decoder, map)?,
            })
        })
    }
}

impl Table {
    pub fn roll(&self, roll: &mut Roll<'_>, out: &mut Out<'_>) -> Ran {
        roll.spend(1)?;
        for pool in &self.pools {
            pool.roll(roll, &mut |mut stack, roll| {
                self.changes.apply(&mut stack, roll)?;
                out(stack, roll)
            })?;
        }
        Ok(())
    }
}

impl Pool {
    fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        Ok(Self {
            entries: entries(decoder, map.need("entries")?)?,
            test: Test::of(decoder, map)?,
            rolls: Number::read(decoder, map.need("rolls")?)?,
            bonus: match map.get("bonus_rolls") {
                Some(tag) => Number::read(decoder, tag)?,
                None => Number::Fixed(0.0),
            },
            changes: Changes::of(decoder, map)?,
        })
    }

    fn roll(&self, roll: &mut Roll<'_>, out: &mut Out<'_>) -> Ran {
        roll.spend(1)?;
        if !clear(&self.test, roll)? {
            return Ok(());
        }
        let luck = roll.scene.luck;
        let mut rolls = i64::from(self.rolls.or_zero(roll)?);
        if luck != 0.0 {
            let more = (self.bonus.or_zero(roll)? * luck).floor() as i64;
            rolls = rolls.saturating_add(more);
        }
        for _ in 0..rolls {
            roll.spend(1)?;
            let mut found = SmallVec::<[Candidate<'_>; 8]>::new();
            for entry in &self.entries {
                entry.expand(roll, &mut found)?;
            }
            found.retain(|(leaf, _)| leaf.chance(luck) > 0);
            let total: u64 = found.iter().map(|(leaf, _)| leaf.chance(luck)).sum();
            let chosen = match *found {
                [] => continue,
                [one] => one,
                _ => {
                    let total = u32::try_from(total).unwrap_or(u32::MAX);
                    let mut left = u64::from(roll.below(total));
                    let chosen = found.iter().find(|(leaf, _)| {
                        let chance = leaf.chance(luck);
                        let here = left < chance;
                        left = left.saturating_sub(chance);
                        here
                    });
                    *chosen.unwrap_or(&found[0])
                }
            };
            make(chosen, roll, &mut |mut stack, roll| {
                self.changes.apply(&mut stack, roll)?;
                out(stack, roll)
            })?;
        }
        Ok(())
    }
}

fn entries(decoder: &mut Decoder, tag: &Tag) -> Decoded<Vec<Entry>> {
    let entries = list(tag)?.iter();
    entries.map(|tag| Entry::read(decoder, tag)).collect()
}

impl Entry {
    pub fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let map = Map::of(tag)?;
        let id = map.kind()?;
        decoder.nest(|decoder| {
            let test = Test::of(decoder, map)?;
            let mut children = || match map.get("children") {
                Some(tag) => entries(decoder, tag),
                None => Ok(Vec::new()),
            };
            let part = match plain(&id) {
                "group" => Part::Group(children()?),
                "sequence" => Part::Sequence(children()?),
                "alternatives" => Part::Alternatives(children()?),
                kind => {
                    let mut expand = None;
                    let make = match kind {
                        "empty" => Make::Nothing,
                        "item" => match entry("minecraft:item", map.need("name")?)? {
                            0 => return Err("Item must not be minecraft:air".into()),
                            id => Make::Item(ItemId(id as u16)),
                        },
                        "tag" => {
                            let items = || Names::read("minecraft:item", map.need("items")?);
                            if map.flag("expand", false)? {
                                expand = Some(items()?);
                                Make::Nothing
                            } else {
                                Make::Items(items()?)
                            }
                        }
                        "loot_table" => match map.need("value")? {
                            Tag::String(name) => Make::Table(decoder.refer(name)?),
                            inline => Make::Inline(Box::new(Table::read(decoder, inline)?)),
                        },
                        "slots" => Make::Slots(Source::read(decoder, map.need("slot_source")?)?),
                        "dynamic" => {
                            let name = identifier(text(map.need("name")?)?)?;
                            Make::Dynamic(name.into())
                        }
                        _ => return Err(unknown_type("minecraft:loot_pool_entry_type", &id)),
                    };
                    let leaf = Leaf {
                        weight: map.maybe("weight", integer)?.unwrap_or(1),
                        quality: map.maybe("quality", integer)?.unwrap_or(0),
                        changes: Changes::of(decoder, map)?,
                        make,
                    };
                    match expand {
                        Some(items) => Part::Items(items, leaf),
                        None => Part::Leaf(leaf),
                    }
                }
            };
            Ok(Self { test, part })
        })
    }

    /// Adds the leaves this stands for, and says whether its test passed.
    fn expand<'t>(
        &'t self,
        roll: &mut Roll<'_>,
        out: &mut SmallVec<[Candidate<'t>; 8]>,
    ) -> Ran<bool> {
        roll.spend(1)?;
        if !clear(&self.test, roll)? {
            return Ok(false);
        }
        match &self.part {
            Part::Group(children) => {
                for child in children {
                    child.expand(roll, out)?;
                }
            }
            Part::Sequence(children) => return all(children, |child| child.expand(roll, out)),
            Part::Alternatives(children) => return any(children, |child| child.expand(roll, out)),
            Part::Leaf(leaf) => out.push((leaf, None)),
            Part::Items(items, leaf) => {
                let ids = items.members(roll)?.iter();
                out.extend(ids.map(|&id| (leaf, Some(ItemId(id)))));
            }
        }
        Ok(true)
    }

    /// Makes everything it stands for, whatever the weights.
    pub(super) fn each(&self, roll: &mut Roll<'_>, out: &mut Out<'_>) -> Ran {
        let mut found = SmallVec::new();
        self.expand(roll, &mut found)?;
        for candidate in found {
            make(candidate, roll, out)?;
        }
        Ok(())
    }
}

impl Leaf {
    fn chance(&self, luck: f32) -> u64 {
        let chance = (self.weight as f32 + self.quality as f32 * luck).floor();
        if luck == 0.0 {
            self.weight.max(0) as u64
        } else {
            chance.clamp(0.0, i32::MAX as f32) as u64
        }
    }
}

fn make((leaf, item): Candidate<'_>, roll: &mut Roll<'_>, out: &mut Out<'_>) -> Ran {
    let mut give = |mut stack: Stack, roll: &mut Roll<'_>| {
        leaf.changes.apply(&mut stack, roll)?;
        out(stack, roll)
    };
    if let Some(item) = item {
        return give(Stack::of(item, 1, None), roll);
    }
    match &leaf.make {
        Make::Nothing => {}
        Make::Item(item) => give(Stack::of(*item, 1, None), roll)?,
        Make::Items(items) => {
            for &item in items.members(roll)? {
                give(Stack::of(ItemId(item), 1, None), roll)?;
            }
        }
        Make::Inline(table) => table.roll(roll, &mut give)?,
        Make::Table(named) => match named.get() {
            Some(table) => table.roll(roll, &mut give)?,
            None => loot::nested(&named.name, roll, &mut give)?,
        },
        Make::Slots(source) => {
            for stack in source.stacks(roll)? {
                roll.spend(1)?;
                if !stack.is_empty() {
                    give(Stack::new(&stack), roll)?;
                }
            }
        }
        Make::Dynamic(name) => {
            for stack in held(name, roll)? {
                give(Stack::new(&stack), roll)?;
            }
        }
    }
    Ok(())
}

/// What only the block knows: a pot's sides, or a shulker box's insides.
fn held(name: &str, roll: &Roll<'_>) -> Ran<Vec<ItemStack>> {
    let Some(block) = roll.scene.block else {
        return Ok(Vec::new());
    };
    super::spend_data(block)?;
    let read = |tag: &Compound| ItemStack::from_nbt(tag).ok();
    Ok(match name {
        "minecraft:sherds" => {
            let sides = ["back", "left", "right", "front"].into_iter();
            let sherds = block.compound("sherds");
            let sides = sides.filter_map(|side| sherds?.compound(side));
            sides.filter_map(read).collect()
        }
        "minecraft:contents" => {
            let items = block.list("Items").unwrap_or_default().iter();
            items
                .filter_map(Tag::as_compound)
                .filter_map(read)
                .collect()
        }
        _ => Vec::new(),
    })
}
