//! Only send fields we can validate. A malformed inline dialog disconnects the client.
use super::*;
use glowberry_nbt::Compound;
use glowberry_protocol::item::ComponentType;

pub(super) struct Inline<'a>(pub &'a [u8]);

impl Clientbound for Inline<'_> {
    const ID: i32 = glowberry_data::packets::play::clientbound::SHOW_DIALOG;

    fn write(&self, out: &mut bytes::BytesMut) {
        out.put_varint(0);
        out.extend_from_slice(self.0);
    }
}

type Checked<T> = Result<T, String>;

fn text(fields: &Compound, key: &str) -> Checked<Tag> {
    let mut value = fields.get(key).ok_or("Missing text component")?.clone();
    validate_text(&mut value)?;
    Ok(value)
}

fn validate_text(value: &mut Tag) -> Checked<()> {
    writing::command_text(value)?;
    check_clicks(value)
}

// Text components may carry actions in a child, a separator or hover text.
fn check_clicks(value: &mut Tag) -> Checked<()> {
    match value {
        Tag::List(parts) => parts.iter_mut().try_for_each(check_clicks),
        Tag::Compound(fields) => {
            if let Some(event) = fields.compound_mut("click_event") {
                match event.str("action") {
                    Some("show_dialog") => {
                        let dialog = event.get_mut("dialog").ok_or("Missing dialog")?;
                        *dialog = holder(dialog)?;
                    }
                    Some("open_url") => web_link(event.str("url").ok_or("Missing URL")?)?,
                    _ => {}
                }
            }
            if let Some(hover) = fields.compound_mut("hover_event") {
                if hover.str("action") == Some("show_item") {
                    if let Some(patch) = hover.get_mut("components") {
                        *patch = components(patch)?.into();
                    }
                } else {
                    hover
                        .iter_mut()
                        .try_for_each(|(_, part)| check_clicks(part))?;
                }
            }
            fields
                .iter_mut()
                .filter(|(key, _)| !matches!(*key, "click_event" | "hover_event"))
                .try_for_each(|(_, child)| check_clicks(child))
        }
        _ => Ok(()),
    }
}

fn web_link(url: &str) -> Checked<()> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("Invalid URL".into());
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
        return Err("Invalid URL".into());
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if rest[end..]
        .split(['?', '#'])
        .next()
        .unwrap()
        .contains(['[', ']'])
    {
        return Err("Invalid URL path".into());
    }
    let port = if let Some(literal) = authority.strip_prefix('[') {
        let (host, suffix) = literal.split_once(']').ok_or("Invalid IPv6 address")?;
        host.parse::<std::net::Ipv6Addr>()
            .map_err(|_| "Invalid IPv6 address")?;
        suffix
    } else {
        let host = authority.split(':').next().unwrap();
        if host.is_empty() || host.contains(['[', ']', '@']) {
            return Err("Invalid host".into());
        }
        &authority[host.len()..]
    };
    if !port.is_empty()
        && !port
            .strip_prefix(':')
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u16>().is_ok())
    {
        return Err("Invalid port".into());
    }
    Ok(())
}

