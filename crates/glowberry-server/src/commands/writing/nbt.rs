//! NBT displayed in a text component is a sequence of coloured tokens.
//! Keep punctuation separate, so a following sibling cannot inherit its colour.

use glowberry_nbt::{Compound, Tag};

// Leave room for modified UTF-8 expansion, as in the data command.
const LIMIT: usize = 32_000;

pub(super) fn styled(value: &Tag) -> Option<Tag> {
    let mut parts = Vec::new();
    append(&mut parts, value, 0)?;
    Some(Tag::compound(
        Compound::new().with("text", "").with("extra", parts),
    ))
}

fn coloured(text: impl Into<Tag>, colour: &str) -> Tag {
    Tag::compound(Compound::new().with("text", text).with("color", colour))
}

fn quoted(text: &str, colour: &str) -> [Tag; 3] {
    let quote = match text.chars().find(|c| matches!(c, '\'' | '"')) {
        Some('"') => "'",
        _ => "\"",
    };
    let escaped = serde_json::to_string(text).unwrap();
    let body = &escaped[1..escaped.len() - 1];
    let value = if quote == "'" {
        coloured(body.replace("\\\"", "\"").replace('\'', "\\'"), colour)
    } else {
        coloured(body, colour)
    };
    [Tag::string(quote), value, Tag::string(quote)]
}

fn key(text: &str) -> Tag {
    if !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
    {
        return coloured(text, "aqua");
    }
    let [start, name, end] = quoted(text, "aqua");
    Tag::compound(
        Compound::new()
            .with("text", start)
            .with("extra", Tag::list([name, end])),
    )
}

fn number(out: &mut Vec<Tag>, digits: String, suffix: &str) {
    out.push(coloured(digits, "gold"));
    if !suffix.is_empty() {
        out.push(coloured(suffix, "red"));
    }
}

fn separate(out: &mut Vec<Tag>, index: usize) {
    if index != 0 {
        out.extend([Tag::string(","), Tag::string(" ")]);
    }
}

fn array(out: &mut Vec<Tag>, kind: &str, values: &[impl ToString], suffix: &str) -> Option<()> {
    if out.len() + values.len() * 4 > LIMIT {
        return None;
    }
    out.extend([Tag::string("["), coloured(kind, "red"), Tag::string(";")]);
    for (i, value) in values.iter().enumerate() {
        if i != 0 {
            out.push(Tag::string(","));
        }
        out.push(Tag::string(" "));
        number(out, value.to_string(), suffix);
    }
    out.push(Tag::string("]"));
    Some(())
}

fn append(out: &mut Vec<Tag>, value: &Tag, depth: u8) -> Option<()> {
    if depth >= 64 || out.len() > LIMIT {
        return None;
    }
    match value {
        Tag::Byte(n) => number(out, n.to_string(), "b"),
        Tag::Short(n) => number(out, n.to_string(), "s"),
        Tag::Int(n) => number(out, n.to_string(), ""),
        Tag::Long(n) => number(out, n.to_string(), "L"),
        Tag::Float(n) => number(out, format!("{n:?}"), "f"),
        Tag::Double(n) => number(out, format!("{n:?}"), "d"),
        Tag::String(s) if s.len() > LIMIT => return None,
        Tag::String(s) => out.extend(quoted(s, "green")),
        Tag::ByteArray(values) => array(out, "B", values, "b")?,
        Tag::IntArray(values) => array(out, "I", values, "")?,
        Tag::LongArray(values) => array(out, "L", values, "L")?,
        Tag::List(items) => {
            out.push(Tag::string("["));
            let numeric = items.iter().all(|v| v.as_double().is_some());
            for (i, item) in items.iter().enumerate() {
                separate(out, i);
                if !numeric {
                    out.push(Tag::string(""));
                }
                append(out, item, depth + 1)?;
            }
            out.push(Tag::string("]"));
        }
        Tag::Compound(fields) => {
            out.push(Tag::string("{"));
            let mut entries: Vec<_> = fields.iter().collect();
            entries.sort_unstable_by_key(|&(name, _)| name);
            for (i, (name, field)) in entries.into_iter().enumerate() {
                separate(out, i);
                out.extend([
                    Tag::string(""),
                    key(name),
                    Tag::string(":"),
                    Tag::string(" "),
                ]);
                append(out, field, depth + 1)?;
            }
            out.push(Tag::string("}"));
        }
    }
    Some(())
}
