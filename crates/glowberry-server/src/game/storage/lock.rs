//! Container locks use the item predicate saved on the block entity. A
//! component patch can add, replace or remove a default. Fields vanilla
//! doesn't know are ignored, as it ignores them.

use std::borrow::Cow;

use glowberry_data::{ItemId, StaticRegistry, SyncedRegistry, TagKey};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::ItemStack;

use crate::game::commands;

pub(in crate::game) fn matches(lock: &Tag, stack: &ItemStack) -> bool {
    let Some(key) = lock.as_compound() else {
        return false;
    };
    if key.is_empty() {
        return true;
    }
    if stack.is_empty() {
        return false;
    }
    key.iter().all(|(field, value)| match field {
        "items" => selection(value, |id| {
            if let Some(name) = id.strip_prefix('#') {
                TagKey::lookup("minecraft:item", &qualified(name))
                    .is_some_and(|tag| tag.contains(stack.item().0))
            } else {
                ItemId::from_name(id) == Some(stack.item())
            }
        }),
        "count" => range(value, stack.count()),
        "components" | "predicates" => {
            let Some(conditions) = value.as_compound() else {
                return false;
            };
            conditions.iter().all(|(name, expected)| {
                let id = qualified(name);
                component(stack, &id, |actual| {
                    if field == "components" {
                        actual == expected
                    } else {
                        predicate(&id, expected, stack, actual)
                    }
                })
            })
        }
        _ => true,
    })
}

/// Shows `test` the stack's own value of a component, or else its item's.
/// A stack without one passes nothing.
pub(in crate::game) fn component(
    stack: &ItemStack,
    id: &str,
    test: impl FnOnce(&Tag) -> bool,
) -> bool {
    if stack.patch().is_some() {
        let saved = stack.to_nbt(|_| {}).unwrap_or_default();
        let patch = saved.compound("components");
        if let Some(value) = patch.and_then(|values| values.get(id)) {
            return test(value);
        }
        if patch.is_some_and(|values| values.contains(&format!("!{id}"))) {
            return false;
        }
    }
    stack
        .item()
        .default_component(id)
        .is_some_and(|value| test(&commands::json_to_nbt(&value)))
}

pub(in crate::game) fn qualified(name: &str) -> Cow<'_, str> {
    if name.contains(':') {
        name.into()
    } else {
        format!("minecraft:{name}").into()
    }
}

fn selection(value: &Tag, test: impl Fn(&str) -> bool) -> bool {
    match value {
        Tag::String(id) => test(id),
        Tag::List(list) => list.iter().any(|tag| tag.as_str().is_some_and(&test)),
        _ => false,
    }
}

pub(in crate::game) fn member(registry: &str, expected: &Tag, actual: &str) -> bool {
    let actual = qualified(actual);
    selection(expected, |id| {
        let Some(name) = id.strip_prefix('#') else {
            return qualified(id) == actual;
        };
        let index = StaticRegistry::get(registry)
            .and_then(|r| r.id_of(&actual))
            .or_else(|| SyncedRegistry::get(registry).and_then(|r| r.id_of(&actual)));
        index.is_some_and(|index| {
            TagKey::lookup(registry, &qualified(name)).is_some_and(|tag| tag.contains(index))
        })
    })
}

pub(in crate::game) fn range(value: &Tag, actual: impl Into<f64>) -> bool {
    let actual = actual.into();
    if let Some(exact) = value.as_double() {
        return exact == actual;
    }
    value.as_compound().is_some_and(|bounds| {
        bounds.iter().all(|(bound, n)| match bound {
            "min" => n.as_double().is_some_and(|n| actual >= n),
            "max" => n.as_double().is_some_and(|n| actual <= n),
            _ => true,
        })
    })
}

fn fields(test: &Tag, check: impl Fn(&str, &Tag) -> bool) -> bool {
    test.as_compound()
        .is_some_and(|c| c.iter().all(|(key, value)| check(key, value)))
}

/// The components with tests of their own. For any other a test only asks
/// whether there is one.
pub(in crate::game) const TESTS: [&str; 15] = [
    "attribute_modifiers",
    "bundle_contents",
    "container",
    "custom_data",
    "damage",
    "enchantments",
    "firework_explosion",
    "fireworks",
    "jukebox_playable",
    "potion_contents",
    "stored_enchantments",
    "trim",
    "villager/variant",
    "writable_book_content",
    "written_book_content",
];

