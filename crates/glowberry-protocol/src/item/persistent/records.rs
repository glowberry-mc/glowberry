//! Persistent fields for components whose stream values use the generic model.

use super::{
    ComponentType, DYE_COLOURS, EQUIPMENT_SLOTS, Persistent, Tag, TransposeOption, USE_ANIMATIONS,
    Value, boolean, component_value, effect, enumeration, fields, identifier, list, map,
    nbt_compound, nbt_value, registry, registry_entries, string, template_value, text_value,
    transient, value_int, value_string,
};

type Persist = fn(&Value) -> Option<Persistent>;

#[derive(Clone, Copy)]
enum DefaultValue {
    Required,
    Optional,
    EmptyList,
    Bool(bool),
    Int(i32),
    Float(f32),
}

use DefaultValue::*;

type Field = (&'static str, Persist, DefaultValue);

fn record(value: &Value, schema: &[Field]) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    if values.len() != schema.len() {
        return None;
    }
    let mut entries = Vec::with_capacity(values.len());
    for (value, &(name, persist, default)) in values.iter().zip(schema) {
        let value = match (value, default) {
            (Value::Optional(value), Optional) => match value.as_deref() {
                Some(value) => value,
                None => continue,
            },
            (Value::List(values), EmptyList) if values.is_empty() => continue,
            (Value::Bool(value), Bool(default)) if *value == default => continue,
            (Value::VarInt(value) | Value::Int(value), Int(default)) if *value == default => {
                continue;
            }
            (Value::Float(bits), Float(default)) if *bits == default.to_bits() => continue,
            _ => value,
        };
        entries.push((string(name), persist(value)?));
    }
    Some(map(entries))
}

const SOUND_REGISTRY: &str = "minecraft:sound_event";

