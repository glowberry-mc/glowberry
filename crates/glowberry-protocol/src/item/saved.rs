//! Item stacks as vanilla saves them: `{id, count, components}`, the NBT that
//! player files, containers and chunks hold.
//!
//! Writing reuses the persistent form that component hashes are built from.
//! Reading turns each saved component into a protocol value where Glowberry
//! knows how, and only keeps that value if writing it gives back exactly the
//! saved NBT. Anything else stays in the patch as saved NBT, so an item read
//! and written again loses nothing, though clients don't see what was kept.

use glowberry_data::{ItemId, StaticRegistry, SyncedRegistry};

use super::{
    BlockStateProperty, Component, ComponentPatch, ComponentType, ComponentValue, CompoundData,
    Enchantment, EntityData, ItemStack,
    persistent::{
        EQUIPMENT_SLOTS, FISH_PATTERNS, USE_ANIMATIONS, animal_values, component_value, transient,
    },
    registry_entries,
};
use crate::{
    DecodeError,
    nbt::{Compound, Tag},
};

impl ComponentType {
    /// Reports the missing holder to commands. Saved stacks keep the original
    /// component until its pack is available again.
    pub fn missing_entry(self, tag: &Tag) -> Option<String> {
        let missing = |registry: &str, name: &str| {
            registry_id(registry, name).is_none().then(|| {
                let prefix = if name.contains(':') { "" } else { "minecraft:" };
                format!("Failed to get element {prefix}{name} from registry {registry}")
            })
        };
        match self.name() {
            "minecraft:trim" => {
                let trim = tag.as_compound()?;
                missing("minecraft:trim_material", trim.str("material")?)
                    .or_else(|| missing("minecraft:trim_pattern", trim.str("pattern")?))
            }
            "minecraft:banner_patterns" => tag.as_list()?.iter().find_map(|layer| {
                missing(
                    "minecraft:banner_pattern",
                    layer.as_compound()?.str("pattern")?,
                )
            }),
            "minecraft:enchantments" | "minecraft:stored_enchantments" => tag
                .as_compound()?
                .iter()
                .find_map(|(name, _)| missing("minecraft:enchantment", name)),
            _ => missing(self.entry_registry()?.0, tag.as_str()?),
        }
    }

    /// Newly generated components can omit default fields. Saved stacks instead
    /// keep the original spelling so a load and save round trip is lossless.
    pub fn canonical_nbt(self, tag: &Tag) -> Option<Tag> {
        self.encode_nbt(&self.decode_nbt(tag)?)
    }

    /// The saved form of a component, including named colours and variants.
    pub fn encode_nbt(self, value: &Component) -> Option<Tag> {
        component_value(self, value)?.to_nbt()
    }

    /// Decode a component from a report or command before canonicalisation.
    pub fn decode_nbt(self, tag: &Tag) -> Option<Component> {
        let value = component(self, tag)?;
        self.check(&value).ok()
    }
}

impl ComponentPatch {
    pub(super) fn cache_block_predicates(&mut self) {
        for &(ty, ref value) in &self.added {
            if matches!(ty.name(), "minecraft:can_break" | "minecraft:can_place_on")
                && let Some(tag) = component_value(ty, value).and_then(|v| v.to_nbt())
            {
                self.block_predicates
                    .get_or_insert_with(Default::default)
                    .insert(ty.name(), tag);
            }
        }
    }

    /// Borrow the saved predicate without serialising it on every click.
    pub fn block_predicates(&self, key: &str) -> Option<&Tag> {
        self.kept
            .get(key)
            .or_else(|| self.block_predicates.as_ref()?.get(key))
    }
}

impl ItemStack {
    /// The stack in saved NBT form, or `None` for an
    /// empty stack. A component that has no saved form is left out and
    /// passed to `skipped`.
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