pub(in crate::game) fn predicate(id: &str, test: &Tag, stack: &ItemStack, actual: &Tag) -> bool {
    let data = actual.as_compound();
    let get = |name: &str| data.and_then(|c| c.get(name));
    match id {
        "minecraft:custom_data" => match test {
            Tag::String(text) => {
                commands::saved_compound(text).is_some_and(|c| subset(&Tag::compound(c), actual))
            }
            _ => subset(test, actual),
        },
        "minecraft:damage" => {
            let max = stack
                .integer_component(
                    "minecraft:max_damage",
                    stack.item().max_damage().map(i32::from),
                )
                .unwrap_or(0);
            let Some(damage) = actual.as_int() else {
                return false;
            };
            fields(test, |field, value| match field {
                "damage" => range(value, damage),
                "durability" => range(value, max.saturating_sub(damage)),
                _ => true,
            })
        }
        "minecraft:enchantments" | "minecraft:stored_enchantments" => {
            let Some(levels) = data else { return false };
            let check = |test: &Tag| enchantment(test, levels);
            test.as_list()
                .map_or_else(|| check(test), |tests| tests.iter().all(check))
        }
        "minecraft:container" | "minecraft:bundle_contents" => {
            let Some(slots) = actual.as_list() else {
                return false;
            };
            fields(test, |field, value| {
                field != "items"
                    || collection(value, slots, |matcher, slot| {
                        let Some(slot) = slot.as_compound() else {
                            return false;
                        };
                        let item = slot.compound("item").unwrap_or(slot);
                        ItemStack::from_nbt(item).is_ok_and(|stack| matches(matcher, &stack))
                    })
            })
        }
        "minecraft:trim" => fields(test, |key, value| {
            let registry = match key {
                "material" => "minecraft:trim_material",
                "pattern" => "minecraft:trim_pattern",
                _ => return true,
            };
            get(key)
                .and_then(Tag::as_str)
                .is_some_and(|id| member(registry, value, id))
        }),
        "minecraft:potion_contents" => fields(test, |key, value| {
            key != "potions"
                || get("potion")
                    .and_then(Tag::as_str)
                    .is_some_and(|id| member("minecraft:potion", value, id))
        }),
        "minecraft:jukebox_playable" => fields(test, |key, value| {
            key != "song"
                || actual
                    .as_str()
                    .is_some_and(|id| member("minecraft:jukebox_song", value, id))
        }),
        "minecraft:villager/variant" => actual
            .as_str()
            .is_some_and(|id| member("minecraft:villager_type", test, id)),
        "minecraft:written_book_content" | "minecraft:writable_book_content" => {
            fields(test, |key, value| match key {
                "pages" => collection(
                    value,
                    get(key).and_then(Tag::as_list).unwrap_or_default(),
                    |wanted, page| raw(page) == wanted,
                ),
                "title" | "author" => get(key).is_some_and(|field| raw(field) == value),
                "generation" => range(value, get(key).and_then(Tag::as_int).unwrap_or(0)),
                "resolved" => {
                    value.as_bool() == Some(get(key).and_then(Tag::as_bool).unwrap_or(false))
                }
                _ => true,
            })
        }
        "minecraft:fireworks" => fields(test, |key, value| match key {
            "flight_duration" => range(value, get(key).and_then(Tag::as_int).unwrap_or(0)),
            "explosions" => collection(
                value,
                get(key).and_then(Tag::as_list).unwrap_or_default(),
                explosion,
            ),
            _ => true,
        }),
        "minecraft:firework_explosion" => explosion(test, actual),
        "minecraft:attribute_modifiers" => fields(test, |key, value| {
            key != "modifiers"
                || actual
                    .as_list()
                    .is_some_and(|list| collection(value, list, modifier))
        }),
        _ => true,
    }
}

fn raw(value: &Tag) -> &Tag {
    value
        .as_compound()
        .and_then(|data| data.get("raw"))
        .unwrap_or(value)
}

/// A collection can constrain its length, require entries, and count how
/// many entries match individual conditions. The same entry can match twice.
fn collection(test: &Tag, list: &[Tag], check: impl Fn(&Tag, &Tag) -> bool) -> bool {
    fields(test, |key, value| match key {
        "size" => range(value, list.len() as i32),
        "contains" => value.as_list().is_some_and(|wanted| {
            wanted
                .iter()
                .all(|test| list.iter().any(|entry| check(test, entry)))
        }),
        "count" => value.as_list().is_some_and(|counts| {
            counts.iter().all(|clause| {
                let Some(clause) = clause.as_compound() else {
                    return false;
                };
                let (Some(test), Some(bounds)) = (clause.get("test"), clause.get("count")) else {
                    return false;
                };
                range(
                    bounds,
                    list.iter().filter(|entry| check(test, entry)).count() as i32,
                )
            })
        }),
        _ => true,
    })
}

fn modifier(test: &Tag, actual: &Tag) -> bool {
    let Some(data) = actual.as_compound() else {
        return false;
    };
    fields(test, |key, value| match key {
        "attribute" => data
            .str("type")
            .is_some_and(|id| member("minecraft:attribute", value, id)),
        "amount" => data.double(key).is_some_and(|amount| range(value, amount)),
        "slot" => Some(data.str(key).unwrap_or("any")) == value.as_str(),
        "id" | "operation" => data.get(key) == Some(value),
        _ => true,
    })
}

fn explosion(test: &Tag, actual: &Tag) -> bool {
    let Some(data) = actual.as_compound() else {
        return false;
    };
    fields(test, |key, value| match key {
        "shape" => data.get(key) == Some(value),
        "has_trail" | "has_twinkle" => Some(data.bool(key).unwrap_or(false)) == value.as_bool(),
        _ => true,
    })
}

fn enchantment(condition: &Tag, levels: &Compound) -> bool {
    levels.iter().any(|(name, level)| {
        fields(condition, |field, value| match field {
            "enchantments" => member("minecraft:enchantment", value, name),
            "levels" => level.as_int().is_some_and(|level| range(value, level)),
            _ => true,
        })
    })
}

pub(in crate::game) fn subset(expected: &Tag, actual: &Tag) -> bool {
    match (expected, actual) {
        (Tag::Compound(fields), Tag::Compound(values)) => fields
            .iter()
            .all(|(name, field)| values.get(name).is_some_and(|value| subset(field, value))),
        (Tag::List(fields), Tag::List(values)) => {
            if fields.is_empty() {
                return values.is_empty();
            }
            fields.len() <= values.len()
                && fields
                    .iter()
                    .all(|field| values.iter().any(|value| subset(field, value)))
        }
        _ => expected == actual,
    }
}
