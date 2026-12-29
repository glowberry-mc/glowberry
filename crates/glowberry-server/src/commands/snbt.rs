//! Text to NBT and back, as commands write it. Built to the datapack
//! probe's `literals` recording.

use super::{CommandError, arguments::Cursor};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::Text;
use std::{borrow::Cow, fmt::Write};

/// How deep a value may nest, the same as in a file.
pub(super) const DEPTH: usize = 512;

type Parsed<T> = Result<T, CommandError>;

/// One value of any kind.
pub(super) fn parse(reader: &mut Cursor<'_>) -> Parsed<Tag> {
    value(reader, 0)
}

pub(super) fn parse_compound(reader: &mut Cursor<'_>) -> Parsed<Compound> {
    if reader.peek() != Some('{') {
        parse(reader)?;
        return Err(reader.error("argument.nbt.expected.compound"));
    }
    compound(reader, 0)
}

fn value(reader: &mut Cursor<'_>, depth: usize) -> Parsed<Tag> {
    if depth >= DEPTH {
        return Err(reader.error("parsing.nbt_too_complex"));
    }
    reader.skip_whitespace();
    match reader.peek() {
        Some('{') => compound(reader, depth).map(Tag::compound),
        Some('[') => list(reader, depth),
        Some('"' | '\'') => Ok(Tag::string(reader.snbt_string()?)),
        Some('0'..='9' | '+' | '-' | '.') => read_number(reader),
        _ => word(reader, depth),
    }
}

fn expect(reader: &mut Cursor<'_>, ch: char) -> Parsed<()> {
    if reader.eat(ch) {
        return Ok(());
    }
    Err(CommandError::with_args(
        "argument.literal.incorrect",
        [ch.to_string().into()],
        Some(reader.pos),
    ))
}