fn kind(fields: &Compound) -> Checked<Cow<'_, str>> {
    fields
        .str("type")
        .map(normalise_id)
        .ok_or_else(|| "Missing type".into())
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
                holder(action.get("dialog").ok_or("Missing dialog")?)?,
            );
        }
        "minecraft:custom" | "minecraft:dynamic/custom" => {
            let raw = action.str("id").ok_or("Missing action id")?;
            let mut reader = Cursor::new(raw, 0);
            if arguments::parse_resource_location(&mut reader).is_err() || !reader.rest().is_empty()
            {
                return Err("Invalid action id".into());
            }
            if id == "minecraft:custom" {
                if let Some(payload) = action.get("payload") {
                    out.insert("payload", payload.clone());
                }
            } else if let Some(additions) = action.get("additions") {
                out.insert(
                    "additions",
                    additions.as_compound().ok_or("Invalid additions")?.clone(),
                );
            }
            out.insert("id", normalise_id(raw).into_owned());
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
                return Err("Invalid command".into());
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
        _ => return Err("Unsupported dialog action".into()),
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
            if let Some(value) = fields.get("multiline") {
                let options = value.as_compound().ok_or("Invalid multiline input")?;
                let mut lines = Compound::new();
                for (key, max) in [("max_lines", i32::MAX), ("height", 512)] {
                    if let Some(field) = options.get(key) {
                        let n = field
                            .as_int()
                            .filter(|v| (1..=max).contains(v))
                            .ok_or("Invalid multiline size")?;
                        lines.insert(key, n);
                    }
                }
                out.insert("multiline", lines);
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
                return Err("Invalid range".into());
            }
            out.insert("start", start);
            out.insert("end", end);
            if fields.contains("step") {
                let step = number("step")?;
                if step <= 0.0 {
                    return Err("Invalid step".into());
                }
                out.insert("step", step);
            }
            if fields.contains("initial") {
                let initial = number("initial")?;
                if !(start..=end).contains(&initial) {
                    return Err("Invalid initial value".into());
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
                        return Err("Multiple initial options".into());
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
        _ => return Err("Unknown input type".into()),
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
            return Err("Default text length exceeds allowed size".into());
        }
        if limit != 32 {
            out.insert("max_length", limit);
        }
    }
    Ok(Tag::compound(out))
}

fn components(value: &Tag) -> Checked<Compound> {
    patch(value).map_err(|reason| {
        // The same bad input can appear in the error at several nesting levels.
        if reason.len() > 32_000 {
            return "Invalid item component".into();
        }
        let budget = 32_000_usize.saturating_sub(reason.len() + 15);
        match snbt::write(value, budget) {
            Some(input) => format!("{reason} missed input: {input}"),
            None => reason,
        }
    })
}

fn patch(value: &Tag) -> Checked<Compound> {
    let fields = value.as_compound().ok_or("Invalid components")?;
    let mut checked = Compound::new();
    for (key, tag) in fields.iter() {
        let name = key.strip_prefix('!').unwrap_or(key);
        let ty = ComponentType::from_name(&normalise_id(name)).ok_or_else(|| {
            let reason = format!("No component with type: '{name}'");
            format!("{reason}; {reason}")
        })?;
        let name = ty.name();
        let removed = format!("!{name}");
        if checked.contains(name) || checked.contains(&removed) {
            return Err("Duplicate component".into());
        }
        if key.starts_with('!') {
            if !tag.as_compound().is_some_and(Compound::is_empty) {
                return Err("Invalid component removal".into());
            }
            checked.insert(removed, Compound::new());
            continue;
        }
        checked.insert(name, component(ty, tag)?);
    }
    let mut entries: Vec<_> = checked.iter().collect();
    writing::hash_order(&mut entries);
    let mut out = Compound::new();
    for (name, tag) in entries {
        out.insert(name, tag.clone());
    }
    Ok(out)
}

fn stack(value: &Tag) -> Checked<Tag> {
    let item = value.as_compound().ok_or("Invalid item")?;
    let id = normalise_id(item.str("id").ok_or("Missing item id")?);
    if glowberry_data::ItemId::from_name(&id).is_none() || id == "minecraft:air" {
        return Err("Invalid or unsupported item".into());
    }
    let mut stack = Compound::new();
    if let Some(patch) = item.get("components") {
        let patch = components(patch)?;
        if !patch.is_empty() {
            stack.insert("components", patch);
        }
    }
    if item.contains("count") {
        let count = item
            .int("count")
            .filter(|n| (1..=99).contains(n))
            .ok_or("Invalid count")?;
        if count != 1 {
            stack.insert("count", count);
        }
    }
    Ok(stack.with("id", id.as_ref()).into())
}

fn list(value: &mut Tag, check: impl FnMut(&mut Tag) -> Checked<()>) -> Checked<()> {
    let Tag::List(items) = value else {
        return Err("Expected list".into());
    };
    items.iter_mut().try_for_each(check)
}