    /// Unresolved components stay opaque. An invalid effect list makes the
    /// stack unreadable, just like an unknown item or air.
    pub fn from_nbt(nbt: &Compound) -> Result<Self, DecodeError> {
        let invalid = DecodeError::Invalid;
        let name = nbt.str("id").ok_or(invalid("saved item has no id"))?;
        let item = StaticRegistry::get("minecraft:item")
            .and_then(|items| match name.contains(':') {
                true => items.id_of(name),
                false => items.id_of(&format!("minecraft:{name}")),
            })
            .filter(|&id| id != 0)
            .ok_or(invalid("saved item has an unknown id"))?;
        // Vanilla takes any other count for one.
        let count = nbt.int("count").filter(|count| (1..=99).contains(count));
        let count = count.unwrap_or(1);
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
                // A malformed list cannot become valid on a registry reload.
                let effects = match key.strip_prefix("minecraft:").unwrap_or(key) {
                    "death_protection" => Some("death_effects"),
                    "consumable" => Some("on_consume_effects"),
                    _ => None,
                };
                if let Some(effects) = effects
                    && let Some(field) = tag.as_compound().and_then(|data| data.get(effects))
                    && field.as_list().is_none()
                {
                    return Err(DecodeError::Invalid("expected an item effect list"));
                }
                kept.insert(key, tag.clone());
            }
        }
    }
    ComponentPatch::from_changes_keeping(changes, kept)
}

