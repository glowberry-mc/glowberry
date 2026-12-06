
mod records;

use super::super::{
    Component, ComponentType, ComponentValue as Value, ItemStack, registry_entries,
};
use crate::nbt::{Compound, Tag};

pub(in crate::item) fn component_hash(ty: ComponentType, component: &Component) -> Option<u32> {
    Some(match component {
        Component::Integer(value) => int(*value),
        Component::Text(text) => text_hash(text)?,
        Component::Lore(lines) => list(lines.iter().map(text_hash).collect::<Option<Vec<_>>>()?),
        Component::Enchantments(enchantments) => map(enchantments
            .iter()
            .map(|value| {
                Some((
                    registry("minecraft:enchantment", value.id)?,
                    int(i32::from(value.level)),
                ))
            })
            .collect::<Option<Vec<_>>>()?),
        Component::CustomData(data) => nbt_map(data.as_compound()),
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
                .map(|(key, tag)| (string(key), nbt_hash(tag)))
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
        Component::Other(value) => generic_hash(ty.name().strip_prefix("minecraft:")?, value)?,
    })
}

fn stack_template(stack: &ItemStack) -> Option<u32> {
    if stack.is_empty() || !(1..=99).contains(&stack.count()) {
        return None;
    }
    let patch = stack
        .patch()
        .map(|patch| {
            let mut entries = Vec::new();
            for (ty, value) in patch.added() {
                if !transient(ty.name()) {
                    entries.push((string(ty.name()), component_hash(*ty, value)?));
                }
            }
            for ty in patch.removed() {
                // Removals use the persistent Unit codec.
                if !transient(ty.name()) {
                    entries.push((string(&format!("!{}", ty.name())), map([])));
                }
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

fn transient(name: &str) -> bool {
    matches!(
        name,
        "minecraft:creative_slot_lock"
            | "minecraft:additional_trade_cost"
            | "minecraft:map_post_processing"
    )
}

fn generic_hash(name: &str, value: &Value) -> Option<u32> {
    Some(match (name, value) {
        ("unbreakable" | "glider" | "waxed", Value::Unit) => map([]),
        ("intangible_projectile", Value::Nbt(Tag::Compound(_))) => map([]),
        ("minimum_attack_charge" | "potion_duration_scale", Value::Float(bits)) => {
            scalar(10, &bits.to_le_bytes())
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
            ])
        }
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
        _ => return records::hash_component(name, value),
    })
}

fn template_value(value: &Value) -> Option<u32> {
    let Value::Stack(stack) = value else {
        return None;
    };
    stack_template(stack)
}

fn attribute(value: &Value) -> Option<u32> {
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
                ("value", Some(text_hash(text)?)),
            ]))
        }
        _ => return None,
    };
    Some(fields([
        ("type", Some(registry("minecraft:attribute", *attribute)?)),
        ("id", Some(identifier(id))),
        ("amount", Some(scalar(11, &amount.to_le_bytes()))),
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
                ("description", Some(text_hash(text)?)),
                ("decal", decal),
            ]))
        }
        _ => None,
    }
}

fn potion(values: &[Value]) -> Option<u32> {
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

fn effect(value: &Value) -> Option<u32> {
    let Value::Record(values) = value else {
        return None;
    };
    let [Value::VarInt(id), Value::Record(details)] = values.as_ref() else {
        return None;
    };
    effect_details(details, Some(registry("minecraft:mob_effect", *id)?))
}

fn effect_details(values: &[Value], id: Option<u32>) -> Option<u32> {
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
                Some(scalar(6, &[u8::try_from(*amplifier).ok()?]))
            },
        ),
        ("duration", (*duration != 0).then(|| int(*duration))),
        ("ambient", ambient.then(|| boolean(true))),
        ("show_particles", (!particles).then(|| boolean(false))),
        ("show_icon", Some(boolean(*icon))),
        ("hidden_effect", hidden),
    ]))
}

fn written_book(values: &[Value]) -> Option<u32> {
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
                        text_hash(text)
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

fn filterable(value: &Value, hash: impl Fn(&Value) -> Option<u32>) -> Option<u32> {
    let Value::Record(values) = value else {
        return None;
    };
    let [raw, Value::Optional(filtered)] = values.as_ref() else {
        return None;
    };
    let raw = hash(raw)?;
    if let Some(filtered) = filtered {
        Some(fields([
            ("raw", Some(raw)),
            ("filtered", Some(hash(filtered)?)),
        ]))
    } else {
        Some(fields([("raw", Some(raw))]))
    }
}

fn value_string(value: &Value) -> Option<u32> {
    let Value::String(text) = value else {
        return None;
    };
    Some(string(text))
}

fn value_int(value: &Value) -> Option<u32> {
    match value {
        Value::Int(value) | Value::VarInt(value) => Some(int(*value)),
        _ => None,
    }
}

fn text_hash(tag: &Tag) -> Option<u32> {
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
                    | "block" | "entity" | "color" | "insertion" => string(value.as_str()?),
                    "font" | "storage" => identifier(value.as_str()?),
                    "shadow_color" => int(value.as_int()?),
                    "bold" | "italic" | "underlined" | "strikethrough" | "obfuscated"
                    | "interpret" => boolean(value.as_bool()?),
                    "extra" => list(
                        value
                            .as_list()?
                            .iter()
                            .map(text_hash)
                            .collect::<Option<Vec<_>>>()?,
                    ),
                    "with" => list(
                        value
                            .as_list()?
                            .iter()
                            .map(|value| match value {
                                Tag::String(_) | Tag::Compound(_) => text_hash(value),
                                Tag::Short(_)
                                | Tag::Int(_)
                                | Tag::Long(_)
                                | Tag::Float(_)
                                | Tag::Double(_) => Some(nbt_hash(value)),
                                _ => None,
                            })
                            .collect::<Option<Vec<_>>>()?,
                    ),
                    "separator" => text_hash(value)?,
                    _ => return None,
                };
                entries.push((string(key), hash));
            }
            Some(map(entries))
        }
        _ => None,
    }
}

