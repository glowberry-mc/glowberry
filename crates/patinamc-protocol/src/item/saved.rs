//! Item stacks as vanilla saves them: `{id, count, components}`, the NBT that
//! player files, containers and chunks hold.
//!
//! Writing reuses the persistent form that component hashes are built from.
//! Reading turns each saved component into a protocol value where PatinaMC
//! knows how, and only keeps that value if writing it gives back exactly the
//! saved NBT. Anything else stays in the patch as saved NBT, so an item read
//! and written again loses nothing, though clients don't see what was kept.

use patinamc_data::{ItemId, StaticRegistry, SyncedRegistry};

use super::{
    BlockStateProperty, Component, ComponentPatch, ComponentType, ComponentValue, CompoundData,
    Enchantment, EntityData, ItemStack,
    persistent::{DYE_COLOURS, component_value, transient},
    registry_entries,
};
use crate::{
    DecodeError,
    nbt::{Compound, Tag},
};

impl ItemStack {
    pub fn to_nbt(&self, mut skipped: impl FnMut(ComponentType)) -> Option<Compound> {
        if self.is_empty() {
            return None;
        }
        let id = registry_entries("minecraft:item")?[usize::from(self.item.0)];
        let mut nbt = Compound::new().with("id", id).with("count", self.count);
        let Some(patch) = &self.patch else {
            return Some(nbt);
        };
        let mut components = Compound::new();
        for (ty, value) in patch.added() {
            if transient(ty.name()) {
                continue;
            }
            match component_value(*ty, value).and_then(|value| value.to_nbt()) {
                Some(tag) => {
                    components.insert(ty.name(), tag);
                }
                None => skipped(*ty),
            }
        }
        for ty in patch.removed() {
            if !transient(ty.name()) {
                components.insert(format!("!{}", ty.name()), Compound::new());
            }
        }
        for (key, tag) in patch.kept().iter() {
            components.insert(key, tag.clone());
        }
        if !components.is_empty() {
            nbt.insert("components", components);
        }
        Some(nbt)
    }

    /// Reads a stack vanilla saved. Fails where vanilla would drop the
    /// stack: an unknown item, air, or a count outside 1 to 99.
    pub fn from_nbt(nbt: &Compound) -> Result<Self, DecodeError> {
        let invalid = DecodeError::Invalid;
        let name = nbt.str("id").ok_or(invalid("saved item has no id"))?;
        let item = StaticRegistry::get("minecraft:item")
            .and_then(|items| items.id_of(name))
            .filter(|&id| id != 0)
            .ok_or(invalid("saved item has an unknown id"))?;
        let count = match nbt.get("count") {
            None => 1,
            Some(Tag::Int(count)) if (1..=99).contains(count) => *count,
            Some(_) => return Err(invalid("saved item count is not an int from 1 to 99")),
        };
        let patch = match nbt.get("components") {
            None => None,
            Some(Tag::Compound(components)) => read_components(components)?,
            Some(_) => return Err(invalid("saved item components are not a compound")),
        };
        Ok(Self::new(ItemId(item as u16), count, patch))
    }
}

fn read_components(
    saved: &Compound,
) -> Result<Option<std::sync::Arc<ComponentPatch>>, DecodeError> {
    let mut changes = Vec::new();
    let mut kept = Compound::new();
    for (key, tag) in saved.iter() {
        let change = match key.strip_prefix('!') {
            Some(name) => ComponentType::from_name(name)
                .filter(|_| tag.as_compound().is_some_and(Compound::is_empty))
                .map(|ty| (ty, None)),
            None => ComponentType::from_name(key).and_then(|ty| {
                let value = component(ty, tag)?;
                let written = component_value(ty, &value)?.to_nbt()?;
                (written == *tag && ty.check(&value).is_ok()).then_some((ty, Some(value)))
            }),
        };
        match change {
            Some(change) => changes.push(change),
            None => {
                kept.insert(key, tag.clone());
            }
        }
    }
    ComponentPatch::from_changes_keeping(changes, kept)
}

