//! Text in an entry: what is written out, translated or a key binding, with
//! its style. Text that has to be looked up, such as a selector or a score,
//! has nobody to look it up for in a registry and is refused.

use serde_json::{Map, Value};

use super::{Read, Reader, Shape, entry, full_id, number, short, within};

const FLAGS: [&str; 5] = [
    "bold",
    "italic",
    "underlined",
    "strikethrough",
    "obfuscated",
];
const COLOURS: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];

pub(super) fn text(reader: &mut Reader, value: &Value) -> Read {
    match value {
        Value::String(_) => Ok(value.clone()),
        // The first of a list carries the rest.
        Value::Array(parts) => {
            let mut parts = parts.iter().map(|part| text(reader, part));
            let first = parts.next().ok_or("expected text, got an empty list")??;
            let rest: Vec<_> = parts.collect::<Result<_, _>>()?;
            if rest.is_empty() {
                return Ok(first);
            }
            let mut first = match first {
                Value::Object(fields) => fields,
                plain => Map::from_iter([("text".to_owned(), plain)]),
            };
            match first.get_mut("extra") {
                Some(Value::Array(extra)) => extra.extend(rest),
                _ => drop(first.insert("extra".to_owned(), rest.into())),
            }
            Ok(first.into())
        }
        Value::Object(fields) => object(reader, fields),
        _ => Err(format!("expected text, got {}", short(value))),
    }
}

fn object(reader: &mut Reader, fields: &Map<String, Value>) -> Read {
    let Value::Object(mut read) = style_fields(reader, fields)? else {
        unreachable!("a style is an object");
    };
    let string = |key: &str| {
        let value = &fields[key];
        match value.as_str() {
            Some(text) => Ok(Value::from(text)),
            None => Err(format!("{key}: expected a string, got {}", short(value))),
        }
    };
    let kind = ["text", "translate", "keybind"];
    let Some(kind) = kind.into_iter().find(|kind| fields.contains_key(*kind)) else {
        return Err(format!(
            "expected text, translate or keybind, got {}",
            short(&fields.clone().into())
        ));
    };
    read.insert(kind.to_owned(), string(kind)?);
    if kind == "translate" {
        if fields.contains_key("fallback") {
            read.insert("fallback".to_owned(), string("fallback")?);
        }
        if let Some(args) = fields.get("with") {
            let args = args.as_array().ok_or("with: expected a list")?;
            let args = args.iter().map(|arg| match arg {
                Value::Bool(_) | Value::Number(_) => Ok(arg.clone()),
                _ => text(reader, arg),
            });
            let args: Vec<_> = args
                .collect::<Result<_, _>>()
                .map_err(|problem: String| within("with", &problem))?;
            read.insert("with".to_owned(), args.into());
        }
    }
    if let Some(extra) = fields.get("extra") {
        let parts = extra.as_array().filter(|parts| !parts.is_empty());
        let parts = parts.ok_or("extra: expected a list that isn't empty")?;
        let parts: Vec<_> = parts
            .iter()
            .map(|part| text(reader, part))
            .collect::<Result<_, _>>()
            .map_err(|problem: String| within("extra", &problem))?;
        read.insert("extra".to_owned(), parts.into());
    }
    if read.len() == 1
        && let Some(plain) = read.remove("text")
    {
        return Ok(plain);
    }
    Ok(read.into())
}

pub(super) fn style(reader: &mut Reader, value: &Value) -> Read {
    style_fields(reader, value.as_object().ok_or("expected an object")?)
}