/// A saved component as a protocol value, for the components Glowberry
/// understands. The caller checks the result against the saved NBT.
fn component(ty: ComponentType, tag: &Tag) -> Option<Component> {
    let name = ty.name().strip_prefix("minecraft:")?;
    Some(match name {
        "max_stack_size" | "max_damage" | "repair_cost" | "damage" => {
            Component::Integer(tag.as_int()?)
        }
        "can_break" | "can_place_on" => {
            let entries = tag.as_list().unwrap_or_else(|| std::slice::from_ref(tag));
            Component::Other(ComponentValue::List(
                entries.iter().map(block_predicate).collect::<Option<_>>()?,
            ))
        }
        "break_sound" => Component::Other(sound(tag)?),
        "tool" => {
            use ComponentValue as V;
            let data = tag.as_compound()?;
            let rules = data
                .list("rules")?
                .iter()
                .map(|entry| {
                    let rule = entry.as_compound()?;
                    Some(V::Record(
                        [
                            registry_selection(rule.get("blocks")?, "minecraft:block")?,
                            optional(rule, "speed", |v| Some(V::Float(v.as_float()?.to_bits())))?,
                            optional(rule, "correct_for_drops", |v| Some(V::Bool(v.as_bool()?)))?,
                        ]
                        .into(),
                    ))
                })
                .collect::<Option<_>>()?;
            Component::Other(V::Record(
                [
                    V::List(rules),
                    V::Float(data.float("default_mining_speed").unwrap_or(1.).to_bits()),
                    V::VarInt(data.int("damage_per_block").unwrap_or(1)),
                    V::Bool(data.bool("can_destroy_blocks_in_creative").unwrap_or(true)),
                ]
                .into(),
            ))
        }
        "attack_range" | "piercing_weapon" | "kinetic_weapon" => {
            Component::Other(weapon(name, tag.as_compound()?)?)
        }
        "blocks_attacks" => Component::Other(blocks_attacks(tag.as_compound()?)?),
        "enchantable" => Component::Other(ComponentValue::VarInt(tag.as_compound()?.int("value")?)),
        "mob_visibility" => {
            use ComponentValue as V;
            let data = tag.as_compound()?;
            let targets =
                registry_selection(data.get("targeting_entity_types")?, "minecraft:entity_type")?;
            let scale = data.float("visibility")?;
            Component::Other(V::Record([targets, V::Float(scale.to_bits())].into()))
        }
        "repairable" => Component::Other(registry_selection(
            tag.as_compound()?.get("items")?,
            "minecraft:item",
        )?),
        "damage_resistant" => Component::Other(registry_selection(
            tag.as_compound()?.get("types")?,
            "minecraft:damage_type",
        )?),
        "weapon" => {
            let data = tag.as_compound()?;
            Component::Other(ComponentValue::Record(
                [
                    ComponentValue::VarInt(data.int("item_damage_per_attack").unwrap_or(1)),
                    ComponentValue::Float(
                        data.float("disable_blocking_for_seconds")
                            .unwrap_or_default()
                            .to_bits(),
                    ),
                ]
                .into(),
            ))
        }
        "use_effects" => {
            let data = tag.as_compound()?;
            Component::Other(ComponentValue::Record(
                [
                    ComponentValue::Bool(data.bool("can_sprint").unwrap_or(false)),
                    ComponentValue::Bool(data.bool("interact_vibrations").unwrap_or(true)),
                    ComponentValue::Float(data.float("speed_multiplier").unwrap_or(0.2).to_bits()),
                ]
                .into(),
            ))
        }
        "custom_model_data" => {
            use ComponentValue as V;
            let data = tag.as_compound()?;
            let list = |name, read: fn(&Tag) -> Option<V>| {
                Some(V::List(
                    data.list(name)
                        .unwrap_or_default()
                        .iter()
                        .map(read)
                        .collect::<Option<_>>()?,
                ))
            };
            Component::Other(V::Record(
                [
                    list("floats", |t| Some(V::Float(t.as_float()?.to_bits())))?,
                    list("flags", |t| t.as_bool().map(V::Bool))?,
                    list("strings", string)?,
                    list("colors", |t| t.as_int().map(V::Int))?,
                ]
                .into(),
            ))
        }
        "attribute_modifiers" => Component::Other(ComponentValue::List(
            tag.as_list()?
                .iter()
                .map(attribute)
                .collect::<Option<_>>()?,
        )),
        "brewing_fuel" => {
            use ComponentValue as V;
            let fuel = tag.as_compound()?;
            let uses = match fuel.get("uses")? {
                Tag::Int(n) => [V::Bool(true), V::Int(*n)],
                tag => [V::Bool(false), V::String(tag.as_str()?.into())],
            };
            let speed = match fuel.get("speed_multiplier")? {
                Tag::Float(n) => [V::Bool(true), V::Float(n.to_bits())],
                tag => [V::Bool(false), V::String(tag.as_str()?.into())],
            };
            Component::Other(V::Record(
                [V::Record(uses.into()), V::Record(speed.into())].into(),
            ))
        }
        "compostable" => {
            use ComponentValue::{Bool, Int, Record, String};
            let layers = tag.as_compound()?.get("layers")?;
            let value = match layers {
                Tag::Int(n) => [Bool(true), Int(*n)],
                _ => [Bool(false), String(layers.as_str()?.into())],
            };
            Component::Other(Record(value.into()))
        }
        "villager_food" => {
            Component::Other(ComponentValue::VarInt(tag.as_compound()?.int("nutrition")?))
        }
        "writable_book_content" | "written_book_content" => {
            use ComponentValue as V;
            let data = tag.as_compound()?;
            let written = name == "written_book_content";
            let pages = data
                .list("pages")
                .unwrap_or_default()
                .iter()
                .map(|page| filterable(page, written))
                .collect::<Option<Box<[_]>>>()?;
            Component::Other(if written {
                V::Record(
                    [
                        filterable(data.get("title")?, false)?,
                        string(data.get("author")?)?,
                        V::VarInt(data.int("generation").unwrap_or(0)),
                        V::List(pages),
                        V::Bool(data.bool("resolved").unwrap_or(false)),
                    ]
                    .into(),
                )
            } else {
                V::List(pages)
            })
        }
        "sign_text_front" | "sign_text_back" => {
            use ComponentValue as V;
            let face = tag.as_compound()?;
            let lines = |value: &Tag| {
                let lines = value.as_list()?;
                (lines.len() == 4).then(|| V::Record(lines.iter().cloned().map(V::Nbt).collect()))
            };
            Component::Other(V::Record(
                [
                    lines(face.get("messages")?)?,
                    optional(face, "filtered_messages", lines)?,
                    V::VarInt(super::dye_id(face.str("color").unwrap_or("black"))?),
                    V::Bool(face.bool("has_glowing_text").unwrap_or(false)),
                ]
                .into(),
            ))
        }
        "custom_name" | "item_name" => Component::Text(tag.clone()),
        "recipes"
        | "debug_stick_state"
        | "intangible_projectile"
        | "lock"
        | "container_loot"
        | "map_decorations" => Component::Other(ComponentValue::Nbt(tag.clone())),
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
        "bees" => Component::Other(ComponentValue::List(
            tag.as_list()?
                .iter()
                .map(|bee| {
                    use ComponentValue as V;
                    let bee = bee.as_compound()?;
                    let mut data = bee.compound("entity_data")?.clone();
                    let kind = registry_id("minecraft:entity_type", data.remove("id")?.as_str()?)?;
                    Some(V::Record(
                        [
                            V::VarInt(kind),
                            V::Nbt(Tag::compound(data)),
                            V::VarInt(bee.int("ticks_in_hive")?),
                            V::VarInt(bee.int("min_ticks_in_hive")?),
                        ]
                        .into(),
                    ))
                })
                .collect::<Option<_>>()?,
        )),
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
        "profile" => Component::Other(profile(tag.as_compound()?)?),
        "item_model" | "tooltip_style" | "note_block_sound" => {
            Component::Other(ComponentValue::String(tag.as_str()?.into()))
        }
        "dyed_color" => Component::Other(ComponentValue::Int(tag.as_int()?)),
        "lodestone_tracker" => {
            use ComponentValue as V;
            let data = tag.as_compound()?;
            let target = if let Some(target) = data.compound("target") {
                let &[x, y, z] = target.int_array("pos")? else {
                    return None;
                };
                let pos = crate::packets::block::BlockPos::new(x, y, z);
                Some(Box::new(V::Record(Box::new([
                    V::String(target.str("dimension")?.into()),
                    V::Long(pos.packed()),
                ]))))
            } else {
                None
            };
            Component::Other(V::Record(Box::new([
                V::Optional(target),
                V::Bool(data.byte("tracked").unwrap_or(1) != 0),
            ])))
        }
        "ominous_bottle_amplifier" => {
            let level = tag.as_int()?;
            if !(0..=4).contains(&level) {
                return None;
            }
            Component::Other(ComponentValue::VarInt(level))
        }
        "use_remainder" => Component::Other(template(tag)?),
        "use_cooldown" => {
            use ComponentValue as V;
            let cooldown = tag.as_compound()?;
            Component::Other(V::Record(
                [
                    V::Float(cooldown.float("seconds")?.to_bits()),
                    optional(cooldown, "cooldown_group", string)?,
                ]
                .into(),
            ))
        }
        "food" => {
            use ComponentValue as V;
            let food = tag.as_compound()?;
            Component::Other(V::Record(
                [
                    V::VarInt(food.int("nutrition")?),
                    V::Float(food.float("saturation")?.to_bits()),
                    V::Bool(food.bool("can_always_eat").unwrap_or(false)),
                ]
                .into(),
            ))
        }
        "map_id" => Component::Other(ComponentValue::VarInt(tag.as_int()?)),
        "trim" => {
            let trim = tag.as_compound()?;
            let material = registry_id("minecraft:trim_material", trim.str("material")?)?;
            let pattern = registry_id("minecraft:trim_pattern", trim.str("pattern")?)?;
            Component::Other(ComponentValue::Record(
                [
                    ComponentValue::VarInt(material + 1),
                    ComponentValue::VarInt(pattern + 1),
                ]
                .into(),
            ))
        }
        "provides_banner_patterns" => {
            Component::Other(registry_selection(tag, "minecraft:banner_pattern")?)
        }
        "rabbit/variant" if tag.as_str() == Some("evil") => {
            Component::Other(ComponentValue::VarInt(99))
        }
        "tropical_fish/pattern" => {
            let name = tag.as_str()?;
            let (shape, pattern) =
                FISH_PATTERNS
                    .iter()
                    .enumerate()
                    .find_map(|(shape, names)| {
                        Some((shape, names.iter().position(|&value| name == value)?))
                    })?;
            Component::Other(ComponentValue::VarInt((pattern << 8 | shape) as i32))
        }
        "dye"
        | "base_color"
        | "tropical_fish/base_color"
        | "tropical_fish/pattern_color"
        | "cat/collar"
        | "wolf/collar"
        | "sheep/color"
        | "shulker/color"
        | "cushion/color" => {
            Component::Other(ComponentValue::VarInt(super::dye_id(tag.as_str()?)?))
        }
        "charged_projectiles" | "bundle_contents" => Component::Other(ComponentValue::List(
            tag.as_list()?.iter().map(template).collect::<Option<_>>()?,
        )),
        "pot_decorations" => {
            let pot = tag.as_compound()?;
            Component::Other(ComponentValue::Record(
                ["back", "left", "right", "front"]
                    .into_iter()
                    .map(|side| optional(pot, side, template))
                    .collect::<Option<_>>()?,
            ))
        }
        "firework_explosion" => Component::Other(explosion(tag)?),
        "fireworks" => {
            use ComponentValue as V;
            let rocket = tag.as_compound()?;
            let effects = rocket
                .list("explosions")
                .unwrap_or_default()
                .iter()
                .map(explosion)
                .collect::<Option<_>>()?;
            Component::Other(V::Record(
                [
                    V::VarInt(i32::from(
                        rocket.byte("flight_duration").unwrap_or_default() as u8,
                    )),
                    V::List(effects),
                ]
                .into(),
            ))
        }
        "suspicious_stew_effects" => {
            use ComponentValue as V;
            let effects = tag
                .as_list()?
                .iter()
                .map(|entry| {
                    let effect = entry.as_compound()?;
                    Some(V::Record(
                        [
                            V::VarInt(registry_id("minecraft:mob_effect", effect.str("id")?)?),
                            V::VarInt(effect.int("duration").unwrap_or(160)),
                        ]
                        .into(),
                    ))
                })
                .collect::<Option<_>>()?;
            Component::Other(V::List(effects))
        }
        "banner_patterns" => Component::Other(banner_patterns(tag.as_list()?)?),
        "potion_contents" => Component::Other(potion(tag.as_compound()?)?),
        "death_protection" => {
            Component::Other(consume_effects(tag.as_compound()?, "death_effects")?)
        }
        "consumable" => Component::Other(consumable(tag.as_compound()?)?),
        "equippable" => Component::Other(equippable(tag.as_compound()?)?),
        "tooltip_display" => Component::Other(tooltip(tag.as_compound()?)?),
        "dispense_behavior" => {
            Component::Other(ComponentValue::Nbt(super::dispense::canonical(tag)?))
        }
        "minimum_attack_charge" | "potion_duration_scale" => {
            Component::Other(ComponentValue::Float(tag.as_float()?.to_bits()))
        }
        "rarity" => {
            let rarity = ["common", "uncommon", "rare", "epic"]
                .iter()
                .position(|rarity| Some(*rarity) == tag.as_str())?;
            Component::Other(ComponentValue::VarInt(rarity as i32))
        }
        _ => {
            if let Some(values) = animal_values(name) {
                return Some(Component::Other(enum_value(tag.as_str()?, values)?));
            }
            let (registry, offset) = ty.entry_registry()?;
            let id = registry_id(registry, tag.as_str()?)?;
            Component::Other(ComponentValue::VarInt(id + offset))
        }
    })
}

