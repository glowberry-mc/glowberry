//! What an item has to be, as commands write it: `stone`, `#swords` or `*`,
//! then tests in brackets. `,` needs both sides and `|` either.
use super::*;
use crate::game::storage::lock;
use glowberry_data::{ItemId, StaticRegistry, TagKey};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::ComponentType;

enum Base {
    Any,
    Item(ItemId),
    Tag(TagKey),
}

enum Test {
    Has(String),
    Equals(String, Tag),
    Count(Tag),
    /// The key and conditions a container's lock would save.
    Like(Tag),
}

/// Each of these needs one of its tests to come out as it says.
type Clause = Vec<(bool, Test)>;

pub(super) struct ItemTest {
    base: Base,
    clauses: Vec<Clause>,
}

impl ItemTest {
    pub(super) fn parse(reader: &mut Cursor<'_>) -> Result<Self, CommandError> {
        let start = reader.pos;
        let base = if reader.eat('*') {
            Base::Any
        } else if reader.eat('#') {
            let id = arguments::normalise_id(arguments::parse_resource_location(reader)?);
            Base::Tag(TagKey::lookup("minecraft:item", &id).ok_or_else(|| {
                let end = reader.pos;
                unknown("arguments.item.tag.unknown", id.clone().into_owned(), end)
            })?)
        } else {
            let id = arguments::normalise_id(arguments::parse_resource_location(reader)?);
            Base::Item(ItemId::from_name(&id).ok_or_else(|| {
                unknown("argument.item.id.invalid", id.clone().into_owned(), start)
            })?)
        };
        // The tests can stand apart from what they are about.
        let end = reader.pos;
        reader.skip_whitespace();
        let mut clauses = Vec::new();
        if !reader.eat('[') {
            reader.pos = end;
        } else {
            reader.skip_whitespace();
            while !reader.eat(']') {
                let mut clause = Vec::new();
                loop {
                    reader.skip_whitespace();
                    let negated = reader.eat('!');
                    reader.skip_whitespace();
                    clause.push((!negated, Test::parse(reader)?));
                    reader.skip_whitespace();
                    if !reader.eat('|') {
                        break;
                    }
                }
                clauses.push(clause);
                if reader.eat(']') {
                    break;
                }
                if !reader.eat(',') {
                    return Err(unknown(
                        "argument.literal.incorrect",
                        "|".to_owned(),
                        reader.pos,
                    ));
                }
                // Another test has to follow, not the end.
                reader.skip_whitespace();
                if reader.peek() == Some(']') {
                    return Err(reader.error("argument.id.invalid"));
                }
            }
        }
        Ok(Self { base, clauses })
    }

    pub(super) fn matches(&self, stack: &ItemStack) -> bool {
        !stack.is_empty()
            && match self.base {
                Base::Any => true,
                Base::Item(id) => stack.item() == id,
                Base::Tag(tag) => tag.contains(stack.item().0),
            }
            && self.clauses.iter().all(|clause| {
                clause
                    .iter()
                    .any(|(wanted, test)| test.passes(stack) == *wanted)
            })
    }
}

impl Test {
    fn parse(reader: &mut Cursor<'_>) -> Result<Self, CommandError> {
        let start = reader.pos;
        let id = arguments::normalise_id(arguments::parse_resource_location(reader)?).into_owned();
        reader.skip_whitespace();
        let count = id == "minecraft:count";
        let component = ComponentType::from_name(&id);
        if reader.eat('~') {
            let known = StaticRegistry::get("minecraft:data_component_predicate_type")
                .is_some_and(|registry| registry.id_of(&id).is_some());
            if !known && !count && component.is_none() {
                return Err(unknown("arguments.item.predicate.unknown", id, start));
            }
            reader.skip_whitespace();
            let at = reader.pos;
            let value = snbt::parse(reader)?;
            // These also take a list, some text or a number.
            let any = matches!(
                id.as_str(),
                "minecraft:custom_data"
                    | "minecraft:enchantments"
                    | "minecraft:stored_enchantments"
                    | "minecraft:villager/variant"
            );
            if matches!(
                id.as_str(),
                "minecraft:enchantments" | "minecraft:stored_enchantments"
            ) && crate::game::tables::check_item_predicate(
                id.trim_start_matches("minecraft:"),
                &value,
            )
            .is_err()
            {
                return Err(malformed("arguments.item.predicate.malformed", id, at));
            }
            if !any && value.as_compound().is_none() && (!count || value.as_double().is_none()) {
                return Err(malformed("arguments.item.predicate.malformed", id, at));
            }
            return Ok(if count {
                Self::Count(value)
            } else if !known {
                Self::Has(id)
            } else {
                let conditions = Compound::new().with(id.as_str(), value);
                Self::Like(Tag::compound(
                    Compound::new().with("predicates", conditions),
                ))
            });
        }
        if component.is_none() && !count {
            return Err(unknown("arguments.item.component.unknown", id, start));
        }
        if !reader.eat('=') {
            return Ok(Self::Has(id));
        }
        reader.skip_whitespace();
        let at = reader.pos;
        let value = snbt::parse(reader)?;
        let value = match component {
            Some(component) => component.canonical_nbt(&value),
            None if value.as_compound().is_some() || value.as_double().is_some() => {
                return Ok(Self::Count(value));
            }
            None => None,
        };
        match value {
            Some(value) => Ok(Self::Equals(id, value)),
            None => Err(malformed("arguments.item.component.malformed", id, at)),
        }
    }

    fn passes(&self, stack: &ItemStack) -> bool {
        match self {
            Self::Has(id) => id == "minecraft:count" || lock::component(stack, id, |_| true),
            Self::Equals(id, value) => lock::component(stack, id, |own| {
                own == value
                    || ComponentType::from_name(id)
                        .and_then(|ty| ty.canonical_nbt(own))
                        .as_ref()
                        == Some(value)
            }),
            Self::Count(range) => lock::range(range, stack.count()),
            Self::Like(key) => lock::matches(key, stack),
        }
    }
}

fn unknown(key: &'static str, id: String, at: usize) -> CommandError {
    CommandError::with_args(key, [id.into()], Some(at))
}

fn malformed(key: &'static str, id: String, at: usize) -> CommandError {
    let args = [id.into(), "invalid value".to_owned().into()];
    CommandError::with_args(key, args, Some(at))
}