pub(super) fn record_component(name: &str, value: &Value) -> Option<Persistent> {
    match name {
        "dye"
        | "base_color"
        | "wolf/collar"
        | "tropical_fish/base_color"
        | "tropical_fish/pattern_color"
        | "cat/collar"
        | "sheep/color"
        | "shulker/color"
        | "cushion/color" => dye(value),
        "fox/variant" => enum_value(value, &["red", "snow"]),
        "salmon/size" => enum_value(value, super::SALMON_SIZES),
        "parrot/variant" => {
            enum_value(value, &["red_blue", "blue", "green", "yellow_blue", "gray"])
        }
        "tropical_fish/pattern" => tropical_fish(value),
        "mooshroom/variant" => enum_value(value, &["red", "brown"]),
        "rabbit/variant" => match value {
            Value::VarInt(99) => Some(string("evil")),
            _ => enum_value(
                value,
                &["brown", "white", "black", "white_splotched", "gold", "salt"],
            ),
        },
        "horse/variant" => enum_value(
            value,
            &[
                "white",
                "creamy",
                "chestnut",
                "brown",
                "black",
                "gray",
                "dark_brown",
            ],
        ),
        "llama/variant" => enum_value(value, &["creamy", "white", "brown", "gray"]),
        "axolotl/variant" => enum_value(value, super::AXOLOTL_VARIANTS),
        "villager/variant" => registry_value(value, "minecraft:villager_type"),
        "wolf/variant" => registry_value(value, "minecraft:wolf_variant"),
        "wolf/sound_variant" => registry_value(value, "minecraft:wolf_sound_variant"),
        "pig/variant" => registry_value(value, "minecraft:pig_variant"),
        "pig/sound_variant" => registry_value(value, "minecraft:pig_sound_variant"),
        "cow/variant" => registry_value(value, "minecraft:cow_variant"),
        "cow/sound_variant" => registry_value(value, "minecraft:cow_sound_variant"),
        "chicken/variant" => registry_value(value, "minecraft:chicken_variant"),
        "chicken/sound_variant" => registry_value(value, "minecraft:chicken_sound_variant"),
        "zombie_nautilus/variant" => registry_value(value, "minecraft:zombie_nautilus_variant"),
        "frog/variant" => registry_value(value, "minecraft:frog_variant"),
        "cat/variant" => registry_value(value, "minecraft:cat_variant"),
        "cat/sound_variant" => registry_value(value, "minecraft:cat_sound_variant"),
        "provides_pottery_pattern" => registry_value(value, "minecraft:decorated_pot_pattern"),
        "painting/variant" => registry_or_inline(value, "minecraft:painting_variant", |value| {
            record(
                value,
                &[
                    ("width", value_int, Required),
                    ("height", value_int, Required),
                    ("asset_id", value_identifier, Required),
                    ("title", value_text, Optional),
                    ("author", value_text, Optional),
                ],
            )
        }),
        "instrument" => registry_or_inline(value, "minecraft:instrument", |value| {
            record(
                value,
                &[
                    ("sound_event", sound, Required),
                    ("use_duration", float, Required),
                    ("range", float, Required),
                    ("durability_damage", value_int, Int(0)),
                    ("description", value_text, Required),
                ],
            )
        }),
        "jukebox_playable" => registry_or_inline(value, "minecraft:jukebox_song", |_| None),
        "provides_banner_patterns" => registry_selection(value, "minecraft:banner_pattern"),
        "banner_patterns" => value_list(value, |value| {
            record(
                value,
                &[
                    ("pattern", banner_pattern, Required),
                    ("color", dye, Required),
                ],
            )
        }),
        "break_sound" => sound(value),
        "custom_model_data" => record(
            value,
            &[
                ("floats", |v| value_list(v, float), EmptyList),
                ("flags", |v| value_list(v, flag), EmptyList),
                ("strings", |v| value_list(v, value_string), EmptyList),
                ("colors", |v| value_list(v, value_int), EmptyList),
            ],
        ),
        "tooltip_display" => record(
            value,
            &[
                ("split_lines", flag, Bool(true)),
                ("hide_tooltip", flag, Bool(false)),
                (
                    "hidden_components",
                    |v| value_list(v, |v| registry_value(v, "minecraft:data_component_type")),
                    EmptyList,
                ),
            ],
        ),
        "use_effects" => record(
            value,
            &[
                ("can_sprint", flag, Bool(false)),
                ("interact_vibrations", flag, Bool(true)),
                ("speed_multiplier", float, Float(0.2)),
            ],
        ),
        "food" => record(
            value,
            &[
                ("nutrition", value_int, Required),
                ("saturation", float, Required),
                ("can_always_eat", flag, Bool(false)),
            ],
        ),
        "use_cooldown" => record(
            value,
            &[
                ("seconds", float, Required),
                ("cooldown_group", value_identifier, Optional),
            ],
        ),
        "damage_resistant" => {
            single_field("types", registry_selection(value, "minecraft:damage_type")?)
        }
        "repairable" => single_field("items", registry_selection(value, "minecraft:item")?),
        "tool" => record(
            value,
            &[
                (
                    "rules",
                    |v| {
                        value_list(v, |v| {
                            record(
                                v,
                                &[
                                    (
                                        "blocks",
                                        |v| registry_selection(v, "minecraft:block"),
                                        Required,
                                    ),
                                    ("speed", float, Optional),
                                    ("correct_for_drops", flag, Optional),
                                ],
                            )
                        })
                    },
                    Required,
                ),
                ("default_mining_speed", float, Float(1.0)),
                ("damage_per_block", value_int, Int(1)),
                ("can_destroy_blocks_in_creative", flag, Bool(true)),
            ],
        ),
        "weapon" => record(
            value,
            &[
                ("item_damage_per_attack", value_int, Int(1)),
                ("disable_blocking_for_seconds", float, Float(0.0)),
            ],
        ),
        "attack_range" => record(
            value,
            &[
                ("min_reach", float, Float(0.0)),
                ("max_reach", float, Float(3.0)),
                ("min_creative_reach", float, Float(0.0)),
                ("max_creative_reach", float, Float(5.0)),
                ("hitbox_margin", float, Float(0.3)),
                ("mob_factor", float, Float(1.0)),
            ],
        ),
        "equippable" => record(
            value,
            &[
                ("slot", |v| enum_value(v, EQUIPMENT_SLOTS), Required),
                ("equip_sound", sound, Optional),
                ("asset_id", value_identifier, Optional),
                ("camera_overlay", value_identifier, Optional),
                (
                    "allowed_entities",
                    |v| registry_selection(v, "minecraft:entity_type"),
                    Optional,
                ),
                ("dispensable", flag, Bool(true)),
                ("swappable", flag, Bool(true)),
                ("damage_on_hurt", flag, Bool(true)),
                ("equip_on_interact", flag, Bool(false)),
                ("can_be_sheared", flag, Bool(false)),
                ("shearing_sound", sound, Optional),
            ],
        ),
        "blocks_attacks" => blocks_attacks(value),
        "bees" => value_list(value, bee),
        "profile" => profile(value),
        "can_place_on" | "can_break" => {
            let Value::List(predicates) = value else {
                return None;
            };
            match predicates.as_ref() {
                [] => None,
                [predicate] => block_predicate(predicate),
                _ => value_list(value, block_predicate),
            }
        }
        "piercing_weapon" => record(
            value,
            &[
                ("deals_knockback", flag, Bool(true)),
                ("dismounts", flag, Bool(false)),
                ("sound", sound, Optional),
                ("hit_sound", sound, Optional),
            ],
        ),
        "kinetic_weapon" => record(
            value,
            &[
                ("contact_cooldown_ticks", value_int, Int(10)),
                ("delay_ticks", value_int, Int(0)),
                ("dismount_conditions", kinetic_condition, Optional),
                ("knockback_conditions", kinetic_condition, Optional),
                ("damage_conditions", kinetic_condition, Optional),
                ("forward_movement", float, Float(0.0)),
                ("damage_multiplier", float, Float(1.0)),
                ("sound", sound, Optional),
                ("hit_sound", sound, Optional),
            ],
        ),
        "attack_animation" | "interact_animation" => record(
            value,
            &[
                (
                    "type",
                    |v| enum_value(v, &["none", "whack", "stab"]),
                    Int(1),
                ),
                ("duration", value_int, Int(6)),
            ],
        ),
        "consumable" => record(
            value,
            &[
                ("consume_seconds", float, Float(1.6)),
                ("animation", |v| enum_value(v, USE_ANIMATIONS), Int(1)),
                ("sound", sound, Optional),
                ("has_consume_particles", flag, Bool(true)),
                (
                    "on_consume_effects",
                    |v| value_list(v, consume_effect),
                    EmptyList,
                ),
            ],
        ),
        "death_protection" => match value {
            Value::List(values) if values.is_empty() => Some(map([])),
            _ => single_field("death_effects", value_list(value, consume_effect)?),
        },
        "suspicious_stew_effects" => value_list(value, |v| {
            record(
                v,
                &[
                    (
                        "id",
                        |v| registry_value(v, "minecraft:mob_effect"),
                        Required,
                    ),
                    ("duration", value_int, Int(160)),
                ],
            )
        }),
        "mob_visibility" => record(
            value,
            &[
                (
                    "targeting_entity_types",
                    |v| registry_selection(v, "minecraft:entity_type"),
                    Required,
                ),
                ("visibility", float, Required),
            ],
        ),
        "compostable" => single_field("layers", resolvable(value)?),
        "cooking_fuel" | "brewing_fuel" => record(
            value,
            &[
                (
                    if name == "cooking_fuel" {
                        "burn_time"
                    } else {
                        "uses"
                    },
                    resolvable,
                    Required,
                ),
                ("speed_multiplier", resolvable, Required),
            ],
        ),
        "lodestone_tracker" => record(
            value,
            &[
                (
                    "target",
                    |v| {
                        record(
                            v,
                            &[
                                ("dimension", value_identifier, Required),
                                ("pos", block_pos, Required),
                            ],
                        )
                    },
                    Optional,
                ),
                ("tracked", flag, Bool(true)),
            ],
        ),
        "firework_explosion" => firework_explosion(value),
        "fireworks" => record(
            value,
            &[
                ("flight_duration", unsigned_byte, Int(0)),
                (
                    "explosions",
                    |v| value_list(v, firework_explosion),
                    EmptyList,
                ),
            ],
        ),
        "pot_decorations" => record(
            value,
            &[
                ("back", template_value, Optional),
                ("left", template_value, Optional),
                ("right", template_value, Optional),
                ("front", template_value, Optional),
            ],
        ),
        "sign_text_front" | "sign_text_back" => record(
            value,
            &[
                ("messages", text_lines, Required),
                ("filtered_messages", text_lines, Optional),
                ("color", dye, Required),
                ("has_glowing_text", flag, Required),
            ],
        ),
        "recipes" => {
            let Value::Nbt(Tag::List(ids)) = value else {
                return None;
            };
            Some(list(
                ids.iter()
                    .map(|id| Some(identifier(id.as_str()?)))
                    .collect::<Option<Vec<_>>>()?,
            ))
        }
        "debug_stick_state" => {
            let Value::Nbt(Tag::Compound(states)) = value else {
                return None;
            };
            Some(map(states
                .iter()
                .map(|(block, property)| Some((identifier(block), string(property.as_str()?))))
                .collect::<Option<Vec<_>>>()?))
        }
        "dispense_behavior" => {
            let Value::Nbt(tag) = value else {
                return None;
            };
            // The component reader has already normalised the registry reference or inline value.
            Some(nbt_value(tag))
        }
        "container_loot" => {
            let Value::Nbt(Tag::Compound(tag)) = value else {
                return None;
            };
            let seed = tag
                .get("seed")
                .map(|value| value.as_long().map(Persistent::Long))
                .transpose_option()?;
            Some(fields([
                ("seed", seed),
                ("loot_table", Some(identifier(tag.str("loot_table")?))),
            ]))
        }
        "map_decorations" => map_decorations(value),
        _ => None,
    }
}