fn template(tag: &Tag) -> Option<ComponentValue> {
    ItemStack::from_nbt(tag.as_compound()?)
        .ok()
        .map(ComponentValue::Stack)
}

fn explosion(tag: &Tag) -> Option<ComponentValue> {
    use ComponentValue as V;
    let saved = tag.as_compound()?;
    let colours = |key| {
        if let Some(values) = saved.get(key).and_then(Tag::as_int_array) {
            return Some(V::List(values.iter().copied().map(V::Int).collect()));
        }
        let values = saved
            .list(key)
            .unwrap_or_default()
            .iter()
            .map(|v| v.as_int().map(V::Int))
            .collect::<Option<_>>()?;
        Some(V::List(values))
    };
    Some(V::Record(
        [
            enum_value(
                saved.str("shape")?,
                &["small_ball", "large_ball", "star", "creeper", "burst"],
            )?,
            colours("colors")?,
            colours("fade_colors")?,
            V::Bool(saved.bool("has_trail").unwrap_or(false)),
            V::Bool(saved.bool("has_twinkle").unwrap_or(false)),
        ]
        .into(),
    ))
}

/// A player profile as an item or a mannequin sends it. Nothing is looked up.
pub(crate) fn profile(data: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    let name = optional(data, "name", string)?;
    let id = optional(data, "id", |tag| {
        let words: &[i32; 4] = tag.as_int_array()?.try_into().ok()?;
        Some(V::Uuid(uuid::Uuid::from_bytes(
            words.map(i32::to_be_bytes).as_flattened().try_into().ok()?,
        )))
    })?;
    let properties = V::List(
        data.list("properties")
            .unwrap_or_default()
            .iter()
            .map(|tag| {
                let property = tag.as_compound()?;
                Some(V::Record(
                    [
                        string(property.get("name")?)?,
                        string(property.get("value")?)?,
                        optional(property, "signature", string)?,
                    ]
                    .into(),
                ))
            })
            .collect::<Option<_>>()?,
    );
    let (full, fields) = match (name, id) {
        (V::Optional(Some(name)), V::Optional(Some(id))) => (true, [*id, *name, properties]),
        (name, id) => (false, [name, id, properties]),
    };
    Some(V::Record(
        [
            V::Record([V::Bool(full), V::Record(fields.into())].into()),
            optional(data, "texture", string)?,
            optional(data, "cape", string)?,
            optional(data, "elytra", string)?,
            optional(data, "model", |model| {
                Some(V::Bool(model.as_str()? == "slim"))
            })?,
        ]
        .into(),
    ))
}

