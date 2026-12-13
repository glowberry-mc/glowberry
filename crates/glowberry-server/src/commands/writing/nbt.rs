//! NBT displayed in a text component is a sequence of coloured tokens.
//! Keep punctuation separate, so a following sibling cannot inherit its colour.

use glowberry_nbt::{Compound, Tag};

use super::{Failure::Limit, Resolved, budget::Budget};

pub(super) fn styled(value: &Tag, budget: &mut Budget) -> Resolved<Tag> {
    // Bound the source before sorting keys or escaping strings. Charge the
    // emitted tags too, including punctuation and the escaped form of keys.
    budget.charge(value)?;
    let mut out = Tokens {
        parts: Vec::new(),
        budget,
    };
    out.append(value, 0)?;
    Ok(Tag::compound(
        Compound::new().with("text", "").with("extra", out.parts),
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

struct Tokens<'a> {
    parts: Vec<Tag>,
    budget: &'a mut Budget,
}

impl Tokens<'_> {
    fn add(&mut self, tokens: impl IntoIterator<Item = Tag>) -> Resolved<()> {
        for token in tokens {
            self.budget.charge(&token)?;
            self.parts.push(token);
        }
        Ok(())
    }

    fn number(&mut self, digits: String, suffix: &str) -> Resolved<()> {
        self.add([coloured(digits, "gold")])?;
        if !suffix.is_empty() {
            self.add([coloured(suffix, "red")])?;
        }
        Ok(())
    }

    fn separate(&mut self, index: usize) -> Resolved<()> {
        if index != 0 {
            self.add([Tag::string(","), Tag::string(" ")])?;
        }
        Ok(())
    }

    fn array(&mut self, kind: &str, values: &[impl ToString], suffix: &str) -> Resolved<()> {
        self.add([Tag::string("["), coloured(kind, "red"), Tag::string(";")])?;
        for (i, value) in values.iter().enumerate() {
            if i != 0 {
                self.add([Tag::string(",")])?;
            }
            self.add([Tag::string(" ")])?;
            self.number(value.to_string(), suffix)?;
        }
        self.add([Tag::string("]")])
    }

    fn append(&mut self, value: &Tag, depth: u8) -> Resolved<()> {
        if depth >= 64 {
            return Err(Limit);
        }
        match value {
            Tag::Byte(n) => self.number(n.to_string(), "b"),
            Tag::Short(n) => self.number(n.to_string(), "s"),
            Tag::Int(n) => self.number(n.to_string(), ""),
            Tag::Long(n) => self.number(n.to_string(), "L"),
            Tag::Float(n) => self.number(format!("{n:?}"), "f"),
            Tag::Double(n) => self.number(format!("{n:?}"), "d"),
            Tag::String(s) => self.add(quoted(s, "green")),
            Tag::ByteArray(values) => self.array("B", values, "b"),
            Tag::IntArray(values) => self.array("I", values, ""),
            Tag::LongArray(values) => self.array("L", values, "L"),
            Tag::List(items) => {
                self.add([Tag::string("[")])?;
                let numeric = items.iter().all(|v| v.as_double().is_some());
                for (i, item) in items.iter().enumerate() {
                    self.separate(i)?;
                    if !numeric {
                        self.add([Tag::string("")])?;
                    }
                    self.append(item, depth + 1)?;
                }
                self.add([Tag::string("]")])
            }
            Tag::Compound(fields) => {
                self.add([Tag::string("{")])?;
                let mut entries: Vec<_> = fields.iter().collect();
                entries.sort_unstable_by_key(|&(name, _)| name);
                for (i, (name, field)) in entries.into_iter().enumerate() {
                    self.separate(i)?;
                    self.add([
                        Tag::string(""),
                        key(name),
                        Tag::string(":"),
                        Tag::string(" "),
                    ])?;
                    self.append(field, depth + 1)?;
                }
                self.add([Tag::string("}")])
            }
        }
    }
}
