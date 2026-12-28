//! Item components as vanilla's persistent codecs write them. The same form
//! becomes NBT on disk and determines the component hashes clients send back.
//! The stream codec's bytes can have entirely different types and defaults.

mod records;

use super::{Component, ComponentType, ComponentValue as Value, ItemStack, registry_entries};
use crate::nbt::{Compound, Tag};

pub(super) fn animal_values(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "fox/variant" => &["red", "snow"],
        "salmon/size" => &["small", "medium", "large"],
        "parrot/variant" => &["red_blue", "blue", "green", "yellow_blue", "gray"],
        "mooshroom/variant" => &["red", "brown"],
        "rabbit/variant" => &["brown", "white", "black", "white_splotched", "gold", "salt"],
        "horse/variant" => &[
            "white",
            "creamy",
            "chestnut",
            "brown",
            "black",
            "gray",
            "dark_brown",
        ],
        "llama/variant" => &["creamy", "white", "brown", "gray"],
        "axolotl/variant" => &["lucy", "wild", "gold", "cyan", "blue"],
        _ => return None,
    })
}

pub(super) const FISH_PATTERNS: [[&str; 6]; 2] = [
    ["kob", "sunstreak", "snooper", "dasher", "brinely", "spotty"],
    [
        "flopper",
        "stripey",
        "glitter",
        "blockfish",
        "betty",
        "clayfish",
    ],
];