/// A saved component as a protocol value, for the components PatinaMC
/// understands. The caller checks the result against the saved NBT.
fn component(ty: ComponentType, tag: &Tag) -> Option<Component> {
    let name = ty.name().strip_prefix("minecraft:")?;
    Some(match name {
        "max_stack_size" | "max_damage" | "repair_cost" | "damage" => {
            Component::Integer(tag.as_int()?)
        }
        "villager_food" => {
            Component::Other(ComponentValue::VarInt(tag.as_compound()?.int("nutrition")?))
        }
        "custom_name" | "item_name" => Component::Text(tag.clone()),
        "lock" | "container_loot" => Component::Other(ComponentValue::Nbt(tag.clone())),
        "lore" => Component::Lore(tag.as_list()?.into()),
        "enchantments" | "stored_enchantments" => Component::Enchantments(
            tag.as_compound()?
                .iter()
                .map(|(id, level)| {
                    Some(Enchantment {
                        id: registry_id("minecraft:enchantment", id)?,
                        level: u8::try_from(level.as_int()?).ok()?,
                    })
                })
                .collect::<Option<_>>()?,
        ),
        "custom_data" | "bucket_entity_data" => {
            Component::CustomData(CompoundData::new(tag.as_compound()?.clone()))
        }
        "entity_data" | "block_entity_data" => {
            let registry = if name == "entity_data" {
                "minecraft:entity_type"
            } else {
                "minecraft:block_entity_type"
            };
            let mut data = tag.as_compound()?.clone();
            let kind = registry_id(registry, data.remove("id")?.as_str()?)?;
            Component::EntityData(EntityData {
                kind,
                data: CompoundData::new(data),
            })
        }
        "container" => {
            let mut slots: Vec<Option<ItemStack>> = Vec::new();
            for entry in tag.as_list()? {
                let entry = entry.as_compound()?;
                let slot = usize::try_from(entry.int("slot")?).ok()?;
                let stack = ItemStack::from_nbt(entry.compound("item")?).ok()?;
                if slot >= 256 {
                    return None;
                }
                if slots.len() <= slot {
                    slots.resize(slot + 1, None);
                }
                slots[slot] = Some(stack);
            }
            Component::Container(slots.into())
        }
        "block_state" => Component::BlockState(
            tag.as_compound()?
                .iter()
                .map(|(name, value)| {
                    Some(BlockStateProperty {
                        name: name.into(),
                        value: value.as_str()?.into(),
                    })
                })
                .collect::<Option<_>>()?,
        ),
        "unbreakable" | "glider" | "waxed" => Component::Other(ComponentValue::Unit),
        "enchantment_glint_override" => Component::Other(ComponentValue::Bool(tag.as_bool()?)),
        "item_model" | "tooltip_style" => {
            Component::Other(ComponentValue::String(tag.as_str()?.into()))
        }
        "dyed_color" => Component::Other(ComponentValue::Int(tag.as_int()?)),
        "map_id" => Component::Other(ComponentValue::VarInt(tag.as_int()?)),
        "banner_patterns" => Component::Other(banner_patterns(tag.as_list()?)?),
        "potion_contents" => Component::Other(potion(tag.as_compound()?)?),
        "potion_duration_scale" => {
            Component::Other(ComponentValue::Float(tag.as_float()?.to_bits()))
        }
        "rarity" => {
            let rarity = ["common", "uncommon", "rare", "epic"]
                .iter()
                .position(|rarity| Some(*rarity) == tag.as_str())?;
            Component::Other(ComponentValue::VarInt(rarity as i32))
        }
        _ => return None,
    })
}

fn banner_patterns(layers: &[Tag]) -> Option<ComponentValue> {
    use ComponentValue as V;
    Some(V::List(
        layers
            .iter()
            .map(|layer| {
                let layer = layer.as_compound()?;
                let colour = DYE_COLOURS
                    .iter()
                    .position(|&colour| Some(colour) == layer.str("color"))?;
                let pattern = layer.get("pattern")?;
                let pattern = if let Some(name) = pattern.as_str() {
                    V::VarInt(registry_id("minecraft:banner_pattern", name)? + 1)
                } else {
                    let direct = pattern.as_compound()?;
                    V::Record(
                        [
                            V::VarInt(0),
                            V::Record(
                                [
                                    V::String(direct.str("asset_id")?.into()),
                                    V::String(direct.str("translation_key")?.into()),
                                ]
                                .into(),
                            ),
                        ]
                        .into(),
                    )
                };
                Some(V::Record([pattern, V::VarInt(colour as i32)].into()))
            })
            .collect::<Option<_>>()?,
    ))
}

fn potion(saved: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    let potion = if let Some(name) = saved.get("potion") {
        Some(Box::new(V::VarInt(registry_id(
            "minecraft:potion",
            name.as_str()?,
        )?)))
    } else {
        None
    };
    let colour = saved
        .int("custom_color")
        .map(|colour| Box::new(V::Int(colour)));
    let effects = saved
        .list("custom_effects")
        .unwrap_or_default()
        .iter()
        .map(|effect| {
            let saved = effect.as_compound()?;
            let id = registry_id("minecraft:mob_effect", saved.str("id")?)?;
            Some(V::Record([V::VarInt(id), effect_details(saved, 0)?].into()))
        })
        .collect::<Option<_>>()?;
    let name = saved
        .str("custom_name")
        .map(|name| Box::new(V::String(name.into())));
    Some(V::Record(
        [
            V::Optional(potion),
            V::Optional(colour),
            V::List(effects),
            V::Optional(name),
        ]
        .into(),
    ))
}

fn effect_details(saved: &Compound, depth: u8) -> Option<ComponentValue> {
    use ComponentValue as V;
    if depth == 16 {
        return None;
    }
    let particles = saved.bool("show_particles").unwrap_or(true);
    let hidden = if let Some(saved) = saved.compound("hidden_effect") {
        Some(Box::new(effect_details(saved, depth + 1)?))
    } else {
        None
    };
    Some(V::Record(
        [
            V::VarInt(i32::from(saved.byte("amplifier").unwrap_or(0) as u8)),
            V::VarInt(saved.int("duration").unwrap_or(0)),
            V::Bool(saved.bool("ambient").unwrap_or(false)),
            V::Bool(particles),
            V::Bool(saved.bool("show_icon").unwrap_or(particles)),
            V::Optional(hidden),
        ]
        .into(),
    ))
}

fn registry_id(registry: &str, name: &str) -> Option<i32> {
    let id = SyncedRegistry::get(registry)
        .map(|r| r.id_of(name))
        .or_else(|| StaticRegistry::get(registry).map(|r| r.id_of(name)))??;
    i32::try_from(id).ok()
}