fn single_field(name: &str, value: Persistent) -> Option<Persistent> {
    Some(fields([(name, Some(value))]))
}

fn value_identifier(value: &Value) -> Option<Persistent> {
    let Value::String(text) = value else {
        return None;
    };
    Some(identifier(text))
}

fn flag(value: &Value) -> Option<Persistent> {
    let Value::Bool(value) = value else {
        return None;
    };
    Some(boolean(*value))
}

fn float(value: &Value) -> Option<Persistent> {
    let Value::Float(value) = value else {
        return None;
    };
    Some(Persistent::Float(f32::from_bits(*value)))
}

fn unsigned_byte(value: &Value) -> Option<Persistent> {
    let Value::VarInt(value) = value else {
        return None;
    };
    Some(Persistent::Byte(u8::try_from(*value).ok()? as i8))
}

fn value_text(value: &Value) -> Option<Persistent> {
    let Value::Nbt(text) = value else { return None };
    text_value(text)
}

fn enum_value(value: &Value, names: &[&str]) -> Option<Persistent> {
    let Value::VarInt(id) = value else {
        return None;
    };
    enumeration(*id, names)
}

fn dye(value: &Value) -> Option<Persistent> {
    enum_value(value, DYE_COLOURS)
}

fn tropical_fish(value: &Value) -> Option<Persistent> {
    let Value::VarInt(id) = value else {
        return None;
    };
    let names = super::FISH_PATTERNS.get((id & 255) as usize)?;
    enumeration(id >> 8, names)
}