/// Whether every layer of a banner names a pattern and a colour.
pub fn readable_patterns(layers: &[Tag]) -> bool {
    banner_patterns(layers).is_some()
}

fn banner_patterns(layers: &[Tag]) -> Option<ComponentValue> {
    use ComponentValue as V;
    Some(V::List(
        layers
            .iter()
            .map(|layer| {
                let layer = layer.as_compound()?;
                let colour = super::dye_id(layer.str("color")?)?;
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
                Some(V::Record([pattern, V::VarInt(colour)].into()))
            })
            .collect::<Option<_>>()?,
    ))
}

fn consumable(saved: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    Some(V::Record(
        [
            V::Float(
                saved
                    .get("consume_seconds")
                    .and_then(Tag::as_float)
                    .unwrap_or(1.6)
                    .to_bits(),
            ),
            enum_value(saved.str("animation").unwrap_or("eat"), USE_ANIMATIONS)?,
            optional(saved, "sound", sound)?,
            V::Bool(saved.bool("has_consume_particles").unwrap_or(true)),
            consume_effects(saved, "on_consume_effects")?,
        ]
        .into(),
    ))
}

fn equippable(saved: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    Some(V::Record(
        [
            enum_value(saved.str("slot")?, EQUIPMENT_SLOTS)?,
            optional(saved, "equip_sound", sound)?,
            optional(saved, "asset_id", string)?,
            optional(saved, "camera_overlay", string)?,
            optional(saved, "allowed_entities", |tag| {
                registry_selection(tag, "minecraft:entity_type")
            })?,
            V::Bool(saved.bool("dispensable").unwrap_or(true)),
            V::Bool(saved.bool("swappable").unwrap_or(true)),
            V::Bool(saved.bool("damage_on_hurt").unwrap_or(true)),
            V::Bool(saved.bool("equip_on_interact").unwrap_or(false)),
            V::Bool(saved.bool("can_be_sheared").unwrap_or(false)),
            optional(saved, "shearing_sound", sound)?,
        ]
        .into(),
    ))
}