fn style_fields(reader: &mut Reader, fields: &Map<String, Value>) -> Read {
    let mut read = Map::new();
    for (key, value) in fields {
        let part = match key.as_str() {
            flag if FLAGS.contains(&flag) => value.as_bool().map(Value::from),
            "insertion" => value.as_str().map(Value::from),
            "color" => value
                .as_str()
                .filter(|colour| is_colour(colour))
                .map(Value::from),
            "shadow_color" => match value.as_array() {
                Some(parts) if parts.len() == 4 && parts.iter().all(Value::is_number) => {
                    // Vanilla packs RGBA fractions into ARGB before sending the style.
                    let [r, g, b, a] = std::array::from_fn(|i| {
                        let channel = parts[i].as_f64().unwrap() as f32;
                        (channel * 255.).floor() as i32 as u8
                    });
                    Some(i32::from_be_bytes([a, r, g, b]).into())
                }
                None if value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) => {
                    Some(value.clone())
                }
                _ => None,
            },
            "font" => full_id(value).ok().map(Value::from),
            "click_event" => {
                let event = click(reader, value).map_err(|problem| within(key, &problem))?;
                Some(event)
            }
            "hover_event" => {
                let event = hover(reader, value).map_err(|problem| within(key, &problem))?;
                Some(event)
            }
            _ => continue,
        };
        let part = part.ok_or_else(|| format!("{key}: {} isn't one", short(value)))?;
        read.insert(key.clone(), part);
    }
    Ok(read.into())
}

fn is_colour(colour: &str) -> bool {
    COLOURS.contains(&colour)
        || colour.strip_prefix('#').is_some_and(|hex| {
            (1..=6).contains(&hex.len()) && hex.bytes().all(|digit| digit.is_ascii_hexdigit())
        })
}

/// What a click does, which a dialog's buttons share. `action` names it in
/// text and `type` in a dialog.
fn click(reader: &mut Reader, value: &Value) -> Read {
    let event = value.as_object().ok_or("expected an object")?;
    let action = event.get("action").and_then(Value::as_str);
    let action = action.ok_or("action is missing")?;
    let mut read = event_fields(reader, action, event)?;
    read.insert("action".to_owned(), action.into());
    Ok(read.into())
}

/// The fields of a click event besides its name.
pub(super) fn event_fields(
    reader: &mut Reader,
    action: &str,
    event: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let (key, good) = match action {
        "run_command" | "suggest_command" => ("command", is_command as fn(&str) -> bool),
        "copy_to_clipboard" => ("value", (|_: &str| true) as _),
        "open_url" => ("url", is_url as _),
        "custom" => ("id", (|id: &str| full_id(&id.into()).is_ok()) as _),
        "show_dialog" => {
            let dialog = event.get("dialog").ok_or("dialog is missing")?;
            let dialog = super::dialog::shown(reader, dialog)
                .map_err(|problem| within("dialog", &problem))?;
            return Ok(Map::from_iter([("dialog".to_owned(), dialog)]));
        }
        "change_page" => {
            let page = event.get("page").ok_or("page is missing")?;
            let page = reader.shape(page, Shape::Whole(1, i32::MAX.into()))?;
            return Ok(Map::from_iter([("page".to_owned(), page)]));
        }
        _ => return Err(format!("{action} isn't something a click can do here")),
    };
    let value = event.get(key).ok_or_else(|| format!("{key} is missing"))?;
    let known = value.as_str().filter(|value| good(value));
    let known = known.ok_or_else(|| format!("{key}: {} isn't one", short(value)))?;
    let known = if action == "custom" {
        full_id(&known.into())?
    } else {
        known.to_owned()
    };
    let mut read = Map::from_iter([(key.to_owned(), known.into())]);
    if action == "custom"
        && let Some(payload) = event.get("payload")
    {
        read.insert("payload".to_owned(), payload.clone());
    }
    Ok(read)
}

pub(super) fn is_command(command: &str) -> bool {
    !command
        .chars()
        .any(|c| c < ' ' || c == '\u{7f}' || c == '§')
}

fn is_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if !["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return false;
    }
    // Java accepts opaque URIs and registry authorities as well as host names.
    let (body, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    if body.is_empty() || !uri_part(fragment, true) {
        return false;
    }
    if !body.starts_with('/') {
        return uri_part(body, true);
    }
    let (path, query) = body.split_once('?').unwrap_or((body, ""));
    let path = if let Some(after) = path.strip_prefix("//") {
        let end = after.find('/').unwrap_or(after.len());
        if rest == "//" || !authority(&after[..end]) {
            return false;
        }
        &after[end..]
    } else {
        path
    };
    uri_part(path, false) && uri_part(query, true)
}