/// Reads `item`s up to `end`. A comma may follow the last.
fn sequence(
    reader: &mut Cursor<'_>,
    end: char,
    mut item: impl FnMut(&mut Cursor<'_>) -> Parsed<()>,
) -> Parsed<()> {
    loop {
        reader.skip_whitespace();
        if reader.eat(end) {
            return Ok(());
        }
        item(reader)?;
        reader.skip_whitespace();
        if !reader.eat(',') {
            return expect(reader, end);
        }
    }
}

fn compound(reader: &mut Cursor<'_>, depth: usize) -> Parsed<Compound> {
    expect(reader, '{')?;
    let mut compound = Compound::new();
    sequence(reader, '}', |reader| {
        if reader.peek().is_none() {
            return expect(reader, '"');
        }
        let key = reader.snbt_string()?;
        if key.is_empty() {
            return Err(reader.error("snbt.parser.empty_key"));
        }
        reader.skip_whitespace();
        expect(reader, ':')?;
        compound.insert(key, value(reader, depth + 1)?);
        Ok(())
    })?;
    Ok(compound)
}

fn list(reader: &mut Cursor<'_>, depth: usize) -> Parsed<Tag> {
    expect(reader, '[')?;
    reader.skip_whitespace();
    let start = reader.pos;
    if reader.rest().is_empty() {
        return Err(CommandError::with_args(
            "argument.literal.incorrect",
            ["B".to_owned().into()],
            Some(start),
        ));
    }
    if let Some(kind @ ('B' | 'I' | 'L')) = reader.read() {
        reader.skip_whitespace();
        if reader.eat(';') {
            return array(reader, kind);
        }
    }
    reader.pos = start;
    let mut items = Vec::new();
    sequence(reader, ']', |reader| {
        items.push(value(reader, depth + 1)?);
        Ok(())
    })?;
    Ok(Tag::list(items))
}

/// The rest of a typed array. Its items are whole numbers no wider than it.
fn array(reader: &mut Cursor<'_>, kind: char) -> Parsed<Tag> {
    let width = match kind {
        'B' => Width::Byte,
        'I' => Width::Int,
        _ => Width::Long,
    };
    let mut items = Vec::new();
    sequence(reader, ']', |reader| {
        let start = reader.pos;
        let whole = Whole::read(reader)
            .filter(|_| {
                !reader
                    .peek()
                    .is_some_and(|ch| matches!(ch, '.' | 'e' | 'E'))
            })
            .ok_or_else(|| CommandError::at("snbt.parser.expected_integer_type", start))?;
        if whole.width.is_some_and(|own| own > width) {
            return Err(reader.error("snbt.parser.invalid_array_element_type"));
        }
        items.push(whole.value(width, reader)?);
        Ok(())
    })?;
    Ok(match width {
        Width::Byte => items.iter().map(|&n| n as i8).collect::<Vec<_>>().into(),
        Width::Int => items.iter().map(|&n| n as i32).collect::<Vec<_>>().into(),
        _ => items.into(),
    })
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Width {
    Byte = 8,
    Short = 16,
    Int = 32,
    Long = 64,
}

/// A whole number as written, before its width is known.
struct Whole {
    digits: String,
    radix: u32,
    signed: bool,
    width: Option<Width>,
}

/// Digits with single or repeated underscores between them.
fn digits(reader: &mut Cursor<'_>, radix: u32) -> Option<String> {
    let rest = reader.rest();
    let end = rest
        .find(|ch: char| !ch.is_digit(radix) && ch != '_')
        .unwrap_or(rest.len());
    let text = &rest[..end];
    // One at either end belongs to no number.
    if text.is_empty() || text.starts_with('_') || text.ends_with('_') {
        return None;
    }
    reader.pos += end;
    Some(text.replace('_', ""))
}

impl Whole {
    fn read(reader: &mut Cursor<'_>) -> Option<Self> {
        let start = reader.pos;
        let read = Self::digits(reader);
        if read.is_none() {
            reader.pos = start;
        }
        read
    }

    fn digits(reader: &mut Cursor<'_>) -> Option<Self> {
        let sign = match reader.peek() {
            Some(sign @ ('+' | '-')) => {
                reader.read();
                reader.skip_whitespace();
                if sign == '-' { "-" } else { "" }
            }
            _ => "",
        };
        let mut radix = 10;
        let mut number = None;
        if reader.eat('0') {
            // Without digits after it, the letter is a suffix.
            for (letters, base) in [(['x', 'X'], 16), (['b', 'B'], 2)] {
                let zero = reader.pos;
                if letters.iter().any(|&ch| reader.eat(ch)) {
                    number = digits(reader, base);
                    match number {
                        Some(_) => radix = base,
                        None => reader.pos = zero,
                    }
                }
            }
            if number.is_none() && reader.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                return None;
            }
            number.get_or_insert_with(|| "0".to_owned());
        } else {
            number = digits(reader, 10);
        }
        let mut whole = Self {
            digits: format!("{sign}{}", number?),
            radix,
            signed: radix == 10,
            width: None,
        };
        let end = reader.pos;
        reader.skip_whitespace();
        let suffix = reader.pos;
        let signed = match reader.read() {
            Some('u' | 'U') => Some(false),
            Some('s' | 'S') => Some(true),
            _ => None,
        };
        if signed.is_some()
            && let Some(width) = Self::width(reader)
        {
            whole.signed = signed == Some(true);
            whole.width = Some(width);
            return Some(whole);
        }
        reader.pos = suffix;
        whole.width = Self::width(reader);
        if whole.width.is_none() {
            reader.pos = end;
        }
        Some(whole)
    }

    fn width(reader: &mut Cursor<'_>) -> Option<Width> {
        let start = reader.pos;
        let width = match reader.read() {
            Some('b' | 'B') => Width::Byte,
            Some('s' | 'S') => Width::Short,
            Some('i' | 'I') => Width::Int,
            Some('l' | 'L') => Width::Long,
            _ => {
                reader.pos = start;
                return None;
            }
        };
        Some(width)
    }

    fn value(&self, width: Width, reader: &Cursor<'_>) -> Parsed<i64> {
        let bits = self.width.unwrap_or(width) as u32;
        let shift = 64 - bits;
        i128::from_str_radix(&self.digits, self.radix)
            .ok()
            .filter(|&n| {
                if self.signed {
                    n >= -(1 << (bits - 1)) && n < 1 << (bits - 1)
                } else {
                    n >= 0 && !self.digits.starts_with('-') && n < 1 << bits
                }
            })
            .map(|n| (n as i64) << shift >> shift)
            .ok_or_else(|| {
                CommandError::with_args(
                    "snbt.parser.number_parse_failure",
                    [self.digits.clone().into()],
                    Some(reader.pos),
                )
            })
    }
}

fn read_number(reader: &mut Cursor<'_>) -> Parsed<Tag> {
    let start = reader.pos;
    if let Some(tag) = fraction(reader) {
        return Ok(tag);
    }
    reader.pos = start;
    let whole = Whole::read(reader).ok_or_else(|| reader.error("parsing.expected.value"))?;
    let width = whole.width.unwrap_or(Width::Int);
    let n = whole.value(width, reader)?;
    Ok(match width {
        Width::Byte => Tag::Byte(n as i8),
        Width::Short => Tag::Short(n as i16),
        Width::Int => Tag::Int(n as i32),
        Width::Long => Tag::Long(n),
    })
}

/// A number with a point, an exponent or a letter that says it isn't whole.
fn fraction(reader: &mut Cursor<'_>) -> Option<Tag> {
    let mut text = String::new();
    if let Some(sign @ ('+' | '-')) = reader.peek() {
        reader.read();
        reader.skip_whitespace();
        if sign == '-' {
            text.push(sign);
        }
    }
    let whole = digits(reader, 10);
    text += whole.as_deref().unwrap_or("0");
    let point = reader.eat('.');
    if point {
        let part = digits(reader, 10);
        if whole.is_none() && part.is_none() {
            return None;
        }
        text.push('.');
        text += part.as_deref().unwrap_or("0");
    } else {
        whole?;
    }
    let mut end = reader.pos;
    let mut exponent = false;
    if reader.eat('e') || reader.eat('E') {
        let mut power = String::from("e");
        if let Some(sign @ ('+' | '-')) = reader.peek() {
            reader.read();
            power.push(sign);
        }
        if let Some(digits) = digits(reader, 10) {
            text += &power;
            text += &digits;
            exponent = true;
            end = reader.pos;
        }
    }
    reader.pos = end;
    reader.skip_whitespace();
    let suffix = reader.read();
    if !matches!(suffix, Some('f' | 'F' | 'd' | 'D')) {
        reader.pos = end;
        if !point && !exponent {
            return None;
        }
    }
    // Zero has no sign here.
    if matches!(suffix, Some('f' | 'F')) {
        let n: f32 = text.parse().ok()?;
        n.is_finite().then_some(Tag::Float(n + 0.0))
    } else {
        let n: f64 = text.parse().ok()?;
        n.is_finite().then_some(Tag::Double(n + 0.0))
    }
}

/// Text without quotes, `true` and `false`, or something worked out from
/// what is in brackets after it.
fn word(reader: &mut Cursor<'_>, depth: usize) -> Parsed<Tag> {
    let start = reader.pos;
    let word = reader.word();
    if word.is_empty() {
        return Err(reader.error("snbt.parser.expected_unquoted_string"));
    }
    if !reader.eat('(') {
        return Ok(if word.eq_ignore_ascii_case("true") {
            Tag::Byte(1)
        } else if word.eq_ignore_ascii_case("false") {
            Tag::Byte(0)
        } else {
            Tag::string(word)
        });
    }
    let mut args = Vec::new();
    sequence(reader, ')', |reader| {
        args.push(value(reader, depth + 1)?);
        Ok(())
    })?;
    match (word, args.as_slice()) {
        ("bool", [arg]) => arg
            .as_double()
            .map(|n| Tag::Byte((n != 0.0).into()))
            .ok_or_else(|| CommandError::at("snbt.parser.expected_number_or_boolean", start)),
        ("uuid", [arg]) => arg
            .as_str()
            .and_then(|text| text.parse::<uuid::Uuid>().ok())
            .map(|uuid| crate::entity::saved::uuid_words(uuid.as_u128()).into())
            .ok_or_else(|| CommandError::at("snbt.parser.expected_string_uuid", start)),
        _ => Err(CommandError::with_args(
            "snbt.parser.no_such_operation",
            [format!("{word}/{}", args.len()).into()],
            Some(start),
        )),
    }
}

/// A number as vanilla writes it: the fewest digits that read back the
/// same, with an exponent outside a thousandth to ten million.
fn decimal<T: Into<f64> + Copy + std::fmt::Display + std::fmt::LowerExp>(n: T) -> String {
    let size = n.into().abs();
    if size.is_nan() {
        "NaN".into()
    } else if size.is_infinite() {
        if n.into() > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        }
        .into()
    } else if size == 0.0 || (1e-3..1e7).contains(&size) {
        let text = n.to_string();
        if text.contains('.') {
            text
        } else {
            text + ".0"
        }
    } else {
        let text = format!("{n:e}");
        let (digits, power) = text.split_once('e').expect("written with an exponent");
        let point = if digits.contains('.') { "" } else { ".0" };
        format!("{digits}{point}E{power}")
    }
}