pub(super) const DYE_COLOURS: &[&str] = &[
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

pub(super) const USE_ANIMATIONS: &[&str] = &[
    "none",
    "eat",
    "drink",
    "block",
    "bow",
    "trident",
    "crossbow",
    "spyglass",
    "toot_horn",
    "brush",
    "bundle",
    "spear",
];

pub(super) const EQUIPMENT_SLOTS: &[&str] = &[
    "mainhand", "feet", "legs", "chest", "head", "offhand", "body", "saddle",
];

pub(in crate::item) fn component_value(
    ty: ComponentType,
    component: &Component,
) -> Option<Persistent> {
    Some(match component {
        Component::Integer(value) => int(*value),
        Component::Text(text) => text_value(text)?,
        Component::Lore(lines) => list(lines.iter().map(text_value).collect::<Option<Vec<_>>>()?),
        Component::Enchantments(enchantments) => map(enchantments
            .iter()
            .map(|value| {
                Some((
                    registry("minecraft:enchantment", value.id)?,
                    int(i32::from(value.level)),
                ))
            })
            .collect::<Option<Vec<_>>>()?),
        Component::CustomData(data) => nbt_compound(data.as_compound()),
        Component::EntityData(entity) => {
            let name = match ty.name() {
                "minecraft:entity_data" => "minecraft:entity_type",
                "minecraft:block_entity_data" => "minecraft:block_entity_type",
                _ => return None,
            };
            map(entity
                .data
                .as_compound()
                .iter()
                .filter(|(key, _)| *key != "id")
                .map(|(key, tag)| (string(key), nbt_value(tag)))
                .chain([(string("id"), registry(name, entity.kind)?)]))
        }
        Component::Container(slots) => list(
            slots
                .iter()
                .enumerate()
                .filter_map(|(index, item)| Some((index, item.as_ref()?)))
                .map(|(index, item)| {
                    Some(fields([
                        ("slot", Some(int(index as i32))),
                        ("item", Some(stack_template(item)?)),
                    ]))
                })
                .collect::<Option<Vec<_>>>()?,
        ),
        Component::BlockState(properties) => map(properties
            .iter()
            .map(|property| (string(&property.name), string(&property.value)))),
        Component::Other(value) => generic_value(ty.name().strip_prefix("minecraft:")?, value)?,
    })
}

pub(super) fn stack_template(stack: &ItemStack) -> Option<Persistent> {
    if stack.is_empty() || !(1..=99).contains(&stack.count()) {
        return None;
    }
    let patch = stack
        .patch()
        .map(|patch| {
            let mut entries = Vec::new();
            for (ty, value) in patch.added() {
                if !transient(ty.name()) {
                    entries.push((string(ty.name()), component_value(*ty, value)?));
                }
            }
            for ty in patch.removed() {
                // Removals use the persistent Unit codec.
                if !transient(ty.name()) {
                    entries.push((string(&format!("!{}", ty.name())), map([])));
                }
            }
            for (key, tag) in patch.kept().iter() {
                entries.push((string(key), Persistent::Kept(tag.clone())));
            }
            Some(map(entries))
        })
        .transpose_option()?;
    Some(fields([
        (
            "id",
            Some(registry("minecraft:item", i32::from(stack.item().0))?),
        ),
        ("count", (stack.count() != 1).then(|| int(stack.count()))),
        ("components", patch),
    ]))
}

pub(super) fn transient(name: &str) -> bool {
    matches!(
        name,
        "minecraft:creative_slot_lock"
            | "minecraft:additional_trade_cost"
            | "minecraft:map_post_processing"
    )
}

fn generic_value(name: &str, value: &Value) -> Option<Persistent> {
    Some(match (name, value) {
        ("unbreakable" | "glider" | "waxed", Value::Unit) => map([]),
        ("intangible_projectile", Value::Nbt(Tag::Compound(_))) => map([]),
        ("lock", Value::Nbt(tag)) => nbt_value(tag),
        ("minimum_attack_charge" | "potion_duration_scale", Value::Float(bits)) => {
            Persistent::Float(f32::from_bits(*bits))
        }
        ("enchantment_glint_override", Value::Bool(value)) => boolean(*value),
        ("item_model" | "tooltip_style" | "note_block_sound", Value::String(value)) => {
            identifier(value)
        }
        ("dyed_color", Value::Int(value))
        | ("map_id" | "ominous_bottle_amplifier", Value::VarInt(value)) => int(*value),
        ("enchantable" | "villager_food", Value::VarInt(value)) => fields([(
            if name == "enchantable" {
                "value"
            } else {
                "nutrition"
            },
            Some(int(*value)),
        )]),
        ("rarity", Value::VarInt(id)) => enumeration(*id, &["common", "uncommon", "rare", "epic"])?,
        ("damage_type" | "block_transformer", Value::VarInt(id)) => registry(
            if name == "damage_type" {
                "minecraft:damage_type"
            } else {
                "minecraft:block_transformer"
            },
            *id,
        )?,
        ("attribute_modifiers", Value::List(values)) => {
            list(values.iter().map(attribute).collect::<Option<Vec<_>>>()?)
        }
        ("trim", Value::Record(values)) => {
            let [material, pattern] = values.as_ref() else {
                return None;
            };
            fields([
                ("material", Some(trim_reference(material, false)?)),
                ("pattern", Some(trim_reference(pattern, true)?)),
            ])
        }
        ("provides_trim_material", material) => trim_reference(material, false)?,
        ("potion_contents", Value::Record(values)) => potion(values)?,
        ("written_book_content", Value::Record(values)) => written_book(values)?,
        ("writable_book_content", Value::List(values)) => fields([(
            "pages",
            if values.is_empty() {
                None
            } else {
                Some(list(
                    values
                        .iter()
                        .map(|page| filterable(page, value_string))
                        .collect::<Option<Vec<_>>>()?,
                ))
            },
        )]),
        ("charged_projectiles" | "bundle_contents", Value::List(stacks)) => list(
            stacks
                .iter()
                .map(template_value)
                .collect::<Option<Vec<_>>>()?,
        ),
        ("use_remainder" | "sulfur_cube_content", stack) => template_value(stack)?,
        _ => return records::record_component(name, value),
    })
}

fn template_value(value: &Value) -> Option<Persistent> {
    let Value::Stack(stack) = value else {
        return None;
    };
    stack_template(stack)
}

fn attribute(value: &Value) -> Option<Persistent> {
    let Value::Record(entry) = value else {
        return None;
    };
    let [
        Value::VarInt(attribute),
        Value::String(id),
        Value::Double(amount),
        Value::VarInt(operation),
        Value::VarInt(slot),
        display,
    ] = entry.as_ref()
    else {
        return None;
    };
    let display = match display {
        Value::VarInt(0) => None,
        Value::VarInt(1) => Some(fields([("type", Some(string("hidden")))])),
        Value::Record(values) => {
            let [Value::VarInt(2), Value::Nbt(text)] = values.as_ref() else {
                return None;
            };
            Some(fields([
                ("type", Some(string("override"))),
                ("value", Some(text_value(text)?)),
            ]))
        }
        _ => return None,
    };
    Some(fields([
        ("type", Some(registry("minecraft:attribute", *attribute)?)),
        ("id", Some(identifier(id))),
        ("amount", Some(Persistent::Double(f64::from_bits(*amount)))),
        (
            "operation",
            Some(enumeration(
                *operation,
                &["add_value", "add_multiplied_base", "add_multiplied_total"],
            )?),
        ),
        (
            "slot",
            if *slot == 0 {
                None
            } else {
                Some(enumeration(
                    *slot,
                    &[
                        "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head",
                        "armor", "body", "saddle",
                    ],
                )?)
            },
        ),
        ("display", display),
    ]))
}

fn trim_reference(value: &Value, pattern: bool) -> Option<Persistent> {
    let (name, asset) = if pattern {
        ("minecraft:trim_pattern", "asset_id")
    } else {
        ("minecraft:trim_material", "palette_id")
    };
    match value {
        Value::VarInt(id) => registry(name, id.checked_sub(1)?),
        Value::Record(values) => {
            let [Value::VarInt(0), Value::Record(direct)] = values.as_ref() else {
                return None;
            };
            let [Value::String(id), Value::Nbt(text), tail @ ..] = direct.as_ref() else {
                return None;
            };
            let decal = match (pattern, tail) {
                (true, [Value::Bool(value)]) => Some(boolean(*value)),
                (false, []) => None,
                _ => return None,
            };
            Some(fields([
                (asset, Some(identifier(id))),
                ("description", Some(text_value(text)?)),
                ("decal", decal),
            ]))
        }
        _ => None,
    }
}

fn potion(values: &[Value]) -> Option<Persistent> {
    let [
        Value::Optional(potion),
        Value::Optional(colour),
        Value::List(effects),
        Value::Optional(name),
    ] = values
    else {
        return None;
    };
    let potion = potion
        .as_deref()
        .map(|value| {
            let Value::VarInt(id) = value else {
                return None;
            };
            registry("minecraft:potion", *id)
        })
        .transpose_option()?;
    let colour = colour.as_deref().map(value_int).transpose_option()?;
    let name = name.as_deref().map(value_string).transpose_option()?;
    let effects = if effects.is_empty() {
        None
    } else {
        Some(list(
            effects.iter().map(effect).collect::<Option<Vec<_>>>()?,
        ))
    };
    Some(fields([
        ("potion", potion),
        ("custom_color", colour),
        ("custom_effects", effects),
        ("custom_name", name),
    ]))
}

fn effect(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    let [Value::VarInt(id), Value::Record(details)] = values.as_ref() else {
        return None;
    };
    effect_details(details, Some(registry("minecraft:mob_effect", *id)?))
}

fn effect_details(values: &[Value], id: Option<Persistent>) -> Option<Persistent> {
    let [
        Value::VarInt(amplifier),
        Value::VarInt(duration),
        Value::Bool(ambient),
        Value::Bool(particles),
        Value::Bool(icon),
        Value::Optional(hidden),
    ] = values
    else {
        return None;
    };
    let hidden = hidden
        .as_deref()
        .map(|value| {
            let Value::Record(values) = value else {
                return None;
            };
            effect_details(values, None)
        })
        .transpose_option()?;
    Some(fields([
        ("id", id),
        (
            "amplifier",
            if *amplifier == 0 {
                None
            } else {
                Some(Persistent::Byte(u8::try_from(*amplifier).ok()? as i8))
            },
        ),
        ("duration", (*duration != 0).then(|| int(*duration))),
        ("ambient", ambient.then(|| boolean(true))),
        ("show_particles", (!particles).then(|| boolean(false))),
        ("show_icon", Some(boolean(*icon))),
        ("hidden_effect", hidden),
    ]))
}

fn written_book(values: &[Value]) -> Option<Persistent> {
    let [
        title,
        author,
        Value::VarInt(generation),
        Value::List(pages),
        Value::Bool(resolved),
    ] = values
    else {
        return None;
    };
    let pages = if pages.is_empty() {
        None
    } else {
        Some(list(
            pages
                .iter()
                .map(|page| {
                    filterable(page, |value| {
                        let Value::Nbt(text) = value else { return None };
                        text_value(text)
                    })
                })
                .collect::<Option<Vec<_>>>()?,
        ))
    };
    Some(fields([
        ("title", Some(filterable(title, value_string)?)),
        ("author", Some(value_string(author)?)),
        ("generation", (*generation != 0).then(|| int(*generation))),
        ("pages", pages),
        ("resolved", resolved.then(|| boolean(true))),
    ]))
}

fn filterable(value: &Value, persist: impl Fn(&Value) -> Option<Persistent>) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    let [raw, Value::Optional(filtered)] = values.as_ref() else {
        return None;
    };
    let raw = persist(raw)?;
    if let Some(filtered) = filtered {
        Some(fields([
            ("raw", Some(raw)),
            ("filtered", Some(persist(filtered)?)),
        ]))
    } else {
        Some(fields([("raw", Some(raw))]))
    }
}