fn tooltip(saved: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    let hidden = saved
        .list("hidden_components")
        .unwrap_or_default()
        .iter()
        .map(|tag| {
            Some(V::VarInt(registry_id(
                "minecraft:data_component_type",
                tag.as_str()?,
            )?))
        })
        .collect::<Option<_>>()?;
    Some(V::Record(
        [
            V::Bool(saved.bool("split_lines").unwrap_or(true)),
            V::Bool(saved.bool("hide_tooltip").unwrap_or(false)),
            V::List(hidden),
        ]
        .into(),
    ))
}

fn optional(
    saved: &Compound,
    field: &str,
    read: impl FnOnce(&Tag) -> Option<ComponentValue>,
) -> Option<ComponentValue> {
    Some(ComponentValue::Optional(match saved.get(field) {
        Some(tag) => Some(Box::new(read(tag)?)),
        None => None,
    }))
}

fn filterable(tag: &Tag, rich: bool) -> Option<ComponentValue> {
    let read = |value: &Tag| {
        if rich {
            Some(ComponentValue::Nbt(value.clone()))
        } else {
            string(value)
        }
    };
    // Text on its own is short for text with nothing filtered.
    let Some(data) = tag.as_compound().filter(|data| data.contains("raw")) else {
        let bare = [read(tag)?, ComponentValue::Optional(None)];
        return Some(ComponentValue::Record(bare.into()));
    };
    Some(ComponentValue::Record(
        [read(data.get("raw")?)?, optional(data, "filtered", read)?].into(),
    ))
}

fn string(tag: &Tag) -> Option<ComponentValue> {
    Some(ComponentValue::String(tag.as_str()?.into()))
}

fn enum_value(name: &str, values: &[&str]) -> Option<ComponentValue> {
    Some(ComponentValue::VarInt(
        values.iter().position(|&value| name == value)? as i32,
    ))
}

fn sound(tag: &Tag) -> Option<ComponentValue> {
    use ComponentValue as V;
    if let Some(name) = tag.as_str() {
        return Some(V::VarInt(registry_id("minecraft:sound_event", name)? + 1));
    }
    let value = tag.as_compound()?;
    let range = optional(value, "range", |tag| {
        Some(V::Float(tag.as_float()?.to_bits()))
    })?;
    Some(V::Record(
        [
            V::VarInt(0),
            V::Record([string(value.get("sound_id")?)?, range].into()),
        ]
        .into(),
    ))
}

fn registry_selection(tag: &Tag, registry: &str) -> Option<ComponentValue> {
    use ComponentValue as V;
    if let Some(value) = tag.as_str() {
        return Some(if let Some(tag) = value.strip_prefix('#') {
            V::RegistryTag(tag.into())
        } else {
            V::RegistryList([V::VarInt(registry_id(registry, value)?)].into())
        });
    }
    Some(V::RegistryList(
        tag.as_list()?
            .iter()
            .map(|tag| Some(V::VarInt(registry_id(registry, tag.as_str()?)?)))
            .collect::<Option<_>>()?,
    ))
}