/// A number's digits and the letter for its kind.
pub(super) fn number_parts(tag: &Tag) -> Option<(String, &'static str)> {
    Some(match tag {
        Tag::Byte(n) => (n.to_string(), "b"),
        Tag::Short(n) => (n.to_string(), "s"),
        Tag::Int(n) => (n.to_string(), ""),
        Tag::Long(n) => (n.to_string(), "L"),
        Tag::Float(n) => (decimal(*n), "f"),
        Tag::Double(n) => (decimal(*n), "d"),
        _ => return None,
    })
}

/// How a number is written, with the letter for its kind.
pub(super) fn number(tag: &Tag) -> Option<String> {
    number_parts(tag).map(|(digits, kind)| digits + kind)
}

/// The quote for `text` and what goes between two of them.
pub(super) fn quoted(text: &str) -> (&'static str, String) {
    let quote = match text.find(['"', '\'']) {
        Some(at) if text[at..].starts_with('"') => '\'',
        _ => '"',
    };
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ch if ch == quote => out.extend(['\\', ch]),
            ch if ch < ' ' => {
                let _ = write!(out, "\\x{:02x}", u32::from(ch));
            }
            ch => out.push(ch),
        }
    }
    (if quote == '"' { "\"" } else { "'" }, out)
}

/// Text on one line that reads back as `tag`, with its fields in order, or
/// `None` past about `limit` bytes.
pub(in crate::game) fn write(tag: &Tag, limit: usize) -> Option<String> {
    fn plain(key: &str) -> bool {
        key.starts_with(|ch: char| ch.is_ascii_alphabetic() || matches!(ch, '.' | '_'))
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
    }
    fn quote(out: &mut String, text: &str) {
        let (quote, text) = quoted(text);
        for part in [quote, &text, quote] {
            out.push_str(part);
        }
    }
    fn items<T>(
        out: &mut String,
        limit: usize,
        list: &[T],
        mut item: impl FnMut(&mut String, &T) -> std::fmt::Result,
    ) -> std::fmt::Result {
        for (i, value) in list.iter().enumerate() {
            if out.len() > limit {
                return Err(std::fmt::Error);
            }
            if i > 0 {
                out.push(',');
            }
            item(out, value)?;
        }
        out.push(']');
        Ok(())
    }
    fn append(out: &mut String, tag: &Tag, limit: usize) -> std::fmt::Result {
        if let Some((digits, kind)) = number_parts(tag) {
            return write!(out, "{digits}{kind}");
        }
        match tag {
            Tag::String(text) if text.len() > limit => return Err(std::fmt::Error),
            Tag::String(text) => quote(out, text),
            Tag::List(list) => {
                out.push('[');
                items(out, limit, list, |out, tag| append(out, tag, limit))?;
            }
            Tag::Compound(fields) => {
                let mut fields: Vec<_> = fields.iter().collect();
                fields.sort_unstable_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
                out.push('{');
                for (i, (key, value)) in fields.into_iter().enumerate() {
                    if out.len() > limit {
                        return Err(std::fmt::Error);
                    }
                    if i > 0 {
                        out.push(',');
                    }
                    if plain(key) {
                        out.push_str(key);
                    } else {
                        quote(out, key);
                    }
                    out.push(':');
                    append(out, value, limit)?;
                }
                out.push('}');
            }
            Tag::ByteArray(list) => {
                out.push_str("[B;");
                items(out, limit, list, |out, n| write!(out, "{n}B"))?;
            }
            Tag::IntArray(list) => {
                out.push_str("[I;");
                items(out, limit, list, |out, n| write!(out, "{n}"))?;
            }
            Tag::LongArray(list) => {
                out.push_str("[L;");
                items(out, limit, list, |out, n| write!(out, "{n}L"))?;
            }
            _ => unreachable!("numbers are written above"),
        }
        Ok(())
    }
    let mut out = String::new();
    let written = append(&mut out, tag, limit).is_ok();
    (written && out.len() <= limit).then_some(out)
}

