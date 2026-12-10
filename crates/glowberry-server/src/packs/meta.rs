//! `pack.mcmeta`, read the way 26.3 reads a data pack's.

use glowberry_data::{DATA_PACK_VERSION, packs::experiment_packs};
use regex_syntax::ast::{ErrorKind, parse::Parser};
use serde_json::Value;

/// A pack format: a major and a minor version.
type Format = (i32, i32);
const CURRENT: Format = (DATA_PACK_VERSION.0 as i32, DATA_PACK_VERSION.1 as i32);

/// The last data format written before formats had a minor version. A range
/// that reaches it must still carry the fields those versions read.
const LAST_LEGACY_FORMAT: i32 = 81;

/// The only feature flag a Glowberry world has.
pub const VANILLA_FLAG: &str = "vanilla";

/// Feature flags live in the minecraft namespace, which may be implicit.
pub fn feature_id(flag: &str) -> Option<&str> {
    let (namespace, name) = resource_location(flag)?;
    (namespace == "minecraft").then_some(name)
}

fn resource_location(value: &str) -> Option<(&str, &str)> {
    let (namespace, path) = value.split_once(':').unwrap_or(("", value));
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b);
    if !namespace.bytes().all(allowed) || !path.bytes().all(|b| allowed(b) || b == b'/') {
        return None;
    }
    let namespace = if namespace.is_empty() {
        "minecraft"
    } else {
        namespace
    };
    Some((namespace, path))
}
#[derive(Debug, PartialEq, Eq)]
pub struct Meta {
    pub compatibility: Compatibility,
    /// Overlay directories whose range holds this version, in the order the
    /// pack lists them. A later one wins over an earlier one and the root.
    pub overlays: Vec<String>,
    /// Feature flags the pack asks for beyond `minecraft:vanilla`.
    pub features: Vec<String>,
    pub filters: Vec<Filter>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Filter {
    pub namespace: Option<Box<str>>,
    pub path: Option<Box<str>>,
}

/// How a pack's declared range sits against this version's format. Vanilla
/// loads a pack whatever the answer and only labels it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    TooOld,
    TooNew,
    /// The range didn't parse, so only the description was read.
    Unknown,
}

/// Reads a `pack.mcmeta`. An error means vanilla wouldn't list the pack.
pub fn parse(text: &str) -> Result<Meta, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let pack = root
        .get("pack")
        .filter(|pack| pack.is_object())
        .ok_or("it has no pack section")?;
    if !pack.get("description").is_some_and(component) {
        return Err("its pack description isn't a text component".into());
    }
    // A range vanilla can't read doesn't hide the pack: it falls back to the
    // description alone and calls the pack's version unknown.
    let compatibility = match Fields::read(pack, "pack_format", "supported_formats")
        .and_then(|fields| fields.range("the pack", true, false, "supported_formats"))
    {
        Ok((_, max)) if max < CURRENT => Compatibility::TooOld,
        Ok((min, _)) if CURRENT < min => Compatibility::TooNew,
        Ok(_) => Compatibility::Compatible,
        Err(_) => Compatibility::Unknown,
    };

    let features = match root.get("features") {
        None => Vec::new(),
        Some(section) => features(section)?,
    };
    let overlays = match root.get("overlays") {
        None => Vec::new(),
        Some(section) => overlays(section)?,
    };
    // Vanilla logs a filter it can't read and carries on without it.
    let filters = root
        .get("filter")
        .map_or_else(Vec::new, |section| filters(section).unwrap_or_default());
    Ok(Meta {
        compatibility,
        overlays,
        features,
        filters,
    })
}

fn features(section: &Value) -> Result<Vec<String>, String> {
    let enabled = section
        .get("enabled")
        .and_then(Value::as_array)
        .ok_or("its features section has no list of enabled flags")?;
    let mut requested = Vec::new();
    for entry in enabled {
        let raw = entry
            .as_str()
            .ok_or("a feature flag must be a resource location")?;
        match feature_id(raw) {
            Some(VANILLA_FLAG) => {}
            Some(flag) if experiment_packs().any(|known| known == flag) => {
                requested.push(format!("minecraft:{flag}"));
            }
            _ => return Err(format!("unknown feature flag {raw}")),
        }
    }
    Ok(requested)
}

