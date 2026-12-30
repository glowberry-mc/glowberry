//! NBT displayed in a text component is a sequence of coloured tokens.
//! Keep punctuation separate, so a following sibling cannot inherit its colour.

use glowberry_nbt::{Compound, Tag};

use super::{Failure::Limit, Resolved, budget::Budget, snbt};

/// `plain` leaves the colours out.
pub(super) fn styled(value: &Tag, plain: bool, budget: &mut Budget) -> Resolved<Tag> {
    // Bound the source before sorting keys or escaping strings. Charge the
    // emitted tags too, including punctuation and the escaped form of keys.
    budget.charge(value)?;
    let mut out = Tokens {
        parts: Vec::new(),
        plain,
        budget,
    };
    out.append(value, 0)?;
    Ok(Tag::compound(
        Compound::new().with("text", "").with("extra", out.parts),
    ))
}

struct Tokens<'a> {
    parts: Vec<Tag>,
    plain: bool,
    budget: &'a mut Budget,
}

impl Tokens<'_> {
    fn coloured(&self, text: impl Into<Tag>, colour: &str) -> Tag {
        if self.plain {
            return text.into();
        }
        Tag::compound(Compound::new().with("text", text).with("color", colour))
    }

    fn quoted(&self, text: &str, colour: &str) -> [Tag; 3] {
        let (quote, text) = snbt::quoted(text);
        [
            Tag::string(quote),
            self.coloured(text, colour),
            Tag::string(quote),
        ]
    }

    fn key(&self, text: &str) -> Tag {
        if !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
        {
            return self.coloured(text, "aqua");
        }
        let [start, name, end] = self.quoted(text, "aqua");
        Tag::compound(
            Compound::new()
                .with("text", start)
                .with("extra", Tag::list([name, end])),
        )
    }

    fn add(&mut self, tokens: impl IntoIterator<Item = Tag>) -> Resolved<()> {
        for token in tokens {
            self.budget.charge(&token)?;
            self.parts.push(token);
        }
        Ok(())
    }

    fn number(&mut self, digits: String, suffix: &str) -> Resolved<()> {
        self.add([self.coloured(digits, "gold")])?;
        if !suffix.is_empty() {
            self.add([self.coloured(suffix, "red")])?;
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
        self.add([
            Tag::string("["),
            self.coloured(kind, "red"),
            Tag::string(";"),
        ])?;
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
        if let Some((digits, kind)) = snbt::number_parts(value) {
            return self.number(digits, kind);
        }
        match value {
            Tag::String(s) => self.add(self.quoted(s, "green")),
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
                hash_order(&mut entries);
                for (i, (name, field)) in entries.into_iter().enumerate() {
                    self.separate(i)?;
                    self.add([
                        Tag::string(""),
                        self.key(name),
                        Tag::string(":"),
                        Tag::string(" "),
                    ])?;
                    self.append(field, depth + 1)?;
                }
                self.add([Tag::string("}")])
            }
            _ => unreachable!("numbers are written above"),
        }
    }
}

/// Vanilla writes a compound's fields in the order a Java hash map holds them.
pub(in crate::game) fn hash_order(entries: &mut [(impl AsRef<str>, impl Sized)]) {
    let room = (entries.len() * 4).div_ceil(3).max(16).next_power_of_two();
    entries.sort_by_cached_key(|(name, _)| {
        let hash = name.as_ref().encode_utf16().fold(0_u32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(u32::from(unit))
        });
        (hash ^ (hash >> 16)) as usize & (room - 1)
    });
}
