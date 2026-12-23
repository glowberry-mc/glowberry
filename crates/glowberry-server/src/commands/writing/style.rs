//! NBT read with `interpret` can supply arbitrary fields. Check the style
//! before applying it to the resolved component or any of its siblings.

use std::borrow::Cow;

use glowberry_data::{EntityTypeId, ItemId, StaticRegistry, SyncedRegistry};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{codec::valid_identifier, text::parse_color};
use uuid::Uuid;

use super::{Failure::Invalid, Resolved, arguments::normalise_id};

/// Puts each part of a style in its saved form. `lenient` drops what is no
/// good in place of refusing the lot.
pub(super) fn validate(fields: &mut Compound, lenient: bool) -> Resolved<()> {
    let mut bad = Vec::new();
    for (key, value) in fields.iter_mut() {
        match canonical(key, value) {
            Err(_) if lenient => bad.push(key.to_owned()),
            result => result?,
        }
    }
    for key in bad {
        fields.remove(&key);
    }
    Ok(())
}

fn canonical(key: &str, value: &mut Tag) -> Resolved<()> {
    match key {
        "bold" | "italic" | "underlined" | "strikethrough" | "obfuscated" | "interpret" => {
            *value = value.as_bool().ok_or(Invalid)?.into();
        }
        "color" => {
            if let Cow::Owned(hex) = value.as_str().and_then(parse_color).ok_or(Invalid)? {
                *value = Tag::string(hex);
            }
        }
        "shadow_color" => {
            // The saved form always uses a packed ARGB integer.
            let color = if let Some(color) = value.as_int() {
                color
            } else {
                let [r, g, b, a] = four_numbers(value)
                    .ok_or(Invalid)?
                    .map(|v| (v * 255.0).floor() as i32);
                (a << 24) | (r << 16) | (g << 8) | b
            };
            *value = Tag::Int(color);
        }
        "insertion" if value.as_str().is_none() => return Err(Invalid),
        "font" if !value.as_str().is_some_and(valid_identifier) => return Err(Invalid),
        "click_event" if !value.as_compound().is_some_and(click) => return Err(Invalid),
        _ => {}
    }
    Ok(())
}

fn four_numbers(tag: &Tag) -> Option<[f32; 4]> {
    let number = |i: usize| match tag {
        Tag::List(values) if values.len() == 4 => values[i].as_float(),
        Tag::IntArray(values) if values.len() == 4 => Some(values[i] as f32),
        Tag::ByteArray(values) if values.len() == 4 => Some(values[i] as f32),
        Tag::LongArray(values) if values.len() == 4 => Some(values[i] as f32),
        _ => None,
    };
    Some([number(0)?, number(1)?, number(2)?, number(3)?])
}

fn click(event: &Compound) -> bool {
    match event.str("action") {
        Some("run_command" | "suggest_command") => event.str("command").is_some_and(|command| {
            !command
                .chars()
                .any(|c| c < ' ' || c == '\u{7f}' || c == '§')
        }),
        Some("change_page") => event.int("page").is_some_and(|page| page > 0),
        Some("copy_to_clipboard") => event.str("value").is_some(),
        Some("open_url") => event.str("url").is_some_and(|url| {
            url.split_once(':').is_some_and(|(scheme, rest)| {
                (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                    && !rest.is_empty()
                    && !rest.contains(char::is_whitespace)
            })
        }),
        Some("show_dialog") => match event.get("dialog") {
            Some(Tag::String(id)) => SyncedRegistry::get("minecraft:dialog")
                .is_some_and(|r| r.id_of(&normalise_id(id)).is_some()),
            Some(Tag::Compound(dialog)) => {
                dialog.str("type").is_some_and(|kind| {
                    StaticRegistry::get("minecraft:dialog_type")
                        .is_some_and(|r| r.id_of(&normalise_id(kind)).is_some())
                }) && matches!(
                    dialog.get("title"),
                    Some(Tag::String(_) | Tag::List(_) | Tag::Compound(_))
                )
            }
            _ => false,
        },
        Some("custom") => event.str("id").is_some_and(valid_identifier),
        _ => false,
    }
}

/// Validate the event and return the nested component for normal resolution.
pub(super) fn hover_text(fields: &mut Compound) -> Resolved<Option<&mut Tag>> {
    let Some(hover) = fields.get_mut("hover_event") else {
        return Ok(None);
    };
    let event = hover.as_compound_mut().ok_or(Invalid)?;
    match event.str("action") {
        Some("show_text") => event.get_mut("value").map(Some).ok_or(Invalid),
        Some("show_item") => {
            let id = event.str("id").and_then(ItemId::from_name).ok_or(Invalid)?;
            if id.0 == 0
                || event
                    .get("count")
                    .is_some_and(|n| !matches!(n.as_int(), Some(1..=99)))
                || event
                    .get("components")
                    .is_some_and(|v| v.as_compound().is_none())
            {
                return Err(Invalid);
            }
            Ok(None)
        }
        Some("show_entity") => {
            event
                .str("id")
                .and_then(EntityTypeId::from_name)
                .ok_or(Invalid)?;
            let uuid = event.get("uuid").ok_or(Invalid)?;
            if four_numbers(uuid).is_none()
                && !uuid.as_str().is_some_and(|s| Uuid::try_parse(s).is_ok())
            {
                return Err(Invalid);
            }
            Ok(event.get_mut("name"))
        }
        _ => Err(Invalid),
    }
}