fn predicate(value: &mut Tag) -> Checked<()> {
    let fields = value.as_compound_mut().ok_or("Invalid block predicate")?;
    if let Some(exact) = fields.get_mut("components") {
        *exact = components(exact)?.into();
    }
    // The saved codec carries partial predicates as opaque NBT. Only
    // forward those we can parse and re-encode in their entirety.
    if let Some(partial) = fields.get_mut("predicates") {
        let predicates = partial.as_compound_mut().ok_or("Invalid predicates")?;
        for (name, value) in predicates.iter_mut() {
            if normalise_id(name) != "minecraft:custom_data" {
                return Err("Unsupported component predicate".into());
            }
            if let Some(raw) = value.as_str() {
                let mut reader = Cursor::new(raw, 0);
                snbt::parse_compound(&mut reader).map_err(|_| "Invalid custom data")?;
                reader.skip_whitespace();
                if !reader.rest().is_empty() {
                    return Err("Trailing custom data".into());
                }
            } else if value.as_compound().is_some() {
                *value = snbt::write(value, 32_000)
                    .ok_or("Custom data too large")?
                    .into();
            } else {
                return Err("Invalid custom data".into());
            }
        }
    }
    Ok(())
}

// Saved stacks preserve fields they cannot decode. Validate each embedded
// stack before using that codec, including those in exact block predicates.
fn component(ty: ComponentType, input: &Tag) -> Checked<Tag> {
    // Templates use a different field order on disk. Still check the
    // component limits, but send the validated dialog representation.
    let template = |value: Tag| {
        ty.canonical_nbt(&value).ok_or("Invalid component")?;
        Ok(value)
    };
    let mut tag = input.clone();
    match ty.name() {
        "minecraft:custom_name" | "minecraft:item_name" => validate_text(&mut tag)?,
        "minecraft:lore" => list(&mut tag, validate_text)?,
        "minecraft:written_book_content" => {
            if let Some(pages) = tag.as_compound_mut().and_then(|v| v.get_mut("pages")) {
                list(pages, |page| {
                    if let Some(pair) = page.as_compound_mut().filter(|v| v.contains("raw")) {
                        validate_text(pair.get_mut("raw").unwrap())?;
                        if let Some(filtered) = pair.get_mut("filtered") {
                            validate_text(filtered)?;
                        }
                        Ok(())
                    } else {
                        validate_text(page).map_err(|reason| {
                            let shown = snbt::write(page, 32_000).unwrap_or_else(|| "<...>".into());
                            format!("Failed to parse either. First: No key raw in MapLike[{shown}]; Second: {reason}")
                        })
                    }
                })?;
            }
        }
        "minecraft:sign_text_front" | "minecraft:sign_text_back" => {
            let face = tag.as_compound_mut().ok_or("Invalid sign")?;
            for key in ["messages", "filtered_messages"] {
                if let Some(lines) = face.get_mut(key) {
                    let Tag::List(lines) = lines else {
                        return Err("Invalid sign lines".into());
                    };
                    let valid = lines
                        .iter_mut()
                        .filter_map(|line| validate_text(line).ok())
                        .count();
                    if valid != 4 || lines.len() != 4 {
                        let size = if valid > 4 { "long" } else { "short" };
                        return Err(format!("List is too {size}: {valid}, expected range [4-4]"));
                    }
                }
            }
        }
        "minecraft:attribute_modifiers" => list(&mut tag, |entry| {
            if let Some(display) = entry
                .as_compound_mut()
                .and_then(|v| v.compound_mut("display"))
                && display.str("type") == Some("override")
            {
                validate_text(display.get_mut("value").ok_or("Missing display text")?)?;
            }
            Ok(())
        })?,
        "minecraft:can_break" | "minecraft:can_place_on" => match &mut tag {
            Tag::List(_) => list(&mut tag, predicate)?,
            _ => predicate(&mut tag)?,
        },
        "minecraft:container" => {
            let mut slots = std::collections::BTreeMap::new();
            for entry in input.as_list().ok_or("Invalid container")? {
                let entry = entry.as_compound().ok_or("Invalid slot")?;
                let slot = entry
                    .int("slot")
                    .filter(|n| (0..256).contains(n))
                    .ok_or("Invalid slot")?;
                let item = stack(entry.get("item").ok_or("Missing item")?)?;
                slots.insert(
                    slot,
                    Tag::compound(Compound::new().with("item", item).with("slot", slot)),
                );
            }
            return template(Tag::list(slots.into_values().collect::<Vec<_>>()));
        }
        "minecraft:bundle_contents" | "minecraft:charged_projectiles" => {
            list(&mut tag, |item| {
                *item = stack(item)?;
                Ok(())
            })?;
            return template(tag);
        }
        "minecraft:use_remainder" => return template(stack(input)?),
        // This is a single stack too, but has no saved component codec.
        "minecraft:sulfur_cube_content" => return stack(input),
        "minecraft:pot_decorations" => {
            let pot = input.as_compound().ok_or("Invalid pot decorations")?;
            let mut sides = Compound::new();
            for key in ["back", "left", "right", "front"] {
                if let Some(item) = pot.get(key) {
                    sides.insert(key, stack(item)?);
                }
            }
            return template(sides.into());
        }
        _ => {}
    }
    ty.canonical_nbt(&tag)
        .ok_or_else(|| "Invalid component".into())
}

