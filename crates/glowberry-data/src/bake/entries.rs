//! What an entry of each registry that packs can add to looks like. Entries
//! are read into the form a client is sent: the fields it knows with ids in
//! full and what is left at its default left out. A client drops its
//! connection over an entry it can't read, so what isn't understood here is
//! an error. Fields vanilla doesn't know are left out, as it leaves them out.

mod dialog;
mod text;

use glowberry_bake::{Error, Source, resource_path};
use serde_json::{Map, Value, json};

use super::registry_dir;
use crate::{StaticRegistry, SyncedRegistry};

/// What may stand in a field.
#[derive(Clone, Copy)]
pub(super) enum Shape {
    Bool,
    Str,
    /// A resource location of anything.
    Id,
    /// A whole number between two others.
    Whole(i64, i64),
    /// A number above zero, or any at all.
    Positive,
    Number,
    /// One of these words.
    Word(&'static [&'static str]),
    Text,
    Style,
    /// A sound's id, or one written out for the client's resource pack.
    Sound,
    /// The id of an entry of this registry.
    Entry(&'static str),
    /// An entry, a tag or a list of entries of this registry.
    Entries(&'static str),
    List(&'static Shape),
    Fields(&'static [Field]),
    /// An object of sounds with all of these keys.
    Sounds(&'static [&'static str]),
    /// Read by the crate's own baker, which checks it.
    Raw,
    /// Checked by a function of its own.
    Own(fn(&mut Reader, &Value) -> Read),
}

#[derive(Clone, Copy)]
pub(super) enum Need {
    Must,
    May,
    /// Left out when it says this.
    Unless(&'static str),
}

/// A field's key, whether it has to be there and what it holds.
pub(super) type Field = (&'static str, Need, Shape);

pub(super) type Read = Result<Value, String>;

use Need::{May, Must, Unless};
use Shape::*;

const DECORATION: Shape = Fields(&[
    ("translation_key", Must, Str),
    (
        "parameters",
        Must,
        List(&Word(&["sender", "target", "content"])),
    ),
    ("style", May, Style),
]);
const COST: Shape = Fields(&[
    ("base", Must, WHOLE),
    ("per_level_above_first", Must, WHOLE),
]);
const WHOLE: Shape = Whole(i32::MIN as i64, i32::MAX as i64);
const FARM_VOICE: Shape = Sounds(&[
    "ambient_sound",
    "death_sound",
    "eat_sound",
    "hurt_sound",
    "step_sound",
]);
const HEN_VOICE: Shape = Sounds(&["ambient_sound", "death_sound", "hurt_sound", "step_sound"]);
const WOLF_VOICE: Shape = Sounds(&[
    "ambient_sound",
    "death_sound",
    "growl_sound",
    "hurt_sound",
    "pant_sound",
    "step_sound",
    "whine_sound",
]);
const CAT_VOICE: Shape = Sounds(&[
    "ambient_sound",
    "beg_for_food_sound",
    "death_sound",
    "eat_sound",
    "hiss_sound",
    "hurt_sound",
    "purr_sound",
    "purreow_sound",
    "stray_ambient_sound",
]);
const WOLF_COAT: Shape = Fields(&[("angry", Must, Id), ("tame", Must, Id), ("wild", Must, Id)]);
const ASSET: Field = ("asset_id", Must, Id);
const BABY: Field = ("baby_asset_id", Must, Id);
/// Only the server reads these. [`for_client`] takes them out.
const SPAWNS: Field = (SPAWN_CONDITIONS, Must, List(&CONDITION));
const CONDITION: Shape = Fields(&[
    ("priority", Must, WHOLE),
    ("condition", May, Own(condition)),
]);
const SPAWN_CONDITIONS: &str = "spawn_conditions";

/// The registries packs can add to, by the directory of their files.
const REGISTRIES: &[(&str, &[Field])] = &[
    (
        "damage_type",
        &[
            ("message_id", Must, Str),
            ("scaling", Must, Word(&super::SCALINGS)),
            ("exhaustion", Must, Number),
            ("effects", Unless("hurt"), Word(&super::HURT_EFFECTS)),
            (
                "death_message_type",
                Unless("default"),
                Word(&super::DEATH_MESSAGES),
            ),
        ],
    ),
    (
        "enchantment",
        &[
            ("description", Must, Text),
            ("supported_items", Must, Entries("minecraft:item")),
            ("primary_items", May, Entries("minecraft:item")),
            ("exclusive_set", May, Entries("minecraft:enchantment")),
            ("weight", Must, Whole(1, 1024)),
            ("max_level", Must, Whole(1, 255)),
            ("min_cost", Must, COST),
            ("max_cost", Must, COST),
            ("anvil_cost", Must, Whole(0, i32::MAX as i64)),
            ("slots", Must, List(&Str)),
            ("effects", May, Raw),
        ],
    ),
    (
        "chat_type",
        &[("chat", Must, DECORATION), ("narration", Must, DECORATION)],
    ),
    (
        "trim_material",
        &[("palette_id", Must, Id), ("description", Must, Text)],
    ),
    (
        "trim_pattern",
        &[ASSET, ("description", Must, Text), ("decal", May, Bool)],
    ),
    ("banner_pattern", &[ASSET, ("translation_key", Must, Str)]),
    (
        "jukebox_song",
        &[
            ("sound_event", Must, Sound),
            ("description", Must, Text),
            ("length_in_seconds", Must, Positive),
            ("comparator_output", Must, Whole(0, 15)),
        ],
    ),
    (
        "instrument",
        &[
            ("sound_event", Must, Sound),
            ("use_duration", Must, Own(not_negative)),
            ("range", Must, Positive),
            ("description", Must, Text),
        ],
    ),
    (
        "painting_variant",
        &[
            ASSET,
            ("width", Must, Whole(1, 16)),
            ("height", Must, Whole(1, 16)),
            ("title", May, Text),
            ("author", May, Text),
        ],
    ),
    ("dialog", dialog::FIELDS),
    ("pig_variant", &[ASSET, BABY, MODEL_COLD, SPAWNS]),
    ("cow_variant", &[ASSET, BABY, MODEL_COW, SPAWNS]),
    ("chicken_variant", &[ASSET, BABY, MODEL_COLD, SPAWNS]),
    ("cat_variant", &[ASSET, BABY, SPAWNS]),
    ("frog_variant", &[ASSET, SPAWNS]),
    (
        "wolf_variant",
        &[
            ("assets", Must, WOLF_COAT),
            ("baby_assets", Must, WOLF_COAT),
            SPAWNS,
        ],
    ),
    ("zombie_nautilus_variant", &[ASSET, MODEL_WARM, SPAWNS]),
    (
        "pig_sound_variant",
        &[
            ("adult_sounds", Must, FARM_VOICE),
            ("baby_sounds", Must, FARM_VOICE),
        ],
    ),
    (
        "cow_sound_variant",
        &[
            ("ambient_sound", Must, Sound),
            ("death_sound", Must, Sound),
            ("hurt_sound", Must, Sound),
            ("step_sound", Must, Sound),
        ],
    ),
    (
        "chicken_sound_variant",
        &[
            ("adult_sounds", Must, HEN_VOICE),
            ("baby_sounds", Must, HEN_VOICE),
        ],
    ),
    (
        "wolf_sound_variant",
        &[
            ("adult_sounds", Must, WOLF_VOICE),
            ("baby_sounds", Must, WOLF_VOICE),
        ],
    ),
    (
        "cat_sound_variant",
        &[
            ("adult_sounds", Must, CAT_VOICE),
            ("baby_sounds", Must, CAT_VOICE),
        ],
    ),
];
const MODEL_COLD: Field = ("model", Unless("normal"), Word(&["normal", "cold"]));
const MODEL_COW: Field = ("model", Unless("normal"), Word(&["normal", "cold", "warm"]));
const MODEL_WARM: Field = ("model", Unless("normal"), Word(&["normal", "warm"]));

/// Whether packs can add to the registry with this directory.
pub(crate) fn is_open(kind: &str) -> bool {
    fields(kind).is_some()
}

pub(crate) fn open_kinds() -> impl Iterator<Item = &'static str> {
    REGISTRIES.iter().map(|(kind, _)| *kind)
}

fn fields(kind: &str) -> Option<&'static [Field]> {
    let found = REGISTRIES.iter().find(|(name, _)| *name == kind)?;
    Some(found.1)
}

#[derive(Default)]
pub(super) struct Reader {
    /// The file being read.
    path: String,
    /// How many dialogs deep it is.
    inside: usize,
    /// Tags entries name that this build doesn't have: a registry, a tag and
    /// the file that names it.
    pub tags: std::collections::BTreeSet<[String; 3]>,
}

/// Reads an entry's file. One of a registry that packs can't add to is taken
/// as it is.
pub(super) fn read(
    reader: &mut Reader,
    source: &dyn Source,
    registry: &str,
    id: &str,
) -> Result<Value, Error> {
    let kind = registry_dir(registry);
    let path = resource_path(&kind, id);
    let json = source.json(&path)?;
    let Some(fields) = fields(&kind) else {
        return Ok(json);
    };
    reader.path = path;
    reader
        .fields(&json, fields)
        .and_then(|read| match read {
            Value::Object(dialog) if kind == "dialog" => dialog::finish(dialog),
            read => Ok(read),
        })
        .map_err(|problem| Error::new(format!("{}: {problem}", reader.path)))
}

/// Takes out what only the server reads.
pub(super) fn for_client(entry: &mut Value) {
    if let Some(fields) = entry.as_object_mut() {
        fields.remove(SPAWN_CONDITIONS);
        if let Some(Value::Object(effects)) = fields.get_mut("effects") {
            for effect in effects.values_mut() {
                effect_numbers(effect);
            }
        }
    }
}

/// Keep the client and the enchantment baker on the same tool predicate.
/// Vanilla truncates fractions and takes the low 32 bits before comparing.
pub(super) fn normalise_tool(fields: &mut Map<String, Value>) {
    if !matches!(
        fields.get("type").and_then(Value::as_str),
        Some("match_tool" | ":match_tool" | "minecraft:match_tool")
    ) {
        return;
    }
    fields.insert("type".into(), "minecraft:match_tool".into());
    if fields.get("predicate").is_some_and(Value::is_null) {
        fields.remove("predicate");
    }
    let Some(predicate) = fields.get_mut("predicate").and_then(Value::as_object_mut) else {
        return;
    };
    predicate
        .retain(|key, value| !matches!(key.as_str(), "items" | "components") || !value.is_null());
    if let Some(items) = predicate.get_mut("items") {
        let qualify = |item: &mut Value| {
            let id = match item.as_str().and_then(|id| id.strip_prefix('#')) {
                Some(tag) => full_id(&tag.into()).map(|id| format!("#{id}")),
                None => full_id(item),
            };
            if let Ok(id) = id {
                *item = id.into();
            }
        };
        if let Value::Array(list) = items {
            list.iter_mut().for_each(qualify);
            if list.len() == 1 && list[0].as_str().is_some_and(|id| !id.starts_with('#')) {
                *items = list.remove(0);
            }
        } else {
            qualify(items);
        }
    }
    let narrow = |value: &mut Value| {
        if let Some(n) = value.as_i64() {
            *value = (n as i32).into();
        } else if let Some(n) = value.as_u64() {
            *value = (n as i32).into();
        } else if let Some(n) = value.as_f64() {
            *value = ((n.trunc() % 4294967296.) as i64 as i32).into();
        }
    };
    if let Some(components) = predicate
        .get_mut("components")
        .and_then(Value::as_object_mut)
    {
        if !components.contains_key("minecraft:damage")
            && let Some(damage) = components
                .remove("damage")
                .or_else(|| components.remove(":damage"))
        {
            components.insert("minecraft:damage".into(), damage);
        }
        if let Some(damage) = components.get_mut("minecraft:damage") {
            narrow(damage);
        }
        if components.is_empty() {
            predicate.remove("components");
        }
    }
    let Some(count) = predicate.get_mut("count") else {
        return;
    };
    if let Some(bounds) = count.as_object_mut() {
        bounds.retain(|key, value| matches!(key.as_str(), "min" | "max") && !value.is_null());
        bounds.values_mut().for_each(narrow);
        if bounds.is_empty() {
            predicate.remove("count");
        } else if let Some(min) = bounds.get("min")
            && bounds.get("max") == Some(min)
            && min.is_number()
        {
            *count = min.clone();
        }
    } else if count.is_null() {
        predicate.remove("count");
    } else {
        narrow(count);
    }
}

// Whole numbers in float fields and lists still go out as floats. Block offsets
// stay integer arrays and impulse vectors use doubles in the NBT writer.
fn effect_numbers(value: &mut Value) {
    match value {
        Value::Array(list) => list.iter_mut().for_each(effect_numbers),
        Value::Object(map) => {
            normalise_tool(map);
            let float_bounds = matches!(
                map.get("type")
                    .and_then(Value::as_str)
                    .map(|id| id.strip_prefix("minecraft:").unwrap_or(id)),
                Some("trapezoid" | "clamped_normal")
            );
            for (key, child) in map {
                if matches!(key.as_str(), "values" | "coordinate_scale" | "direction")
                    && let Some(list) = child.as_array_mut()
                {
                    for item in list {
                        if let Some(number) = item.as_f64() {
                            *item = number.into();
                        } else {
                            effect_numbers(item);
                        }
                    }
                } else if (float_bounds && matches!(key.as_str(), "min" | "max")
                    || matches!(
                        key.as_str(),
                        "base"
                            | "pitch"
                            | "volume"
                            | "speed"
                            | "movement_scale"
                            | "offset"
                            | "min_inclusive"
                            | "max_exclusive"
                            | "mean"
                            | "deviation"
                            | "plateau"
                            | "per_level_above_first"
                            | "amount"
                            | "duration"
                            | "exponent"
                            | "factor"
                            | "value"
                            | "added"
                    ))
                    && let Some(n) = child.as_f64()
                {
                    *child = n.into();
                } else {
                    effect_numbers(child);
                }
            }
        }
        _ => {}
    }
}

impl Reader {
    pub fn fields(&mut self, value: &Value, fields: &[Field]) -> Read {
        let object = value.as_object().ok_or("expected an object")?;
        let mut read = Map::new();
        for &(key, need, shape) in fields {
            let Some(value) = object.get(key) else {
                match need {
                    Must => return Err(format!("{key} is missing")),
                    May | Unless(_) => continue,
                }
            };
            let value = self
                .shape(value, shape)
                .map_err(|problem| within(key, &problem))?;
            if matches!(need, Unless(usual) if value == usual) {
                continue;
            }
            read.insert(key.to_owned(), value);
        }
        Ok(read.into())
    }

    pub fn shape(&mut self, value: &Value, shape: Shape) -> Read {
        let expected = |what: &str| format!("expected {what}, got {}", short(value));
        Ok(match shape {
            Raw => value.clone(),
            Bool => value
                .as_bool()
                .ok_or_else(|| expected("true or false"))?
                .into(),
            Str => value.as_str().ok_or_else(|| expected("a string"))?.into(),
            Id => full_id(value)?.into(),
            Whole(min, max) => {
                // Vanilla drops the fraction of a number that has one.
                let whole = value
                    .as_i64()
                    .or_else(|| value.as_f64().map(|number| number as i64));
                let whole = whole.ok_or_else(|| expected("a whole number"))?;
                if !(min..=max).contains(&whole) {
                    return Err(expected(&format!("a number from {min} to {max}")));
                }
                whole.into()
            }
            Number => number(value)?.into(),
            Positive => match number(value)? {
                above if above > 0.0 => above.into(),
                _ => return Err(expected("a number above 0")),
            },
            Word(words) => match words.iter().find(|&&word| value == word) {
                Some(&word) => word.into(),
                None => return Err(expected(&words.join(", "))),
            },
            Text => text::text(self, value)?,
            Style => text::style(self, value)?,
            Sound => sound(value)?,
            Entry(registry) => entry(registry, value)?.into(),
            Entries(registry) => self.entries(registry, value)?,
            List(shape) => {
                let items = value.as_array().ok_or_else(|| expected("a list"))?;
                let items = items.iter().map(|item| self.shape(item, *shape));
                items.collect::<Result<_, _>>()?
            }
            Fields(fields) => self.fields(value, fields)?,
            Sounds(keys) => {
                let object = value.as_object().ok_or_else(|| expected("an object"))?;
                let mut read = Map::new();
                for &key in keys {
                    let value = object.get(key).ok_or_else(|| format!("{key} is missing"))?;
                    let value = sound(value).map_err(|problem| within(key, &problem))?;
                    read.insert(key.to_owned(), value);
                }
                read.into()
            }
            Own(read) => read(self, value)?,
        })
    }

    pub fn entries(&mut self, registry: &str, value: &Value) -> Read {
        if let Some(tag) = value.as_str().and_then(|name| name.strip_prefix('#')) {
            let tag = full_id(&tag.into())?;
            self.tag(registry, &tag);
            return Ok(format!("#{tag}").into());
        }
        if let Some(entries) = value.as_array() {
            let entries = entries.iter().map(|id| Ok(entry(registry, id)?.into()));
            return entries
                .collect::<Result<Vec<Value>, String>>()
                .map(Value::from);
        }
        Ok(entry(registry, value)?.into())
    }

    /// Notes a tag that this build doesn't have, for a look once the tags of
    /// packs are known.
    pub fn tag(&mut self, registry: &str, tag: &str) {
        if crate::generation::BAKED.lookup(registry, tag).is_none() {
            let names = [registry, tag, &self.path].map(str::to_owned);
            self.tags.insert(names);
        }
    }
}

fn within(key: &str, problem: &str) -> String {
    match problem.split_once(' ') {
        // Keys nest as a path.
        Some((inner, rest)) if inner.ends_with(':') => format!("{key}.{inner} {rest}"),
        _ => format!("{key}: {problem}"),
    }
}

/// A value as an error quotes it.
fn short(value: &Value) -> String {
    let mut text = value.to_string();
    if text.len() > 60 {
        text.truncate(text.floor_char_boundary(60));
        text.push_str("...");
    }
    text
}

pub(super) fn number(value: &Value) -> Result<f64, String> {
    let number = value
        .as_f64()
        .ok_or_else(|| format!("expected a number, got {}", short(value)))?;
    // Vanilla keeps these as floats, and a file can hold more than fits.
    Ok((number as f32).clamp(f32::MIN, f32::MAX).into())
}

fn not_negative(_: &mut Reader, value: &Value) -> Read {
    match number(value)? {
        number if number >= 0.0 => Ok(number.into()),
        _ => Err(format!("expected no less than 0, got {}", short(value))),
    }
}

/// Where a variant turns up by itself.
fn condition(reader: &mut Reader, value: &Value) -> Read {
    let kind = full_id(value.get("type").ok_or("type is missing")?)?;
    let fields: &[Field] = match &*kind {
        "minecraft:biome" => &[("biomes", Must, Entries("minecraft:worldgen/biome"))],
        "minecraft:structure" => &[("structures", Must, Raw)],
        "minecraft:moon_brightness" => &[("range", Must, Own(range))],
        _ => return Err(format!("type: there is no spawn condition {kind}")),
    };
    let mut read = reader.fields(value, fields)?;
    read["type"] = kind.into();
    Ok(read)
}

/// One number, or the least and the most.
fn range(reader: &mut Reader, value: &Value) -> Read {
    if value.is_number() {
        return Ok(number(value)?.into());
    }
    reader.fields(value, &[("min", May, Number), ("max", May, Number)])
}

/// Puts `minecraft:` before an id that has no namespace.
pub(super) fn full_id(value: &Value) -> Result<String, String> {
    let wrong = || format!("expected an id, got {}", short(value));
    let id = value.as_str().ok_or_else(wrong)?;
    let (namespace, path) = match id.split_once(':') {
        None => ("minecraft", id),
        Some(("", path)) => ("minecraft", path),
        Some(parts) => parts,
    };
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b);
    if namespace.bytes().all(plain) && path.bytes().all(|b| plain(b) || b == b'/') {
        Ok(format!("{namespace}:{path}"))
    } else {
        Err(wrong())
    }
}

/// The full id of an entry that is there.
pub(super) fn entry(registry: &str, value: &Value) -> Result<String, String> {
    let id = full_id(value)?;
    let known = match StaticRegistry::get(registry) {
        Some(entries) => entries.id_of(&id).is_some(),
        None => SyncedRegistry::get(registry).is_some_and(|all| all.id_of(&id).is_some()),
    };
    if known {
        Ok(id)
    } else {
        Err(format!("there is no {registry} {id}"))
    }
}

fn sound(value: &Value) -> Read {
    let Some(fields) = value.as_object() else {
        return Ok(entry("minecraft:sound_event", value)?.into());
    };
    let id = fields.get("sound_id").ok_or("sound_id is missing")?;
    let mut read = json!({ "sound_id": full_id(id)? });
    if let Some(range) = fields.get("range") {
        read["range"] = number(range)?.into();
    }
    Ok(read)
}

#[cfg(test)]
mod recorded;

#[cfg(test)]
mod tests {
    use glowberry_bake::MemorySource;

    use super::*;

    /// Every file of vanilla's is already in the form a client gets, so
    /// reading one changes nothing.
    #[test]
    fn stock_entries_read_as_they_are_written() {
        let source = crate::tests::files();
        let mut reader = Reader::default();
        for registry in crate::SYNCED_REGISTRIES {
            let kind = registry_dir(registry.name);
            for id in registry.entries {
                let written = source.json(&resource_path(&kind, id)).unwrap();
                let read = read(&mut reader, &source, registry.name, id).unwrap();
                assert_eq!(floats(read), floats(written), "{kind} {id}");
            }
        }
        assert!(reader.tags.is_empty(), "{:?}", reader.tags);
    }

    /// Files write numbers with fewer digits than a float has.
    fn floats(value: Value) -> Value {
        match value {
            Value::Number(number) => (number.as_f64().unwrap() as f32).into(),
            Value::Array(items) => items.into_iter().map(floats).collect(),
            Value::Object(fields) => fields
                .into_iter()
                .map(|(key, v)| (key, floats(v)))
                .collect(),
            other => other,
        }
    }

    fn problem(kind: &str, json: Value) -> String {
        let path = format!("data/t/{kind}/x.json");
        let source = MemorySource::new([(path, json.to_string().into_bytes())]);
        let error = read(&mut Reader::default(), &source, kind, "t:x").unwrap_err();
        error.to_string()
    }

    #[test]
    fn mistakes_name_the_file_and_the_field() {
        let zap = |scaling: &str| json!({"message_id": "x", "scaling": scaling, "exhaustion": 0});
        assert_eq!(
            problem("damage_type", zap("odd")),
            "data/t/damage_type/x.json: scaling: expected never, always, \
             when_caused_by_living_non_player, got \"odd\""
        );
        let shout = json!({"translation_key": "x", "parameters": [], "style": {"color": "odd"}});
        let error = problem("chat_type", json!({"chat": shout, "narration": shout}));
        assert!(error.contains(": chat.style.color: "), "{error}");
    }

    #[test]
    fn only_one_namespace_separator_is_allowed() {
        assert_eq!(full_id(&json!(":foo")).unwrap(), "minecraft:foo");
        assert!(full_id(&json!("::foo")).is_err());
    }

    #[test]
    fn tool_condition_uses_vanilla_network_ids() {
        let mut entry =
            json!({"effects":{"test":{"type":"match_tool","predicate":{"items":"arrow"}}}});
        for_client(&mut entry);
        let mut bytes = Vec::new();
        crate::bake::nbt::write_floats(&entry["effects"]["test"], &mut bytes).unwrap();
        assert_eq!(bytes, b"\x0a\x0a\x00\x09predicate\x08\x00\x05items\x00\x0fminecraft:arrow\x00\x08\x00\x04type\x00\x14minecraft:match_tool\x00");
    }

    #[test]
    fn empty_tool_namespaces_default_to_minecraft() {
        for (item, expected) in [
            (":arrow", "minecraft:arrow"),
            ("#:arrows", "#minecraft:arrows"),
        ] {
            let mut entry = json!({"effects":{"test":{"type":":match_tool","predicate":{"items":item,"components":{":damage":0}}}}});
            for_client(&mut entry);
            assert_eq!(
                entry["effects"]["test"],
                json!({"type":"minecraft:match_tool","predicate":{"items":expected,"components":{"minecraft:damage":0}}})
            );
        }
    }

    #[test]
    fn tool_count_bounds_match_the_vanilla_codec() {
        for (input, expected) in [
            (json!({"min": 1.5, "max": 1.9}), json!(1)),
            (json!({"max": 1.8}), json!({"max": 1})),
            (json!(4294967297_u64), json!(1)),
            (json!({"minimum": 2}), Value::Null),
        ] {
            let mut entry = json!({"effects":{"test":{"type":"minecraft:match_tool","predicate":{"count":input}}}});
            for_client(&mut entry);
            assert_eq!(entry["effects"]["test"]["predicate"]["count"], expected);
        }
    }

    #[test]
    fn whole_lookup_values_go_out_as_floats() {
        let mut entry = json!({"effects":{"test":{"type":"minecraft:lookup","values":[1,2]}}});
        for_client(&mut entry);
        let mut bytes = Vec::new();
        crate::bake::nbt::write_floats(&entry["effects"]["test"]["values"], &mut bytes).unwrap();
        assert_eq!(bytes, [9, 5, 0, 0, 0, 2, 63, 128, 0, 0, 64, 0, 0, 0]);
    }
}
