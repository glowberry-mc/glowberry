//! Dialogs. A client reads them strictly, so everything in one is checked.

use serde_json::{Map, Value};

use super::{
    Field,
    Need::{May, Must},
    Read, Reader,
    Shape::{self, *},
    full_id, short, text, within,
};

/// A dialog is checked whole, by what kind it is.
pub(super) const FIELDS: &[Field] = &[
    ("type", Must, Id),
    ("title", Must, Text),
    ("external_title", May, Text),
    ("can_close_with_escape", May, Bool),
    ("pause", May, Bool),
    (
        "after_action",
        May,
        Word(&["close", "none", "wait_for_response"]),
    ),
    ("body", May, Own(body)),
    ("inputs", May, List(&Own(input))),
    // A notice.
    ("action", May, BUTTON),
    // A confirmation.
    ("yes", May, BUTTON),
    ("no", May, BUTTON),
    // One with several actions, server links or a list of dialogs.
    ("actions", May, List(&BUTTON)),
    ("dialogs", May, Own(dialogs)),
    ("exit_action", May, BUTTON),
    ("columns", May, Whole(1, i32::MAX as i64)),
    ("button_width", May, WIDTH),
];

const WIDTH: Shape = Whole(1, 1024);
const BUTTON: Shape = Fields(&[
    ("label", Must, Text),
    ("tooltip", May, Text),
    ("width", May, WIDTH),
    ("action", May, Own(action)),
]);

/// What a kind of dialog has to have, and what else is its own.
const KINDS: [(&str, &[&str], &[&str]); 5] = [
    ("minecraft:notice", &[], &["action"]),
    ("minecraft:confirmation", &["yes", "no"], &[]),
    (
        "minecraft:multi_action",
        &["actions"],
        &["exit_action", "columns"],
    ),
    (
        "minecraft:server_links",
        &[],
        &["exit_action", "columns", "button_width"],
    ),
    (
        "minecraft:dialog_list",
        &["dialogs"],
        &["exit_action", "columns", "button_width"],
    ),
];

/// How many dialogs can be written inside one another.
const DEEPEST: usize = 8;

/// Checks what depends on the kind and leaves out what isn't for it.
pub(super) fn finish(mut dialog: Map<String, Value>) -> Read {
    let kind = dialog["type"].as_str().unwrap_or_default().to_owned();
    let Some((_, must, may)) = KINDS.iter().find(|(name, ..)| *name == kind) else {
        return Err(format!("type: there is no kind of dialog {kind}"));
    };
    if let Some(missing) = must.iter().find(|key| !dialog.contains_key(**key)) {
        return Err(format!("{missing} is missing"));
    }
    for (_, others, more) in KINDS {
        for key in others.iter().chain(more) {
            if !must.contains(key) && !may.contains(key) {
                dialog.remove(*key);
            }
        }
    }
    if dialog
        .get("after_action")
        .is_some_and(|after| after == "none")
        && dialog.get("pause").is_none_or(|pause| pause == true)
    {
        return Err("after_action: a dialog that pauses the game has to close".to_owned());
    }
    if dialog
        .get("actions")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        return Err("actions: expected at least one".to_owned());
    }
    Ok(dialog.into())
}

/// A dialog that is named or written out.
pub(super) fn shown(reader: &mut Reader, value: &Value) -> Read {
    if !value.is_object() {
        return reader.shape(value, Entry("minecraft:dialog"));
    }
    if reader.inside == DEEPEST {
        return Err("too many dialogs inside one another".to_owned());
    }
    reader.inside += 1;
    let read = reader.fields(value, FIELDS);
    reader.inside -= 1;
    match read? {
        Value::Object(dialog) => finish(dialog),
        _ => unreachable!("fields read as an object"),
    }
}

fn dialogs(reader: &mut Reader, value: &Value) -> Read {
    match value.as_array() {
        Some(all) => all.iter().map(|one| shown(reader, one)).collect(),
        None if value.is_object() => shown(reader, value),
        None => reader.shape(value, Entries("minecraft:dialog")),
    }
}

/// One piece of a dialog's body, or a list of them.
fn body(reader: &mut Reader, value: &Value) -> Read {
    if let Some(parts) = value.as_array() {
        return parts.iter().map(|part| body(reader, part)).collect();
    }
    const MESSAGE: &[Field] = &[("contents", Must, Text), ("width", May, WIDTH)];
    const ITEM: &[Field] = &[
        (
            "item",
            Must,
            Own(|_, value| text::item(value).map(Value::from)),
        ),
        ("description", May, Own(description)),
        ("show_decorations", May, Bool),
        ("show_tooltip", May, Bool),
        ("width", May, Whole(1, 256)),
        ("height", May, Whole(1, 256)),
    ];
    let (kind, _) = kind(value)?;
    let fields = match &*kind {
        "minecraft:plain_message" => MESSAGE,
        "minecraft:item" => ITEM,
        _ => return Err(format!("type: there is no kind of body {kind}")),
    };
    named(reader.fields(value, fields)?, kind)
}

/// What an item is described by: text, or a message with a width.
fn description(reader: &mut Reader, value: &Value) -> Read {
    if value.get("contents").is_some() {
        reader.fields(value, &[("contents", Must, Text), ("width", May, WIDTH)])
    } else {
        text::text(reader, value)
    }
}