fn weapon(name: &str, data: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    let float = |n: f32| V::Float(n.to_bits());
    let field = |key, default| float(data.float(key).unwrap_or(default));
    let condition = |tag: &Tag| {
        let rule = tag.as_compound()?;
        Some(V::Record(
            [
                V::VarInt(rule.int("max_duration_ticks")?),
                float(rule.float("min_speed").unwrap_or(0.)),
                float(rule.float("min_relative_speed").unwrap_or(0.)),
            ]
            .into(),
        ))
    };
    Some(V::Record(match name {
        "attack_range" => [
            field("min_reach", 0.),
            field("max_reach", 3.),
            field("min_creative_reach", 0.),
            field("max_creative_reach", 5.),
            field("hitbox_margin", 0.3),
            field("mob_factor", 1.),
        ]
        .into(),
        "piercing_weapon" => [
            V::Bool(data.bool("deals_knockback").unwrap_or(true)),
            V::Bool(data.bool("dismounts").unwrap_or(false)),
            optional(data, "sound", sound)?,
            optional(data, "hit_sound", sound)?,
        ]
        .into(),
        "kinetic_weapon" => [
            V::VarInt(data.int("contact_cooldown_ticks").unwrap_or(10)),
            V::VarInt(data.int("delay_ticks").unwrap_or(0)),
            optional(data, "dismount_conditions", condition)?,
            optional(data, "knockback_conditions", condition)?,
            optional(data, "damage_conditions", condition)?,
            field("forward_movement", 0.),
            match data.get("damage_multiplier") {
                Some(_) => float(data.float("damage_multiplier")?),
                None => float(1.),
            },
            optional(data, "sound", sound)?,
            optional(data, "hit_sound", sound)?,
        ]
        .into(),
        _ => return None,
    }))
}

fn blocks_attacks(data: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    let float = |n: f32| V::Float(n.to_bits());
    let types = |tag: &Tag| registry_selection(tag, "minecraft:damage_type");
    // An omitted list blocks all damage from the front. An empty list blocks none.
    let reductions = match data.get("damage_reductions") {
        None => [V::Record(
            [float(90.), V::Optional(None), float(0.), float(1.)].into(),
        )]
        .into(),
        Some(list) => list
            .as_list()?
            .iter()
            .map(|entry| {
                let rule = entry.as_compound()?;
                Some(V::Record(
                    [
                        float(rule.float("horizontal_blocking_angle").unwrap_or(90.)),
                        optional(rule, "type", types)?,
                        float(rule.float("base")?),
                        float(rule.float("factor")?),
                    ]
                    .into(),
                ))
            })
            .collect::<Option<_>>()?,
    };
    let wear = match data.get("item_damage") {
        None => [1., 0., 1.],
        Some(tag) => {
            let cost = tag.as_compound()?;
            [
                cost.float("threshold")?,
                cost.float("base")?,
                cost.float("factor")?,
            ]
        }
    };
    Some(V::Record(
        [
            float(data.float("block_delay_seconds").unwrap_or(0.)),
            float(data.float("disable_cooldown_scale").unwrap_or(1.)),
            V::List(reductions),
            V::Record(wear.map(float).into()),
            optional(data, "bypassed_by", types)?,
            optional(data, "block_sound", sound)?,
            optional(data, "disabled_sound", sound)?,
        ]
        .into(),
    ))
}

fn consume_effects(saved: &Compound, key: &str) -> Option<ComponentValue> {
    let effects = match saved.get(key) {
        None => &[][..],
        Some(tag) => tag.as_list()?,
    };
    Some(ComponentValue::List(
        effects
            .iter()
            .map(|effect| consume_effect(effect.as_compound()?))
            .collect::<Option<_>>()?,
    ))
}