/// How much text one message shows before it is cut short.
const SHOWN: usize = 32_000;

/// A tag in the colours vanilla shows it in.
pub(super) fn pretty(tag: &Tag) -> Text {
    #[derive(Default)]
    struct Pretty {
        parts: Vec<Text>,
        bytes: usize,
    }
    impl Pretty {
        fn push(&mut self, text: impl Into<Cow<'static, str>>, color: Option<&'static str>) {
            let mut text = Text::plain(text);
            if let Some(color) = color {
                text = text.color(color);
            }
            self.bytes += text.text.len();
            self.parts.push(text);
        }
        fn quote(&mut self, text: &str, color: &'static str) {
            let (quote, text) = quoted(text);
            self.push(quote, None);
            self.push(text, Some(color));
            self.push(quote, None);
        }
        fn number(&mut self, digits: String, kind: &'static str) {
            self.push(digits, Some("gold"));
            if !kind.is_empty() {
                self.push(kind, Some("red"));
            }
        }
        /// What goes before the item at `at`, unless there is no more room.
        fn next(&mut self, at: usize) -> bool {
            if at > 0 {
                self.push(",", None);
                self.push(" ", None);
            }
            let room = self.bytes < SHOWN;
            if !room {
                self.push("<...>", None);
            }
            room
        }
        fn array<T>(
            &mut self,
            kind: &'static str,
            list: &[T],
            mut item: impl FnMut(&mut Self, &T),
        ) {
            self.push("[", None);
            if !kind.is_empty() {
                self.push(kind, Some("red"));
                self.push(";", None);
                if !list.is_empty() {
                    self.push(" ", None);
                }
            }
            for (i, value) in list.iter().enumerate() {
                if !self.next(i) {
                    break;
                }
                item(self, value);
            }
            self.push("]", None);
        }
        fn visit(&mut self, tag: &Tag, depth: usize) {
            if let Some((digits, kind)) = number_parts(tag) {
                return self.number(digits, kind);
            }
            let deep = depth >= 64;
            match tag {
                Tag::String(text) => self.quote(text, "green"),
                Tag::List(list) if deep && !list.is_empty() => self.push("[<...>]", None),
                Tag::List(list) => {
                    self.array("", list, |out, tag| out.visit(tag, depth + 1));
                }
                Tag::Compound(fields) if deep && !fields.is_empty() => {
                    self.push("{<...>}", None);
                }
                Tag::Compound(fields) => {
                    self.push("{", None);
                    for (i, (key, value)) in fields.iter().enumerate() {
                        if !self.next(i) {
                            break;
                        }
                        let plain = |b: u8| {
                            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+')
                        };
                        if !key.is_empty() && key.bytes().all(plain) {
                            self.push(key.to_owned(), Some("aqua"));
                        } else {
                            self.quote(key, "aqua");
                        }
                        self.push(":", None);
                        self.push(" ", None);
                        self.visit(value, depth + 1);
                    }
                    self.push("}", None);
                }
                Tag::ByteArray(list) => {
                    self.array("B", list, |out, n| out.number(n.to_string(), "b"));
                }
                Tag::IntArray(list) => {
                    self.array("I", list, |out, n| out.number(n.to_string(), ""));
                }
                Tag::LongArray(list) => {
                    self.array("L", list, |out, n| out.number(n.to_string(), "L"));
                }
                _ => unreachable!("numbers are written above"),
            }
        }
    }
    let mut out = Pretty::default();
    out.visit(tag, 0);
    let mut text = Text::plain("");
    text.extra = out.parts;
    text
}