fn registry_value(value: &Value, name: &str) -> Option<Persistent> {
    let Value::VarInt(id) = value else {
        return None;
    };
    registry(name, *id)
}

fn value_list(value: &Value, persist: Persist) -> Option<Persistent> {
    let Value::List(values) = value else {
        return None;
    };
    Some(list(
        values.iter().map(persist).collect::<Option<Vec<_>>>()?,
    ))
}

fn registry_or_inline(value: &Value, name: &str, direct: Persist) -> Option<Persistent> {
    match value {
        Value::VarInt(id) => registry(name, id.checked_sub(1)?),
        Value::Record(values) => {
            let [Value::VarInt(0), value] = values.as_ref() else {
                return None;
            };
            direct(value)
        }
        _ => None,
    }
}

fn registry_selection(value: &Value, name: &str) -> Option<Persistent> {
    match value {
        Value::RegistryTag(tag) => Some(if tag.contains(':') {
            string(&format!("#{tag}"))
        } else {
            string(&format!("#minecraft:{tag}"))
        }),
        Value::RegistryList(values) => match values.as_ref() {
            [value] => registry_value(value, name),
            values => Some(list(
                values
                    .iter()
                    .map(|value| registry_value(value, name))
                    .collect::<Option<Vec<_>>>()?,
            )),
        },
        _ => None,
    }
}

