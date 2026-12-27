//! Only send fields we can validate. A malformed inline dialog disconnects the client.
use super::*;
use glowberry_nbt::Compound;

pub(super) struct Inline<'a>(pub &'a [u8]);

impl Clientbound for Inline<'_> {
    const ID: i32 = glowberry_data::packets::play::clientbound::SHOW_DIALOG;

    fn write(&self, out: &mut bytes::BytesMut) {
        out.put_varint(0);
        out.extend_from_slice(self.0);
    }
}

type Checked<T> = Result<T, &'static str>;

fn text(fields: &Compound, key: &str) -> Checked<Tag> {
    let mut value = fields.get(key).ok_or("Missing text component")?.clone();
    writing::command_text(&mut value).map_err(|_| "Invalid text component")?;
    check_clicks(&value)?;
    Ok(value)
}

// Text components may carry actions in a child, a separator or hover text.
fn check_clicks(value: &Tag) -> Checked<()> {
    match value {
        Tag::List(parts) => parts.iter().try_for_each(check_clicks),
        Tag::Compound(fields) => {
            if let Some(event) = fields.compound("click_event") {
                match event.str("action") {
                    Some("show_dialog") => {
                        registered(event.get("dialog").ok_or("Missing dialog")?)?;
                    }
                    Some("open_url") => web_link(event.str("url").ok_or("Missing URL")?)?,
                    _ => {}
                }
            }
            fields.iter().try_for_each(|(_, child)| check_clicks(child))
        }
        _ => Ok(()),
    }
}

fn web_link(url: &str) -> Checked<()> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("Invalid URL");
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || rest.contains(|c: char| c.is_whitespace() || c.is_control() || "\"<>\\^`{|}".contains(c))
        || rest.matches('#').count() > 1
        || rest.split('%').skip(1).any(|part| {
            !part
                .get(..2)
                .is_some_and(|hex| hex.bytes().all(|c| c.is_ascii_hexdigit()))
        })
    {
        return Err("Invalid URL");
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if rest[end..]
        .split(['?', '#'])
        .next()
        .unwrap()
        .contains(['[', ']'])
    {
        return Err("Invalid URL path");
    }
    let port = if let Some(literal) = authority.strip_prefix('[') {
        let (host, suffix) = literal.split_once(']').ok_or("Invalid IPv6 address")?;
        host.parse::<std::net::Ipv6Addr>()
            .map_err(|_| "Invalid IPv6 address")?;
        suffix
    } else {
        let host = authority.split(':').next().unwrap();
        if host.is_empty() || host.contains(['[', ']', '@']) {
            return Err("Invalid host");
        }
        &authority[host.len()..]
    };
    if !port.is_empty()
        && !port
            .strip_prefix(':')
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u16>().is_ok())
    {
        return Err("Invalid port");
    }
    Ok(())
}

fn kind(fields: &Compound) -> Checked<Cow<'_, str>> {
    fields.str("type").map(normalise_id).ok_or("Missing type")
}

fn width(fields: &Compound, out: &mut Compound, key: &str, default: i32) -> Checked<()> {
    if let Some(value) = fields.get(key) {
        let width = value
            .as_int()
            .filter(|v| (1..=1024).contains(v))
            .ok_or("Invalid width")?;
        if width != default {
            out.insert(key, width);
        }
    }
    Ok(())
}

fn button(value: &Tag) -> Checked<Tag> {
    let fields = value.as_compound().ok_or("Invalid button")?;
    let mut out = Compound::new();
    width(fields, &mut out, "width", 150)?;
    if fields.contains("tooltip") {
        out.insert("tooltip", text(fields, "tooltip")?);
    }
    if let Some(action) = fields.get("action") {
        let action = action.as_compound().ok_or("Invalid action")?;
        out.insert("action", click(action)?);
    }
    out.insert("label", text(fields, "label")?);
    Ok(Tag::compound(out))
}

fn click(action: &Compound) -> Checked<Compound> {
    let id = kind(action)?;
    let mut out = Compound::new();
    match id.as_ref() {
        "minecraft:show_dialog" => {
            out.insert(
                "dialog",
                registered(action.get("dialog").ok_or("Missing dialog")?)?,
            );
        }
        "minecraft:custom" | "minecraft:dynamic/custom" => {
            let raw = action.str("id").ok_or("Missing action id")?;
            let mut reader = Cursor::new(raw, 0);
            if arguments::parse_resource_location(&mut reader).is_err() || !reader.rest().is_empty()
            {
                return Err("Invalid action id");
            }
            out.insert("id", normalise_id(raw).into_owned());
            if action.contains("payload") || action.contains("additions") {
                return Err("Unsupported custom payload");
            }
        }
        "minecraft:dynamic/run_command" => {
            out.insert(
                "template",
                action
                    .str("template")
                    .filter(|t| functions::valid_template(t))
                    .ok_or("Invalid template")?,
            );
        }
        "minecraft:run_command" | "minecraft:suggest_command" => {
            let value = action.str("command").ok_or("Missing command")?;
            if value.chars().any(|ch| ch.is_control() || ch == '§') {
                return Err("Invalid command");
            }
            return Ok(out.with("type", id.as_ref()).with("command", value));
        }
        "minecraft:copy_to_clipboard" => {
            out.insert("value", action.str("value").ok_or("Missing value")?);
        }
        "minecraft:open_url" => {
            let url = action.str("url").ok_or("Missing URL")?;
            web_link(url)?;
            return Ok(out.with("type", id.as_ref()).with("url", url));
        }
        _ => return Err("Unsupported dialog action"),
    }
    Ok(out.with("type", id.as_ref()))
}

