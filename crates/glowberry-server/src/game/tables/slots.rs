//! Slot sources: where tables and commands can take stacks from.

use glowberry_nbt::Tag;
use glowberry_protocol::item::ItemStack;

use super::{
    Definition, Ran, Roll,
    decode::{Decoded, Decoder, Map, Needs, plain, text, unknown_type},
    entity::Person,
    functions::Contents,
    item::ItemTest,
    numbers::Number,
};
use crate::game::commands::slots;

type Give = dyn Fn(&mut Roll<'_>, &mut Vec<ItemStack>) -> Ran;

/// Reads out stacks, the empty ones too.
pub(super) struct Source {
    /// The steps it takes, besides those of the sources in it.
    steps: u32,
    give: Box<Give>,
}

impl Source {
    pub fn read(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        let (mut source, steps) = decoder.weigh(tag, |decoder| Self::one(decoder, tag))?;
        // Copying stacks costs more than the text it is written in.
        source.steps += steps + 8;
        Ok(source)
    }

    fn one(decoder: &mut Decoder, tag: &Tag) -> Decoded<Self> {
        if let Some(terms) = tag.as_list() {
            return Self::all(decoder, terms);
        }
        let map = Map::of(tag)?;
        let id = map.kind()?;
        decoder.nest(|decoder| {
            let mut inner = || Self::read(decoder, map.need("slot_source")?);
            match plain(&id) {
                "empty" => from(|_, _| Ok(())),
                "group" => match map.need("terms")? {
                    Tag::List(terms) => Self::all(decoder, terms),
                    one => Self::read(decoder, one),
                },
                "filtered" => {
                    let inner = inner()?;
                    let test = ItemTest::read(map.need("item_filter")?)?;
                    from(move |roll, out| {
                        for stack in inner.stacks(roll)? {
                            if test.passes(&stack)? {
                                out.push(stack);
                            }
                        }
                        Ok(())
                    })
                }
                "limit_slots" => {
                    let inner = inner()?;
                    let limit = Number::<i32>::read(decoder, map.need("limit")?)?;
                    from(move |roll, out| {
                        let mut found = inner.stacks(roll)?;
                        found.truncate(limit.or_zero(roll)?.max(0) as usize);
                        out.append(&mut found);
                        Ok(())
                    })
                }
                "contents" => {
                    let inner = inner()?;
                    let kind = Contents::read(map.need("component")?)?;
                    from(move |roll, out| {
                        for stack in inner.stacks(roll)? {
                            let held = kind.stacks(&stack)?.unwrap_or_default();
                            roll.spend(held.len() as u32)?;
                            out.extend(held.into_iter().map(|(_, stack)| stack));
                        }
                        Ok(())
                    })
                }
                "slot_range" => {
                    let name = text(map.need("slots")?)?;
                    let wanted =
                        slots::numbers(name).ok_or_else(|| format!("Unknown slots: {name}"))?;
                    let source = map.need("source")?;
                    if source.as_str() == Some("block_entity") {
                        decoder.need(Needs::BLOCK_ENTITY);
                        return from(move |roll, out| {
                            let block = roll.scene.block;
                            block.map_or(Ok(()), super::spend_data)?;
                            let held = block.and_then(|block| block.list("Items"));
                            for &slot in &wanted {
                                let held = held.unwrap_or_default().iter();
                                let mut held = held.filter_map(Tag::as_compound);
                                let held = held.find(|tag| tag.int("Slot") == Some(slot as i32));
                                let held = held.and_then(|tag| ItemStack::from_nbt(tag).ok());
                                out.push(held.unwrap_or_default());
                            }
                            Ok(())
                        });
                    }
                    let person = Person::read(decoder, source)?;
                    from(move |roll, out| {
                        if let Some(who) = person.of(&roll.scene.cast) {
                            out.extend(who.stacks(&wanted).into_iter().map(|(_, stack)| stack));
                        }
                        Ok(())
                    })
                }
                _ => Err(unknown_type("minecraft:slot_source_type", &id)),
            }
        })
    }

    fn all(decoder: &mut Decoder, terms: &[Tag]) -> Decoded<Self> {
        let terms = terms.iter().map(|tag| Self::read(decoder, tag));
        let terms = terms.collect::<Decoded<Vec<_>>>()?;
        from(move |roll, out| {
            for term in &terms {
                out.append(&mut term.stacks(roll)?);
            }
            Ok(())
        })
    }

    pub fn stacks(&self, roll: &mut Roll<'_>) -> Ran<Vec<ItemStack>> {
        roll.spend(self.steps)?;
        let mut stacks = Vec::new();
        (self.give)(roll, &mut stacks)?;
        Ok(stacks)
    }
}

fn from(give: impl Fn(&mut Roll<'_>, &mut Vec<ItemStack>) -> Ran + 'static) -> Decoded<Source> {
    Ok(Source {
        steps: 8,
        give: Box::new(give),
    })
}