fn banner_pattern(value: &Value) -> Option<Persistent> {
    registry_or_inline(value, "minecraft:banner_pattern", |value| {
        record(
            value,
            &[
                ("asset_id", value_identifier, Required),
                ("translation_key", value_string, Required),
            ],
        )
    })
}

fn sound(value: &Value) -> Option<Persistent> {
    registry_or_inline(value, SOUND_REGISTRY, |value| {
        record(
            value,
            &[
                ("sound_id", value_identifier, Required),
                ("range", float, Optional),
            ],
        )
    })
}

fn kinetic_condition(value: &Value) -> Option<Persistent> {
    record(
        value,
        &[
            ("max_duration_ticks", value_int, Required),
            ("min_speed", float, Float(0.0)),
            ("min_relative_speed", float, Float(0.0)),
        ],
    )
}

fn consume_effect(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    let [Value::VarInt(id), value] = values.as_ref() else {
        return None;
    };
    let name = *registry_entries("minecraft:consume_effect_type")?.get(*id as usize)?;
    let mut entries = vec![(string("type"), string(name))];
    match name {
        "minecraft:apply_effects" => {
            let Value::Record(values) = value else {
                return None;
            };
            let [effects, Value::Float(probability)] = values.as_ref() else {
                return None;
            };
            entries.push((string("effects"), value_list(effects, effect)?));
            if *probability != 1.0f32.to_bits() {
                entries.push((
                    string("probability"),
                    Persistent::Float(f32::from_bits(*probability)),
                ));
            }
        }
        "minecraft:remove_effects" => entries.push((
            string("effects"),
            registry_selection(value, "minecraft:mob_effect")?,
        )),
        "minecraft:clear_all_effects" => {}
        "minecraft:play_sound" => entries.push((string("sound"), sound(value)?)),
        "minecraft:teleport_randomly" => {
            let Value::Record(values) = value else {
                return None;
            };
            let [Value::Float(diameter), Value::Bool(particles)] = values.as_ref() else {
                return None;
            };
            if *diameter != 16.0f32.to_bits() {
                entries.push((
                    string("diameter"),
                    Persistent::Float(f32::from_bits(*diameter)),
                ));
            }
            if !particles {
                entries.push((string("directional_particles"), boolean(false)));
            }
        }
        _ => return None,
    }
    Some(map(entries))
}

fn resolvable(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    match values.as_ref() {
        [Value::Bool(true), v @ Value::Int(_)] => value_int(v),
        [Value::Bool(true), v @ Value::Float(_)] => float(v),
        [Value::Bool(false), v] => value_identifier(v),
        _ => None,
    }
}

fn block_pos(value: &Value) -> Option<Persistent> {
    let Value::Long(packed) = value else {
        return None;
    };
    let x = (packed >> 38) as i32;
    let y = ((packed << 52) >> 52) as i32;
    let z = ((packed << 26) >> 38) as i32;
    Some(Persistent::IntArray(Box::new([x, y, z])))
}

fn firework_explosion(value: &Value) -> Option<Persistent> {
    record(
        value,
        &[
            (
                "shape",
                |v| enum_value(v, &["small_ball", "large_ball", "star", "creeper", "burst"]),
                Required,
            ),
            ("colors", |v| value_list(v, value_int), EmptyList),
            ("fade_colors", |v| value_list(v, value_int), EmptyList),
            ("has_trail", flag, Bool(false)),
            ("has_twinkle", flag, Bool(false)),
        ],
    )
}

fn text_lines(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    Some(list(
        values.iter().map(value_text).collect::<Option<Vec<_>>>()?,
    ))
}