fn input(value: &Tag) -> Checked<Tag> {
    let fields = value.as_compound().ok_or("Invalid input")?;
    let id = kind(fields)?;
    let key = fields
        .str("key")
        .filter(|key| {
            !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .ok_or("Invalid input key")?;
    let mut out = Compound::new();
    match id.as_ref() {
        "minecraft:text" => {
            if let Some(initial) = fields.str("initial").filter(|v| !v.is_empty()) {
                out.insert("initial", initial);
            }
            if fields.contains("multiline") {
                return Err("Unsupported multiline input");
            }
        }
        "minecraft:boolean" => {
            if fields.bool("initial") == Some(true) {
                out.insert("initial", true);
            }
        }
        "minecraft:number_range" => {
            let number = |name| {
                fields
                    .get(name)
                    .and_then(Tag::as_float)
                    .filter(|v| v.is_finite())
                    .ok_or("Invalid range value")
            };
            let start = number("start")?;
            let end = number("end")?;
            if start >= end {
                return Err("Invalid range");
            }
            out.insert("start", start);
            out.insert("end", end);
            if fields.contains("step") {
                let step = number("step")?;
                if step <= 0.0 {
                    return Err("Invalid step");
                }
                out.insert("step", step);
            }
            if fields.contains("initial") {
                let initial = number("initial")?;
                if !(start..=end).contains(&initial) {
                    return Err("Invalid initial value");
                }
                out.insert("initial", initial);
            }
        }
        "minecraft:single_option" => {
            let options = fields
                .list("options")
                .filter(|v| !v.is_empty())
                .ok_or("Missing options")?;
            let mut choices = Vec::new();
            let mut selected = false;
            for option in options {
                let fields = option.as_compound().ok_or("Invalid option")?;
                let mut item = Compound::new();
                if fields.bool("initial") == Some(true) {
                    if selected {
                        return Err("Multiple initial options");
                    }
                    selected = true;
                    item.insert("initial", true);
                }
                if fields.contains("display") {
                    item.insert("display", text(fields, "display")?);
                }
                item.insert("id", fields.str("id").ok_or("Missing option id")?);
                choices.push(Tag::compound(item));
            }
            out.insert("options", Tag::list(choices));
        }
        _ => return Err("Unknown input type"),
    }
    if id != "minecraft:boolean" {
        width(fields, &mut out, "width", 200)?;
    }
    out.insert("label", text(fields, "label")?);
    if fields.bool("label_visible") == Some(false) {
        out.insert("label_visible", false);
    }
    out.insert("type", id.as_ref());
    out.insert("key", key);
    if id == "minecraft:text" {
        let limit = fields
            .get("max_length")
            .map_or(Some(32), Tag::as_int)
            .filter(|v| *v > 0)
            .ok_or("Invalid maximum length")?;
        if fields
            .str("initial")
            .is_some_and(|s| s.encode_utf16().count() > limit as usize)
        {
            return Err("Default text length exceeds allowed size");
        }
        if limit != 32 {
            out.insert("max_length", limit);
        }
    }
    Ok(Tag::compound(out))
}

fn message(value: &Tag) -> Checked<Tag> {
    let fields = value.as_compound().ok_or("Invalid dialog body")?;
    if kind(fields)? == "minecraft:item" {
        let item = fields
            .get("item")
            .and_then(Tag::as_compound)
            .ok_or("Missing item")?;
        let id = normalise_id(item.str("id").ok_or("Missing item id")?);
        if glowberry_data::ItemId::from_name(&id).is_none()
            || id == "minecraft:air"
            || item.contains("components")
        {
            return Err("Invalid or unsupported item");
        }
        let mut stack = Compound::new().with("id", id.as_ref());
        if item.contains("count") {
            let count = item
                .int("count")
                .filter(|n| (1..=99).contains(n))
                .ok_or("Invalid count")?;
            if count != 1 {
                stack.insert("count", count);
            }
        }
        return Ok(Tag::compound(
            Compound::new()
                .with("item", stack)
                .with("type", "minecraft:item"),
        ));
    }
    if kind(fields)? != "minecraft:plain_message" {
        return Err("Unsupported dialog body");
    }
    let mut out = Compound::new().with("contents", text(fields, "contents")?);
    width(fields, &mut out, "width", 200)?;
    Ok(Tag::compound(out.with("type", "minecraft:plain_message")))
}

fn one_or_many(value: &Tag, check: fn(&Tag) -> Checked<Tag>) -> Checked<Tag> {
    match value.as_list() {
        Some([only]) => check(only),
        Some(items) => items
            .iter()
            .map(check)
            .collect::<Checked<Vec<_>>>()
            .map(Tag::list),
        None => check(value),
    }
}

fn registered(value: &Tag) -> Checked<Tag> {
    let id = normalise_id(value.as_str().ok_or("Expected a dialog name")?);
    SyncedRegistry::get(DIALOGS)
        .and_then(|dialogs| dialogs.id_of(&id))
        .ok_or("Unknown dialog")?;
    Ok(Tag::string(id.into_owned()))
}

pub(super) fn inline(fields: &Compound) -> Checked<Box<[u8]>> {
    let id = kind(fields)?;
    let mut out = Compound::new();
    if fields.contains("external_title") {
        out.insert("external_title", text(fields, "external_title")?);
    }
    let flag = |key| match fields.get(key) {
        Some(value) => value.as_bool().ok_or("Invalid dialog flag"),
        None => Ok(true),
    };
    if !flag("can_close_with_escape")? {
        out.insert("can_close_with_escape", false);
    }
    let pause = flag("pause")?;
    match fields.get("after_action").map(Tag::as_str) {
        None | Some(Some("close")) => {}
        Some(Some(action @ ("none" | "wait_for_response"))) if !pause => {
            out.insert("after_action", action);
        }
        _ => return Err("Invalid after_action"),
    }
    if fields.contains("inputs") {
        let inputs = fields.list("inputs").ok_or("Invalid inputs")?;
        if !inputs.is_empty() {
            let mut keys = std::collections::HashSet::new();
            let mut checked = Vec::new();
            for field in inputs {
                if !keys.insert(field.as_compound().and_then(|v| v.str("key"))) {
                    return Err("Duplicate input key");
                }
                checked.push(input(field)?);
            }
            out.insert("inputs", Tag::list(checked));
        }
    }
    match id.as_ref() {
        "minecraft:notice" => {
            if let Some(action) = fields.get("action") {
                out.insert("action", button(action)?);
            }
        }
        "minecraft:confirmation" => {
            for key in ["no", "yes"] {
                out.insert(
                    key,
                    button(fields.get(key).ok_or("Missing confirmation button")?)?,
                );
            }
        }
        "minecraft:multi_action" | "minecraft:dialog_list" | "minecraft:server_links" => {
            if id != "minecraft:multi_action" {
                width(fields, &mut out, "button_width", 150)?;
            }
            if let Some(columns) = fields.get("columns") {
                let count = columns
                    .as_int()
                    .filter(|v| *v > 0)
                    .ok_or("Invalid columns")?;
                if count != 2 {
                    out.insert("columns", count);
                }
            }
            if let Some(exit) = fields.get("exit_action") {
                out.insert("exit_action", button(exit)?);
            }
        }
        _ => return Err("Unknown dialog type"),
    }
    out.insert("title", text(fields, "title")?);
    if let Some(body) = fields.get("body")
        && body.as_list() != Some(&[])
    {
        out.insert("body", one_or_many(body, message)?);
    }
    out.insert("type", id.as_ref());
    if id == "minecraft:multi_action" {
        let actions = fields
            .list("actions")
            .filter(|v| !v.is_empty())
            .ok_or("List must have contents")?;
        out.insert(
            "actions",
            Tag::list(actions.iter().map(button).collect::<Checked<Vec<_>>>()?),
        );
    }
    if id == "minecraft:dialog_list" {
        let dialogs = fields.get("dialogs").ok_or("Missing dialogs")?;
        out.insert("dialogs", one_or_many(dialogs, registered)?);
    }
    if !pause {
        out.insert("pause", false);
    }
    let bytes =
        glowberry_nbt::to_network_bytes(&Tag::compound(out)).map_err(|_| "Invalid dialog NBT")?;
    // Apply the client's allocation quota as well as the wire length limit.
    let limits = glowberry_nbt::Limits::network();
    if bytes.len() as u64 > limits.max_bytes
        || glowberry_nbt::read_network_slice(&mut bytes.as_slice(), limits).is_err()
    {
        return Err("Dialog too large");
    }
    Ok(bytes.into_boxed_slice())
}