fn value_string(value: &Value) -> Option<Persistent> {
    let Value::String(text) = value else {
        return None;
    };
    Some(string(text))
}

fn value_int(value: &Value) -> Option<Persistent> {
    match value {
        Value::Int(value) | Value::VarInt(value) => Some(int(*value)),
        _ => None,
    }
}

fn text_value(tag: &Tag) -> Option<Persistent> {
    match tag {
        Tag::String(text) => Some(string(text)),
        Tag::Compound(fields) => {
            if let [(_, Tag::String(text))] = fields.entries()
                && fields.contains("text")
            {
                return Some(string(text));
            }
            let mut entries = Vec::with_capacity(fields.len());
            for (key, value) in fields.iter() {
                let hash = match key {
                    "text" | "translate" | "fallback" | "keybind" | "selector" | "nbt"
                    | "source" | "block" | "entity" | "color" | "insertion" => {
                        string(value.as_str()?)
                    }
                    "font" | "storage" => identifier(value.as_str()?),
                    "shadow_color" => int(value.as_int()?),
                    "bold" | "italic" | "underlined" | "strikethrough" | "obfuscated"
                    | "interpret" | "plain" => boolean(value.as_bool()?),
                    "extra" => list(
                        value
                            .as_list()?
                            .iter()
                            .map(text_value)
                            .collect::<Option<Vec<_>>>()?,
                    ),
                    "with" => list(
                        value
                            .as_list()?
                            .iter()
                            .map(|value| match value {
                                Tag::String(_) | Tag::Compound(_) => text_value(value),
                                Tag::Short(_)
                                | Tag::Int(_)
                                | Tag::Long(_)
                                | Tag::Float(_)
                                | Tag::Double(_) => Some(nbt_value(value)),
                                _ => None,
                            })
                            .collect::<Option<Vec<_>>>()?,
                    ),
                    "separator" => text_value(value)?,
                    "click_event" | "hover_event" | "score" => nbt_compound(value.as_compound()?),
                    _ => return None,
                };
                entries.push((string(key), hash));
            }
            Some(map(entries))
        }
        _ => None,
    }
}