fn filters(section: &Value) -> Option<Vec<Filter>> {
    section
        .get("block")?
        .as_array()?
        .iter()
        .map(|entry| {
            let entry = entry.as_object()?;
            let pattern = |key| match entry.get(key).filter(|value| !value.is_null()) {
                None => Some(None),
                Some(value) => {
                    let value = value.as_str()?;
                    // Java also accepts constructs such as lookaround and quoted
                    // literals. Keep those for the conservative startup policy.
                    if let Err(error) = Parser::new().parse(value)
                        && !value.contains('\\')
                        && !value.contains("(?")
                        && matches!(
                            error.kind(),
                            ErrorKind::ClassUnclosed
                                | ErrorKind::ClassRangeInvalid
                                | ErrorKind::GroupUnclosed
                                | ErrorKind::GroupUnopened
                                | ErrorKind::RepetitionCountInvalid
                                | ErrorKind::RepetitionCountDecimalEmpty
                                | ErrorKind::RepetitionCountUnclosed
                                | ErrorKind::RepetitionMissing
                        )
                    {
                        return None;
                    }
                    Some(Some(value.into()))
                }
            };
            Some(Filter {
                namespace: pattern("namespace")?,
                path: pattern("path")?,
            })
        })
        .collect()
}

fn optional<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|value| !value.is_null())
}

/// The description uses the same JSON shapes as chat. Only acceptance
/// matters here, since the startup report doesn't use the formatted text.
fn component(value: &Value) -> bool {
    let string = |key| value.get(key).is_some_and(Value::is_string);
    let components = |array: &Value| {
        array
            .as_array()
            .is_some_and(|items| !items.is_empty() && items.iter().all(component))
    };
    if value.is_string() || components(value) {
        return true;
    }
    if !value.is_object() || !optional(value, "extra").is_none_or(components) {
        return false;
    }
    let boolean = |key| optional(value, key).is_none_or(Value::is_boolean);
    if ![
        "bold",
        "italic",
        "underlined",
        "strikethrough",
        "obfuscated",
    ]
    .into_iter()
    .all(boolean)
        || !optional(value, "color").is_none_or(|color| color.as_str().is_some_and(component_color))
        || !optional(value, "insertion").is_none_or(Value::is_string)
        || !optional(value, "font").is_none_or(component_location)
        || !optional(value, "shadow_color").is_none_or(|color| {
            major(color).is_some()
                || color
                    .as_array()
                    .is_some_and(|rgba| rgba.len() == 4 && rgba.iter().all(Value::is_number))
        })
        || !optional(value, "hover_event").is_none_or(|event| {
            match event.get("action").and_then(Value::as_str) {
                Some("show_text") => event.get("value").is_some_and(component),
                Some("show_item") => event.get("id").is_some_and(component_location),
                Some("show_entity") => {
                    event.get("id").is_some_and(component_location)
                        && event
                            .get("uuid")
                            .is_some_and(|id| id.is_string() || id.is_array())
                        && optional(event, "name").is_none_or(component)
                }
                _ => false,
            }
        })
        || !optional(value, "click_event").is_none_or(|event| {
            match event.get("action").and_then(Value::as_str) {
                Some("open_url") => event.get("url").is_some_and(Value::is_string),
                Some("run_command" | "suggest_command") => {
                    event.get("command").is_some_and(Value::is_string)
                }
                Some("change_page") => event.get("page").is_some_and(|page| major(page).is_some()),
                Some("copy_to_clipboard") => event.get("value").is_some_and(Value::is_string),
                Some("show_dialog") => event
                    .get("dialog")
                    .is_some_and(|dialog| dialog.is_object() || component_location(dialog)),
                Some("custom") => event.get("id").is_some_and(component_location),
                _ => false,
            }
        })
    {
        return false;
    }
    let contents = |kind| match kind {
        "text" | "keybind" => string(kind),
        "translate" => {
            string(kind)
                && optional(value, "fallback").is_none_or(Value::is_string)
                && optional(value, "with").is_none_or(|args| {
                    args.as_array().is_some_and(|args| {
                        args.iter()
                            .all(|arg| arg.is_number() || arg.is_boolean() || component(arg))
                    })
                })
        }
        "selector" => string(kind) && optional(value, "separator").is_none_or(component),
        "score" => value.get(kind).is_some_and(|score| {
            ["name", "objective"]
                .into_iter()
                .all(|key| score.get(key).is_some_and(Value::is_string))
        }),
        "nbt" => {
            string(kind)
                && (string("block")
                    || string("entity")
                    || value.get("storage").is_some_and(component_location))
                && optional(value, "separator").is_none_or(component)
                && boolean("interpret")
        }
        "object" => match value.get(kind).and_then(Value::as_str) {
            Some("atlas") => {
                value.get("sprite").is_some_and(component_location)
                    && optional(value, "atlas").is_none_or(component_location)
            }
            Some("player") => {
                value
                    .get("player")
                    .is_some_and(|player| player.is_string() || player.is_object())
                    && boolean("hat")
            }
            _ => false,
        },
        _ => false,
    };
    match optional(value, "type") {
        Some(kind) => kind.as_str().is_some_and(contents),
        None => [
            "text",
            "translate",
            "keybind",
            "selector",
            "score",
            "nbt",
            "object",
        ]
        .into_iter()
        .any(contents),
    }
}