fn uri_part(part: &str, brackets: bool) -> bool {
    let mut chars = part.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            if !(0..2).all(|_| chars.next().is_some_and(|c| c.is_ascii_hexdigit())) {
                return false;
            }
        } else if !(c.is_ascii_alphanumeric()
            || "-._~:/?@!$&'()*+,;=".contains(c)
            || brackets && "[]".contains(c)
            || !c.is_ascii() && !c.is_control() && !c.is_whitespace())
        {
            return false;
        }
    }
    true
}

fn authority(part: &str) -> bool {
    if !part.contains('[') {
        return uri_part(part, false);
    }
    let (user, host) = part.split_once('@').unwrap_or(("", part));
    let Some((address, port)) = host.strip_prefix('[').and_then(|s| s.split_once(']')) else {
        return false;
    };
    let ip = if let Some((ip, scope)) = address.split_once('%') {
        if scope.is_empty()
            || !scope
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.".contains(&b))
        {
            return false;
        }
        ip
    } else {
        address
    };
    uri_part(user, false)
        && ip.parse::<std::net::Ipv6Addr>().is_ok()
        && (port.is_empty()
            || port.strip_prefix(':').is_some_and(|s| {
                s.is_empty() || s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<i32>().is_ok()
            }))
}

fn hover(reader: &mut Reader, value: &Value) -> Read {
    let event = value.as_object().ok_or("expected an object")?;
    let action = event.get("action").and_then(Value::as_str);
    let mut read = Map::new();
    match action {
        Some("show_text") => {
            let shown = event.get("value").ok_or("value is missing")?;
            let shown = text(reader, shown).map_err(|problem| within("value", &problem))?;
            read.insert("value".to_owned(), shown);
        }
        Some("show_item") => read = item(value)?,
        _ => return Err("only show_text and show_item are supported".to_owned()),
    }
    read.insert("action".to_owned(), action.into());
    Ok(read.into())
}

/// A stack to show, which can't have components of its own.
pub(super) fn item(value: &Value) -> Result<Map<String, Value>, String> {
    let stack = value.as_object().ok_or("expected an object")?;
    let id = entry("minecraft:item", stack.get("id").ok_or("id is missing")?)?;
    if id == "minecraft:air" {
        return Err("air can't be shown".to_owned());
    }
    if stack.contains_key("components") {
        return Err("an item's components aren't supported here".to_owned());
    }
    let mut read = Map::from_iter([("id".to_owned(), id.into())]);
    if let Some(count) = stack.get("count") {
        let count = number(count)?;
        if !(1.0..=99.0).contains(&count) {
            return Err(format!(
                "count: expected a number from 1 to 99, got {count}"
            ));
        }
        read.insert("count".to_owned(), (count as i64).into());
    }
    Ok(read)
}

#[test]
fn open_url_matches_vanilla() {
    for (url, accepted) in [
        ("https://%ZZ", false),
        ("https://a%", false),
        ("https://example.com#a#b", false),
        ("https://[bad", false),
        ("https://[::1]:bad", false),
        ("http://a/b[c]", false),
        ("https://", false),
        ("ftp://a", false),
        ("https://a b", false),
        ("https://example.com/a%20b", true),
        ("http://[::1]:80/a", true),
        ("http://[::1%eth0]", true),
        ("http://a?b[c]", true),
        ("https://é.com/あ", true),
        ("http://a:bad", true),
        ("HTTP://A", true),
        ("http:x", true),
        ("https:/foo", true),
    ] {
        assert_eq!(is_url(url), accepted, "{url}");
    }
}

#[test]
fn shadow_colours_are_packed_as_argb() {
    for (channels, expected) in [
        ([1., 0., 1., 1.], -65281),
        ([0.5, 0., 0., 0.5], 2139029504),
        ([0., 0., -0.01, 0.], 253),
        ([1e40, 0., 0., 0.], 16711680),
    ] {
        let value = serde_json::json!({"shadow_color": channels});
        let read = style(&mut Reader::default(), &value).unwrap();
        assert_eq!(read["shadow_color"], expected);
    }
}