/// A component value before conversion to saved NBT or a wire hash.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::item) enum Persistent {
    /// Booleans become bytes in saved NBT and have their own hash tag.
    Bool(bool),
    Byte(i8),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(Box<str>),
    List(Vec<Persistent>),
    /// Entries in the codec's order. Every key is a string in practice.
    Map(Vec<(Persistent, Persistent)>),
    /// An `IntStream`, such as a UUID or block position.
    IntArray(Box<[i32]>),
    /// NBT the codec passes through as it is.
    Nbt(Tag),
    /// A saved component Glowberry doesn't model. It goes back to disk as it
    /// was read, but clients never had it, so hashes leave it out.
    Kept(Tag),
}

impl Persistent {
    /// Converts to the saved NBT representation. Returns `None` if a map
    /// has a non-string key.
    pub(in crate::item) fn to_nbt(&self) -> Option<Tag> {
        Some(match self {
            Self::Bool(value) => Tag::Byte(i8::from(*value)),
            Self::Byte(value) => Tag::Byte(*value),
            Self::Int(value) => Tag::Int(*value),
            Self::Long(value) => Tag::Long(*value),
            Self::Float(value) => Tag::Float(*value),
            Self::Double(value) => Tag::Double(*value),
            Self::String(value) => Tag::String(value.clone()),
            Self::List(values) => Tag::List(
                values
                    .iter()
                    .map(Self::to_nbt)
                    .collect::<Option<Box<[_]>>>()?,
            ),
            Self::Map(entries) => {
                let mut compound = Compound::with_capacity(entries.len());
                for (key, value) in entries {
                    let Self::String(key) = key else { return None };
                    compound.insert(key.clone(), value.to_nbt()?);
                }
                Tag::compound(compound)
            }
            Self::IntArray(values) => Tag::IntArray(values.clone()),
            Self::Nbt(tag) | Self::Kept(tag) => tag.clone(),
        })
    }
}