fn nbt_hash(tag: &Tag) -> u32 {
    match tag {
        Tag::Byte(value) => scalar(6, &value.to_le_bytes()),
        Tag::Short(value) => scalar(7, &value.to_le_bytes()),
        Tag::Int(value) => int(*value),
        Tag::Long(value) => scalar(9, &value.to_le_bytes()),
        Tag::Float(value) => scalar(10, &value.to_bits().to_le_bytes()),
        Tag::Double(value) => scalar(11, &value.to_bits().to_le_bytes()),
        Tag::String(value) => string(value),
        Tag::List(values) => list(values.iter().map(nbt_hash)),
        Tag::Compound(fields) => nbt_map(fields),
        Tag::ByteArray(values) => delimited(14, values.iter().map(|value| value.to_le_bytes())),
        Tag::IntArray(values) => delimited(16, values.iter().map(|value| value.to_le_bytes())),
        Tag::LongArray(values) => delimited(18, values.iter().map(|value| value.to_le_bytes())),
    }
}

fn nbt_map(compound: &Compound) -> u32 {
    map(compound
        .iter()
        .map(|(key, value)| (string(key), nbt_hash(value))))
}

fn enumeration(id: i32, names: &[&str]) -> Option<u32> {
    Some(string(names.get(id as usize)?))
}

fn registry(name: &str, id: i32) -> Option<u32> {
    Some(string(registry_entries(name)?.get(id as usize)?))
}

fn identifier(id: &str) -> u32 {
    if id.contains(':') {
        string(id)
    } else {
        string(&format!("minecraft:{id}"))
    }
}

fn fields<const N: usize>(entries: [(&str, Option<u32>); N]) -> u32 {
    map(entries
        .into_iter()
        .filter_map(|(name, value)| Some((string(name), value?))))
}

fn map(entries: impl IntoIterator<Item = (u32, u32)>) -> u32 {
    let mut entries: Vec<_> = entries.into_iter().collect();
    entries.sort_unstable();
    delimited(
        2,
        entries
            .into_iter()
            .flat_map(|(key, value)| [key.to_le_bytes(), value.to_le_bytes()]),
    )
}

fn list(entries: impl IntoIterator<Item = u32>) -> u32 {
    delimited(4, entries.into_iter().map(u32::to_le_bytes))
}

fn int(value: i32) -> u32 {
    scalar(8, &value.to_le_bytes())
}

fn boolean(value: bool) -> u32 {
    scalar(13, &[u8::from(value)])
}

fn string(value: &str) -> u32 {
    let mut crc = Crc32c::new(12);
    crc.write(&(value.encode_utf16().count() as u32).to_le_bytes());
    for unit in value.encode_utf16() {
        crc.write(&unit.to_le_bytes());
    }
    crc.finish()
}

fn scalar(kind: u8, value: &[u8]) -> u32 {
    let mut crc = Crc32c::new(kind);
    crc.write(value);
    crc.finish()
}

fn delimited<const N: usize>(kind: u8, values: impl IntoIterator<Item = [u8; N]>) -> u32 {
    let mut crc = Crc32c::new(kind);
    for value in values {
        crc.write(&value);
    }
    crc.write(&[kind + 1]);
    crc.finish()
}

struct Crc32c(u32);

impl Crc32c {
    fn new(kind: u8) -> Self {
        let mut crc = Self(!0);
        crc.write(&[kind]);
        crc
    }

    fn write(&mut self, input: &[u8]) {
        const TABLE: [u32; 256] = {
            let mut table = [0; 256];
            let mut i = 0;
            while i < 256 {
                let mut value = i as u32;
                let mut bit = 0;
                while bit < 8 {
                    value = (value >> 1) ^ (0x82f6_3b78 * (value & 1));
                    bit += 1;
                }
                table[i] = value;
                i += 1;
            }
            table
        };
        for byte in input {
            self.0 = TABLE[usize::from(*byte ^ self.0 as u8)] ^ (self.0 >> 8);
        }
    }

    fn finish(self) -> u32 {
        !self.0
    }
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