fn map_decorations(value: &Value) -> Option<Persistent> {
    let Value::Nbt(Tag::Compound(decorations)) = value else {
        return None;
    };
    Some(map(decorations
        .iter()
        .map(|(id, decoration)| {
            let decoration = decoration.as_compound()?;
            Some((
                string(id),
                fields([
                    ("type", Some(identifier(decoration.str("type")?))),
                    ("x", Some(nbt_value(decoration.get("x")?))),
                    ("z", Some(nbt_value(decoration.get("z")?))),
                    ("rotation", Some(nbt_value(decoration.get("rotation")?))),
                ]),
            ))
        })
        .collect::<Option<Vec<_>>>()?))
}

fn blocks_attacks(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    let [
        delay,
        scale,
        Value::List(reductions),
        damage,
        bypass,
        block,
        disabled,
    ] = values.as_ref()
    else {
        return None;
    };
    let reductions = match reductions.as_ref() {
        [Value::Record(entry)]
            if matches!(entry.as_ref(),
                [Value::Float(angle), Value::Optional(None), Value::Float(base), Value::Float(factor)]
                    if [*angle, *base, *factor] == [90.0f32.to_bits(), 0, 1.0f32.to_bits()]
            ) =>
        {
            None
        }
        _ => Some(list(
            reductions
                .iter()
                .map(|value| {
                    record(
                        value,
                        &[
                            ("horizontal_blocking_angle", float, Float(90.0)),
                            ("type", damage_types, Optional),
                            ("base", float, Required),
                            ("factor", float, Required),
                        ],
                    )
                })
                .collect::<Option<Vec<_>>>()?,
        )),
    };
    let damage = match damage {
        Value::Record(entry)
            if matches!(entry.as_ref(),
                [Value::Float(threshold), Value::Float(base), Value::Float(factor)]
                    if [*threshold, *base, *factor] == [1.0f32.to_bits(), 0, 1.0f32.to_bits()]
            ) =>
        {
            None
        }
        _ => Some(record(
            damage,
            &[
                ("threshold", float, Required),
                ("base", float, Required),
                ("factor", float, Required),
            ],
        )?),
    };
    Some(fields([
        ("block_delay_seconds", float_if_changed(delay, 0.0)?),
        ("disable_cooldown_scale", float_if_changed(scale, 1.0)?),
        ("damage_reductions", reductions),
        ("item_damage", damage),
        ("bypassed_by", optional_value(bypass, damage_types)?),
        ("block_sound", optional_value(block, sound)?),
        ("disabled_sound", optional_value(disabled, sound)?),
    ]))
}

fn damage_types(value: &Value) -> Option<Persistent> {
    registry_selection(value, "minecraft:damage_type")
}

fn optional_value(value: &Value, persist: Persist) -> Option<Option<Persistent>> {
    let Value::Optional(value) = value else {
        return None;
    };
    value.as_deref().map(persist).transpose_option()
}

fn float_if_changed(value: &Value, default: f32) -> Option<Option<Persistent>> {
    let Value::Float(bits) = value else {
        return None;
    };
    Some((*bits != default.to_bits()).then(|| Persistent::Float(f32::from_bits(*bits))))
}

fn bee(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    let [kind, Value::Nbt(Tag::Compound(data)), ticks, minimum] = values.as_ref() else {
        return None;
    };
    let entity = map(data
        .iter()
        .filter(|(key, _)| *key != "id")
        .map(|(key, tag)| (string(key), nbt_value(tag)))
        .chain([(string("id"), registry_value(kind, "minecraft:entity_type")?)]));
    Some(fields([
        ("entity_data", Some(entity)),
        ("ticks_in_hive", Some(value_int(ticks)?)),
        ("min_ticks_in_hive", Some(value_int(minimum)?)),
    ]))
}