fn component_location(value: &Value) -> bool {
    value.as_str().and_then(resource_location).is_some()
}

fn component_color(color: &str) -> bool {
    color
        .strip_prefix('#')
        .is_some_and(|hex| hex.len() <= 6 && u32::from_str_radix(hex, 16).is_ok())
        || matches!(
            color,
            "black"
                | "dark_blue"
                | "dark_green"
                | "dark_aqua"
                | "dark_red"
                | "dark_purple"
                | "gold"
                | "gray"
                | "dark_gray"
                | "blue"
                | "green"
                | "aqua"
                | "red"
                | "light_purple"
                | "yellow"
                | "white"
        )
}

/// The overlay directories that apply to this version. One bad entry makes
/// the whole section, and with it the pack, unreadable.
fn overlays(section: &Value) -> Result<Vec<String>, String> {
    let entries = section
        .get("entries")
        .and_then(Value::as_array)
        .ok_or("its overlays section has no entries")?;
    let mut parsed = Vec::with_capacity(entries.len());
    for entry in entries {
        let directory = entry
            .get("directory")
            .and_then(Value::as_str)
            .filter(|name| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
            .ok_or("an overlay has no usable directory name")?;
        // An overlay has no `pack_format`; `formats` is its legacy field.
        let fields = Fields::read(entry, "", "formats")?;
        parsed.push((directory, fields));
    }
    // If any overlay reaches the old formats, each must carry the old field,
    // or those versions would read only some of them.
    let needs_legacy = parsed
        .iter()
        .filter_map(|(_, fields)| fields.lowest_major())
        .any(|major| major <= LAST_LEGACY_FORMAT);
    let mut active = Vec::new();
    for (directory, fields) in parsed {
        if fields.min.is_none() && fields.max.is_none() && fields.legacy.is_none() {
            continue;
        }
        let context = format!("overlay {directory}");
        let (min, max) = fields.range(&context, false, needs_legacy, "formats")?;
        if (min..=max).contains(&CURRENT) {
            active.push(directory.to_owned());
        }
    }
    Ok(active)
}

/// The version fields of a pack or of one overlay.
struct Fields {
    min: Option<Format>,
    max: Option<Format>,
    /// `pack_format`.
    main: Option<i32>,
    /// `supported_formats`, or an overlay's `formats`.
    legacy: Option<(i32, i32)>,
}

impl Fields {
    fn read(json: &Value, main_key: &str, legacy_key: &str) -> Result<Self, String> {
        let bad = |key: &str| format!("{key} isn't a format");
        Ok(Self {
            min: optional(json, "min_format")
                .map(|value| format(value, 0).ok_or_else(|| bad("min_format")))
                .transpose()?,
            max: optional(json, "max_format")
                .map(|value| format(value, i32::MAX).ok_or_else(|| bad("max_format")))
                .transpose()?,
            main: optional(json, main_key)
                .map(|value| major(value).ok_or_else(|| bad(main_key)))
                .transpose()?,
            legacy: optional(json, legacy_key)
                .map(|value| major_range(value).ok_or_else(|| bad(legacy_key)))
                .transpose()?,
        })
    }

    fn lowest_major(&self) -> Option<i32> {
        let min = self.min.map(|(major, _)| major);
        let legacy = self.legacy.map(|(low, _)| low);
        min.into_iter().chain(legacy).min()
    }

    /// The range of formats declared, by 26.3's rules. `main_field` says
    /// whether this is a pack, which has a `pack_format`, and `needs_legacy`
    /// whether the old field is required whatever the range.
    fn range(
        &self,
        context: &str,
        main_field: bool,
        needs_legacy: bool,
        legacy_key: &str,
    ) -> Result<(Format, Format), String> {
        let main_within = |low: i32, high: i32| match self.main {
            Some(main) if !(low..=high).contains(&main) => Err(format!(
                "{context} supports formats {low} to {high} but its main format is {main}"
            )),
            Some(main) if main < 15 => Err(format!(
                "{context} can't span several formats from one older than 15"
            )),
            _ => Ok(()),
        };
        let main_required = |low: i32, high: i32| {
            if main_field && self.main.is_none() {
                return Err(format!(
                    "{context} reaches formats that need a pack_format field"
                ));
            }
            main_within(low, high)
        };
        if needs_legacy && self.legacy.is_none() {
            return Err(format!("{context} is missing {legacy_key}"));
        }
        match (self.min, self.max, self.legacy) {
            (Some(_), None, _) | (None, Some(_), _) => Err(format!(
                "{context} must give both min_format and max_format"
            )),
            (Some(min), Some(max), _) if min > max => {
                Err(format!("{context} has a min_format above its max_format"))
            }
            (Some(min), Some(max), legacy) if min.0 > LAST_LEGACY_FORMAT && !needs_legacy => {
                if legacy.is_some() {
                    return Err(format!(
                        "{context} uses {legacy_key}, which formats above \
                         {LAST_LEGACY_FORMAT} no longer allow"
                    ));
                }
                main_within(min.0, max.0)?;
                Ok((min, max))
            }
            (Some(min), Some(max), legacy) => {
                let (low, high) = legacy.ok_or_else(|| {
                    format!(
                        "{context} reaches format {} and so needs {legacy_key}",
                        min.0
                    )
                })?;
                if low != min.0 || (high != max.0 && high != LAST_LEGACY_FORMAT) {
                    return Err(format!(
                        "{context} gives a {legacy_key} that disagrees with its \
                         min_format and max_format"
                    ));
                }
                main_required(min.0, max.0)?;
                Ok((min, max))
            }
            (None, None, Some((_, high))) if high > LAST_LEGACY_FORMAT => Err(format!(
                "{context} supports formats above {LAST_LEGACY_FORMAT} without \
                 min_format and max_format"
            )),
            (None, None, Some((low, high))) => {
                main_required(low, high)?;
                Ok(((low, 0), (high, 0)))
            }
            (None, None, None) => match self.main.filter(|_| main_field) {
                Some(main) if main > LAST_LEGACY_FORMAT => Err(format!(
                    "{context} names format {main} without min_format and max_format"
                )),
                Some(main) => Ok(((main, 0), (main, 0))),
                None => Err(format!("{context} gives no format")),
            },
        }
    }
}

fn major(value: &Value) -> Option<i32> {
    let number = value.as_f64()?.trunc();
    (f64::from(i32::MIN)..=f64::from(i32::MAX))
        .contains(&number)
        .then_some(number as i32)
}

/// A format: a major version, or a list of a major and a minor one. A bare
/// major stands for its first minor as a minimum and its last as a maximum.
fn format(value: &Value, default_minor: i32) -> Option<Format> {
    match value {
        Value::Array(parts) if !parts.is_empty() && parts.len() <= 256 => {
            let mut parts = parts.iter().map(major);
            let first = parts.next()??;
            let second = parts.next().unwrap_or(Some(default_minor))?;
            parts.all(|part| part.is_some()).then_some((first, second))
        }
        other => major(other).map(|major| (major, default_minor)),
    }
}

/// A range of majors: one number, a pair, or `min_inclusive` and `max_inclusive`.
fn major_range(value: &Value) -> Option<(i32, i32)> {
    let (low, high) = match value {
        Value::Array(pair) if pair.len() == 2 => (major(&pair[0])?, major(&pair[1])?),
        Value::Object(range) => (
            major(range.get("min_inclusive")?)?,
            major(range.get("max_inclusive")?)?,
        ),
        other => {
            let single = major(other)?;
            (single, single)
        }
    };
    (low <= high).then_some((low, high))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compatibility(pack: &str) -> Compatibility {
        parse(&format!(r#"{{"pack": {{"description": "", {pack}}}}}"#))
            .unwrap()
            .compatibility
    }

    /// The outcomes 26.3's pack codec gives for these declarations.
    #[test]
    fn format_ranges_follow_vanilla() {
        use Compatibility::*;
        let (major, _) = DATA_PACK_VERSION;
        let now = format!(r#""min_format": {major}, "max_format": {major}"#);
        assert_eq!(compatibility(&now), Compatible);
        assert_eq!(
            compatibility(&format!(r#"{now}, "pack_format": {major}"#)),
            Compatible
        );
        // A bare maximum covers every minor of its major; a pair doesn't.
        assert_eq!(
            compatibility(r#""min_format": [94, 1], "max_format": 9999"#),
            Compatible
        );
        assert_eq!(
            compatibility(&format!(
                r#""min_format": {major}, "max_format": [{major}, 0]"#
            )),
            Compatible
        );
        assert_eq!(
            compatibility(r#""min_format": 88, "max_format": [94, 1]"#),
            TooOld
        );
        assert_eq!(
            compatibility(r#""min_format": [9000, 2], "max_format": 9001"#),
            TooNew
        );
        // Before minors a pack names one format, or a range with it inside.
        assert_eq!(compatibility(r#""pack_format": 48"#), TooOld);
        assert_eq!(
            compatibility(r#""pack_format": 48, "supported_formats": [48, 81]"#),
            TooOld
        );
        assert_eq!(
            compatibility(
                r#""pack_format": 48, "supported_formats": {"min_inclusive": 48, "max_inclusive": 81}, "min_format": 48, "max_format": 9999"#
            ),
            Compatible
        );
        // What the codec rejects leaves the pack listed, its version unknown.
        for broken in [
            r#""pack_format": 121"#.to_owned(),
            format!(r#""min_format": {major}"#),
            format!(r#"{now}, "supported_formats": [{major}, {major}]"#),
            format!(r#"{now}, "pack_format": 48"#),
            r#""min_format": 48, "max_format": 9999"#.to_owned(),
            r#""min_format": 48, "max_format": 9999, "supported_formats": [48, 81]"#.to_owned(),
            r#""pack_format": 48, "supported_formats": [48, 94]"#.to_owned(),
            r#""supported_formats": [48, 81]"#.to_owned(),
            r#""min_format": 130, "max_format": 125"#.to_owned(),
            r#""unrelated": 1"#.to_owned(),
        ] {
            assert_eq!(compatibility(&broken), Unknown, "{broken}");
        }
    }

    #[test]
    fn unreadable_metadata_hides_the_pack() {
        assert!(parse("{").is_err());
        assert!(parse(r#"{"description": "no pack section"}"#).is_err());
        assert!(parse(r#"{"pack": {"pack_format": 48}}"#).is_err());
        assert!(parse(r#"{"pack": {"description": ""}, "features": {}}"#).is_err());
        assert!(
            parse(r#"{"pack": {"description": ""}, "overlays": {"entries": [{"directory": "a/b", "min_format": 1, "max_format": 2}]}}"#)
                .is_err()
        );
    }

    #[test]
    fn descriptions_and_optional_formats_follow_vanilla() {
        let (major, _) = DATA_PACK_VERSION;
        let valid = format!(
            "\u{feff}{{\"pack\":{{\"description\":[\"Example\",{{\"translate\":\"key\",\"with\":[3,true]}}],\"min_format\":{major}.0,\"max_format\":{major}.0,\"supported_formats\":null}}}}"
        );
        assert_eq!(
            parse(&valid).unwrap().compatibility,
            Compatibility::Compatible
        );
        for description in ["{}", "[]", "3", r#"{"text":"example","extra":[{}]}"#] {
            let metadata = format!(r#"{{"pack":{{"description":{description}}}}}"#);
            assert!(parse(&metadata).is_err(), "{description}");
        }
        assert_eq!(
            compatibility(r#""min_format":2147483648,"max_format":2147483648"#),
            Compatibility::Unknown
        );
        assert_eq!(compatibility(r#""pack_format":-1"#), Compatibility::TooOld);
    }

    #[test]
    fn invalid_filter_sections_are_ignored_as_a_unit() {
        for block in [
            r#"[{"namespace":"minecraft"},{"path":"["}]"#,
            r#"[{"namespace":7}]"#,
            r#"[null]"#,
        ] {
            let metadata =
                format!(r#"{{"pack":{{"description":"Example"}},"filter":{{"block":{block}}}}}"#);
            assert!(parse(&metadata).unwrap().filters.is_empty(), "{block}");
        }
        let valid = r#"{"pack":{"description":"Example"},"filter":{"block":[{"namespace":null,"path":"(?=worldgen/)worldgen/.*"}]}}"#;
        assert_eq!(parse(valid).unwrap().filters.len(), 1);
    }

    #[test]
    fn overlays_apply_by_range() {
        let (major, _) = DATA_PACK_VERSION;
        let meta = parse(&format!(
            r#"{{
                "pack": {{"description": "", "min_format": {major}, "max_format": {major}}},
                "features": {{"enabled": ["minecraft:vanilla", "minecraft:trade_rebalance"]}},
                "filter": {{"block": [{{"namespace": "minecraft"}}, {{"path": "recipe/.*"}}]}},
                "overlays": {{"entries": [
                    {{"directory": "old", "min_format": 82, "max_format": [{major}, 0]}},
                    {{"directory": "unknown"}},
                    {{"directory": "now", "min_format": [{major}, 0], "max_format": {major}}},
                    {{"directory": "next", "min_format": {next}, "max_format": {next}}}
                ]}}
            }}"#,
            next = major + 1,
        ))
        .unwrap();
        assert_eq!(meta.overlays, ["old", "now"]);
        assert_eq!(meta.features, ["minecraft:trade_rebalance"]);
        assert_eq!(meta.filters.len(), 2);

        // One overlay that reaches the old formats makes `formats` compulsory
        // for all of them.
        let mixed = r#"{"pack": {"description": ""}, "overlays": {"entries": [
            {"directory": "a", "formats": [48, 81], "min_format": 48, "max_format": 90},
            {"directory": "b", "min_format": 94, "max_format": 9999}
        ]}}"#;
        assert!(parse(mixed).is_err());
    }
}