fn nbt_value(tag: &Tag) -> Persistent {
    Persistent::Nbt(tag.clone())
}

fn nbt_compound(compound: &Compound) -> Persistent {
    Persistent::Nbt(Tag::compound(compound.clone()))
}

fn enumeration(id: i32, names: &[&str]) -> Option<Persistent> {
    Some(string(names.get(id as usize)?))
}

fn registry(name: &str, id: i32) -> Option<Persistent> {
    Some(string(registry_entries(name)?.get(id as usize)?))
}

fn identifier(id: &str) -> Persistent {
    if id.contains(':') {
        string(id)
    } else {
        string(&format!("minecraft:{id}"))
    }
}

fn fields<const N: usize>(entries: [(&str, Option<Persistent>); N]) -> Persistent {
    map(entries
        .into_iter()
        .filter_map(|(name, value)| Some((string(name), value?))))
}

fn map(entries: impl IntoIterator<Item = (Persistent, Persistent)>) -> Persistent {
    Persistent::Map(entries.into_iter().collect())
}

fn list(entries: impl IntoIterator<Item = Persistent>) -> Persistent {
    Persistent::List(entries.into_iter().collect())
}

fn int(value: i32) -> Persistent {
    Persistent::Int(value)
}

fn boolean(value: bool) -> Persistent {
    Persistent::Bool(value)
}

fn string(value: &str) -> Persistent {
    Persistent::String(value.into())
}

trait TransposeOption<T> {
    fn transpose_option(self) -> Option<Option<T>>;
}

impl<T> TransposeOption<T> for Option<Option<T>> {
    fn transpose_option(self) -> Option<Option<T>> {
        match self {
            Some(value) => value.map(Some),
            None => Some(None),
        }
    }
}