fn consume_effect(saved: &Compound) -> Option<ComponentValue> {
    use ComponentValue as V;
    let name = saved.str("type")?;
    let id = registry_id("minecraft:consume_effect_type", name)?;
    let value = match name.strip_prefix("minecraft:").unwrap_or(name) {
        "apply_effects" => V::Record(
            [
                V::List(
                    saved
                        .list("effects")?
                        .iter()
                        .map(mob_effect)
                        .collect::<Option<_>>()?,
                ),
                V::Float(
                    saved
                        .get("probability")
                        .and_then(Tag::as_float)
                        .unwrap_or(1.0)
                        .to_bits(),
                ),
            ]
            .into(),
        ),
        "remove_effects" => registry_selection(saved.get("effects")?, "minecraft:mob_effect")?,
        "clear_all_effects" => V::Unit,
        "teleport_randomly" => V::Record(
            [
                V::Float(
                    saved
                        .get("diameter")
                        .and_then(Tag::as_float)
                        .unwrap_or(16.0)
                        .to_bits(),
                ),
                V::Bool(saved.bool("directional_particles").unwrap_or(true)),
            ]
            .into(),
        ),
        "play_sound" => sound(saved.get("sound")?)?,
        _ => return None,
    };
    Some(V::Record([V::VarInt(id), value].into()))
}

fn mob_effect(effect: &Tag) -> Option<ComponentValue> {
    use ComponentValue as V;
    let saved = effect.as_compound()?;
    let id = registry_id("minecraft:mob_effect", saved.str("id")?)?;
    Some(V::Record([V::VarInt(id), effect_details(saved, 0)?].into()))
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
        .map(mob_effect)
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
    let qualified;
    let name = if !name.contains(':') {
        qualified = format!("minecraft:{name}");
        &qualified
    } else {
        name
    };
    let id = SyncedRegistry::get(registry)
        .map(|r| r.id_of(name))
        .or_else(|| StaticRegistry::get(registry).map(|r| r.id_of(name)))??;
    i32::try_from(id).ok()
}

fn attribute(tag: &Tag) -> Option<ComponentValue> {
    use ComponentValue as V;
    let data = tag.as_compound()?;
    let display = match data.compound("display") {
        None => V::VarInt(0),
        Some(display) => match display.str("type")? {
            "hidden" => V::VarInt(1),
            "override" => V::Record([V::VarInt(2), V::Nbt(display.get("value")?.clone())].into()),
            _ => return None,
        },
    };
    Some(V::Record(
        [
            V::VarInt(registry_id("minecraft:attribute", data.str("type")?)?),
            string(data.get("id")?)?,
            V::Double(data.double("amount")?.to_bits()),
            enum_value(
                data.str("operation")?,
                &["add_value", "add_multiplied_base", "add_multiplied_total"],
            )?,
            enum_value(
                data.str("slot").unwrap_or("any"),
                &[
                    "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor",
                    "body", "saddle",
                ],
            )?,
            display,
        ]
        .into(),
    ))
}

fn block_predicate(tag: &Tag) -> Option<ComponentValue> {
    use ComponentValue as V;
    let data = tag.as_compound()?;
    let mut exact = Vec::new();
    if let Some(entries) = data.compound("components") {
        for (key, value) in entries.iter() {
            let ty = ComponentType::from_name(key)?;
            exact.push(V::Record(
                [
                    V::VarInt(ty.0.into()),
                    V::Component(Box::new(component(ty, value)?)),
                ]
                .into(),
            ));
        }
    }
    let mut predicates = Vec::new();
    if let Some(entries) = data.compound("predicates") {
        for (key, value) in entries.iter() {
            let (typed, id) = match registry_id("minecraft:data_component_predicate_type", key) {
                Some(id) => (true, id),
                None => (false, ComponentType::from_name(key)?.0.into()),
            };
            let predicate = V::Record([V::VarInt(id), V::Nbt(value.clone())].into());
            predicates.push(V::Record([V::Bool(typed), predicate].into()));
        }
    }
    Some(V::Record(
        [
            optional(data, "blocks", |tag| {
                registry_selection(tag, "minecraft:block")
            })?,
            optional(data, "state", |tag| {
                let mut properties = Vec::new();
                for (name, value) in tag.as_compound()?.iter() {
                    let matcher = if let Some(range) = value.as_compound() {
                        let bounds = V::Record(
                            [
                                optional(range, "min", string)?,
                                optional(range, "max", string)?,
                            ]
                            .into(),
                        );
                        [V::Bool(false), bounds]
                    } else {
                        [V::Bool(true), string(value)?]
                    };
                    properties.push(V::Record(
                        [V::String(name.into()), V::Record(matcher.into())].into(),
                    ));
                }
                Some(V::List(properties.into()))
            })?,
            optional(data, "nbt", |tag| Some(V::Nbt(tag.clone())))?,
            V::List(exact.into()),
            V::List(predicates.into()),
        ]
        .into(),
    ))
}