fn profile(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    let [Value::Record(profile), texture, cape, elytra, model] = values.as_ref() else {
        return None;
    };
    let [Value::Bool(full), Value::Record(profile)] = profile.as_ref() else {
        return None;
    };
    let (id, name, properties) = match (*full, profile.as_ref()) {
        (true, [id, name, properties]) => (Some(uuid(id)?), Some(value_string(name)?), properties),
        (false, [name, id, properties]) => (
            optional_value(id, uuid)?,
            optional_value(name, value_string)?,
            properties,
        ),
        _ => return None,
    };
    let properties = match properties {
        Value::List(values) if values.is_empty() => None,
        _ => Some(value_list(properties, |value| {
            record(
                value,
                &[
                    ("name", value_string, Required),
                    ("value", value_string, Required),
                    ("signature", value_string, Optional),
                ],
            )
        })?),
    };
    Some(fields([
        ("id", id),
        ("name", name),
        ("properties", properties),
        ("texture", optional_value(texture, value_identifier)?),
        ("cape", optional_value(cape, value_identifier)?),
        ("elytra", optional_value(elytra, value_identifier)?),
        (
            "model",
            optional_value(model, |v| match v {
                Value::Bool(slim) => Some(string(if *slim { "slim" } else { "wide" })),
                _ => None,
            })?,
        ),
    ]))
}

fn uuid(value: &Value) -> Option<Persistent> {
    let Value::Uuid(value) = value else {
        return None;
    };
    let (words, _) = value.as_bytes().as_chunks::<4>();
    Some(Persistent::IntArray(
        words.iter().map(|word| i32::from_be_bytes(*word)).collect(),
    ))
}

fn block_predicate(value: &Value) -> Option<Persistent> {
    let Value::Record(values) = value else {
        return None;
    };
    let [blocks, state, nbt, Value::List(exact), Value::List(partial)] = values.as_ref() else {
        return None;
    };
    let components = if exact.is_empty() {
        None
    } else {
        let mut entries = Vec::with_capacity(exact.len());
        for value in exact {
            let Value::Record(pair) = value else {
                return None;
            };
            let [Value::VarInt(id), Value::Component(component)] = pair.as_ref() else {
                return None;
            };
            let ty = ComponentType(u16::try_from(*id).ok()?);
            if !transient(ty.name()) {
                entries.push((string(ty.name()), component_value(ty, component)?));
            }
        }
        Some(map(entries))
    };
    let predicates = if partial.is_empty() {
        None
    } else {
        Some(map(partial
            .iter()
            .map(|value| {
                let Value::Record(pair) = value else {
                    return None;
                };
                let [Value::Bool(typed), Value::Record(predicate)] = pair.as_ref() else {
                    return None;
                };
                let [id, Value::Nbt(data)] = predicate.as_ref() else {
                    return None;
                };
                if *typed {
                    Some((
                        registry_value(id, "minecraft:data_component_predicate_type")?,
                        nbt_value(data),
                    ))
                } else {
                    data.as_compound()?;
                    Some((
                        registry_value(id, "minecraft:data_component_type")?,
                        map([]),
                    ))
                }
            })
            .collect::<Option<Vec<_>>>()?))
    };
    Some(fields([
        (
            "blocks",
            optional_value(blocks, |v| registry_selection(v, "minecraft:block"))?,
        ),
        ("state", optional_value(state, state_predicate)?),
        (
            "nbt",
            optional_value(nbt, |v| match v {
                Value::Nbt(Tag::Compound(data)) => Some(nbt_compound(data)),
                _ => None,
            })?,
        ),
        ("components", components),
        ("predicates", predicates),
    ]))
}

fn state_predicate(value: &Value) -> Option<Persistent> {
    let Value::List(values) = value else {
        return None;
    };
    Some(map(values
        .iter()
        .map(|value| {
            let Value::Record(entry) = value else {
                return None;
            };
            let [name, Value::Record(matcher)] = entry.as_ref() else {
                return None;
            };
            let hash = match matcher.as_ref() {
                [Value::Bool(true), value] => value_string(value)?,
                [Value::Bool(false), value] => record(
                    value,
                    &[
                        ("min", value_string, Optional),
                        ("max", value_string, Optional),
                    ],
                )?,
                _ => return None,
            };
            Some((value_string(name)?, hash))
        })
        .collect::<Option<Vec<_>>>()?))
}