fn input(reader: &mut Reader, value: &Value) -> Read {
    const LABEL: Field = ("label", Must, Text);
    const LABEL_SHOWN: Field = ("label_visible", May, Bool);
    const KEY: Field = ("key", Must, Own(key));
    const TEXT: &[Field] = &[
        KEY,
        LABEL,
        LABEL_SHOWN,
        ("width", May, WIDTH),
        ("initial", May, Str),
        ("max_length", May, Whole(1, i32::MAX as i64)),
        (
            "multiline",
            May,
            Fields(&[
                ("max_lines", May, Whole(1, i32::MAX as i64)),
                ("height", May, Whole(1, 512)),
            ]),
        ),
    ];
    const TICK: &[Field] = &[
        KEY,
        LABEL,
        ("initial", May, Bool),
        ("on_true", May, Str),
        ("on_false", May, Str),
    ];
    const CHOICE: &[Field] = &[
        KEY,
        LABEL,
        LABEL_SHOWN,
        ("width", May, WIDTH),
        ("options", Must, List(&Own(option))),
    ];
    const RANGE: &[Field] = &[
        KEY,
        LABEL,
        ("label_format", May, Str),
        ("width", May, WIDTH),
        ("start", Must, Number),
        ("end", Must, Number),
        ("step", May, Positive),
        ("initial", May, Number),
    ];
    let (kind, _) = kind(value)?;
    let fields = match &*kind {
        "minecraft:text" => TEXT,
        "minecraft:boolean" => TICK,
        "minecraft:single_option" => CHOICE,
        "minecraft:number_range" => RANGE,
        _ => return Err(format!("type: there is no kind of input {kind}")),
    };
    let read = reader.fields(value, fields)?;
    match &*kind {
        "minecraft:text" => {
            let most = read["max_length"].as_i64().unwrap_or(32) as usize;
            if read["initial"]
                .as_str()
                .is_some_and(|text| text.encode_utf16().count() > most)
            {
                return Err(format!("initial: longer than {most}"));
            }
        }
        "minecraft:single_option" => {
            let options = read["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let first = options.iter().filter(|option| option["initial"] == true);
            if options.is_empty() || first.count() > 1 {
                return Err(
                    "options: expected some, and one of them at most to start on".to_owned(),
                );
            }
        }
        "minecraft:number_range" => {
            let [start, end] = ["start", "end"].map(|key| read[key].as_f64().unwrap_or_default());
            let within = |value: f64| (start.min(end)..=start.max(end)).contains(&value);
            if read["initial"]
                .as_f64()
                .is_some_and(|initial| !within(initial))
            {
                return Err("initial: outside the range".to_owned());
            }
        }
        _ => {}
    }
    named(read, kind)
}

fn option(reader: &mut Reader, value: &Value) -> Read {
    if value.is_string() {
        return Ok(value.clone());
    }
    let fields = &[
        ("id", Must, Str),
        ("display", May, Text),
        ("initial", May, Bool),
    ];
    reader.fields(value, fields)
}

/// The name an answer goes by in a command's template.
fn key(_: &mut Reader, value: &Value) -> Read {
    let known = value.as_str().filter(|key| is_key(key));
    let known =
        known.ok_or_else(|| format!("expected letters, digits and _, got {}", short(value)));
    known.map(Value::from)
}

fn is_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// What a button does.
fn action(reader: &mut Reader, value: &Value) -> Read {
    let (kind, fields) = kind(value)?;
    let read = match kind.strip_prefix("minecraft:").unwrap_or_default() {
        "dynamic/run_command" => {
            let template = &fields.get("template").ok_or("template is missing")?;
            let known = template.as_str().filter(|text| is_template(text));
            let known = known.ok_or_else(|| {
                format!(
                    "template: expected a command with a $(name), got {}",
                    short(template)
                )
            })?;
            Map::from_iter([("template".to_owned(), known.into())])
        }
        "dynamic/custom" => {
            let id = full_id(fields.get("id").ok_or("id is missing")?)?;
            let mut read = Map::from_iter([("id".to_owned(), id.into())]);
            if let Some(additions) = fields.get("additions") {
                if !additions.is_object() {
                    return Err("additions: expected an object".to_owned());
                }
                read.insert("additions".to_owned(), additions.clone());
            }
            read
        }
        plain => text::event_fields(reader, plain, fields)?,
    };
    named(read.into(), kind)
}

/// Whether a command names at least one answer and closes every name.
fn is_template(command: &str) -> bool {
    let mut names = command.split("$(").skip(1).peekable();
    names.peek().is_some()
        && text::is_command(command)
        && names.all(|rest| rest.split_once(')').is_some_and(|(name, _)| is_key(name)))
}

fn kind(value: &Value) -> Result<(String, &Map<String, Value>), String> {
    let fields = value.as_object().ok_or("expected an object")?;
    let kind = full_id(fields.get("type").ok_or("type is missing")?);
    let kind = kind.map_err(|problem| within("type", &problem))?;
    Ok((kind, fields))
}

fn named(mut read: Value, kind: String) -> Read {
    read["type"] = kind.into();
    Ok(read)
}