fn message(value: &Tag) -> Checked<Tag> {
    let fields = value.as_compound().ok_or("Invalid dialog body")?;
    if kind(fields)? == "minecraft:item" {
        let item = stack(fields.get("item").ok_or("Missing item")?)?;
        return Ok(Tag::compound(
            Compound::new()
                .with("item", item)
                .with("type", "minecraft:item"),
        ));
    }
    if kind(fields)? != "minecraft:plain_message" {
        return Err("Unsupported dialog body".into());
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

fn holder(value: &Tag) -> Checked<Tag> {
    if let Some(fields) = value.as_compound() {
        return dialog(fields);
    }
    let id = normalise_id(value.as_str().ok_or("Expected a dialog name")?);
    SyncedRegistry::get(DIALOGS)
        .and_then(|dialogs| dialogs.id_of(&id))
        .ok_or("Unknown dialog")?;
    Ok(Tag::string(id.into_owned()))
}

fn dialog(fields: &Compound) -> Checked<Tag> {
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
        _ => return Err("Invalid after_action".into()),
    }
    if fields.contains("inputs") {
        let inputs = fields.list("inputs").ok_or("Invalid inputs")?;
        if !inputs.is_empty() {
            let mut keys = std::collections::HashSet::new();
            let mut checked = Vec::new();
            for field in inputs {
                if !keys.insert(field.as_compound().and_then(|v| v.str("key"))) {
                    return Err("Duplicate input key".into());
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
        _ => return Err("Unknown dialog type".into()),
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
        out.insert("dialogs", one_or_many(dialogs, holder)?);
    }
    if !pause {
        out.insert("pause", false);
    }
    Ok(Tag::compound(out))
}

pub(super) fn inline(fields: &Compound) -> Checked<Box<[u8]>> {
    // Nested buttons, lists and text clicks can all lead to another dialog.
    // Bound them together before recursing into any of the codecs.
    fn fits(tag: &Tag, depth: u8) -> bool {
        depth > 0
            && match tag {
                Tag::Compound(fields) => fields.iter().all(|(_, child)| fits(child, depth - 1)),
                Tag::List(parts) => parts.iter().all(|child| fits(child, depth - 1)),
                _ => true,
            }
    }
    if !fields.iter().all(|(_, tag)| fits(tag, 64)) {
        return Err("Dialog too deep".into());
    }
    let bytes =
        glowberry_nbt::to_network_bytes(&dialog(fields)?).map_err(|_| "Invalid dialog NBT")?;
    // Apply the client's allocation quota as well as the wire length limit.
    let limits = glowberry_nbt::Limits::network();
    if bytes.len() as u64 > limits.max_bytes
        || glowberry_nbt::read_network_slice(&mut bytes.as_slice(), limits).is_err()
    {
        return Err("Dialog too large".into());
    }
    Ok(bytes.into_boxed_slice())
}
