//! Reading and writing one admin list. An entry that can't be used never costs
//! the list its other entries, and nothing in the file is lost on a write.

#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    io::ErrorKind,
};
use std::{
    hash::Hash,
    ops::{Deref, DerefMut},
    path::Path,
};

#[cfg(not(target_arch = "wasm32"))]
use serde::de::value::MapDeserializer;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeOwned, Error as _},
    ser::SerializeSeq,
};
#[cfg(not(target_arch = "wasm32"))]
use serde_json::Value;
use serde_json::value::RawValue;
use time::OffsetDateTime;
#[cfg(not(target_arch = "wasm32"))]
use tracing::warn;
use uuid::Uuid;

use super::{format_ban_date, parse_ban_date};

/// An entry of one of the four lists.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(super) trait Listed: Serialize + DeserializeOwned {
    const FILE: &'static str;
    type Key<'a>: Eq + Hash
    where
        Self: 'a;
    /// Who the entry is about. The last entry for a key counts, as in vanilla.
    fn key(&self) -> Self::Key<'_>;
}

/// The first check after loading or editing a list finds its next expiry
/// while pruning. Only this module can edit the list without invalidating it.
pub(super) struct BanList<T> {
    bans: List<T>,
    expiry: Expiry,
}

enum Expiry {
    Unchecked,
    Permanent,
    At(OffsetDateTime),
}

impl<T> Default for BanList<T> {
    fn default() -> Self {
        Self {
            bans: List::default(),
            expiry: Expiry::Permanent,
        }
    }
}

impl<T> Deref for BanList<T> {
    type Target = List<T>;

    fn deref(&self) -> &List<T> {
        &self.bans
    }
}

impl<T> DerefMut for BanList<T> {
    fn deref_mut(&mut self) -> &mut List<T> {
        self.expiry = Expiry::Unchecked;
        &mut self.bans
    }
}

impl<T: Listed> BanList<T> {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(dir: &Path) -> Result<Self, String> {
        Ok(Self {
            bans: List::read(dir)?,
            expiry: Expiry::Unchecked,
        })
    }

    pub fn prune(
        &mut self,
        until: impl Fn(&T) -> Option<OffsetDateTime>,
        now: OffsetDateTime,
        dir: Option<&Path>,
    ) {
        match self.expiry {
            Expiry::Permanent => return,
            Expiry::At(next) if next > now => return,
            _ => {}
        }
        let before = self.bans.len();
        let mut next = None;
        self.bans.retain(|entry| {
            let Some(end) = until(entry) else { return true };
            if end <= now {
                return false;
            }
            if next.is_none_or(|date| end < date) {
                next = Some(end);
            }
            true
        });
        self.expiry = next.map_or(Expiry::Permanent, Expiry::At);
        if self.bans.len() != before {
            self.bans.save(dir);
        }
    }
}

pub(super) struct List<T> {
    entries: Vec<T>,
    /// Entries that can't be used, as they are in the file, each with how many
    /// of `entries` come before it. They keep their place on every write.
    unused: Vec<(usize, Box<RawValue>)>,
    /// Nothing in the file could be read, so the next write keeps a copy.
    unreadable: bool,
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            unused: Vec::new(),
            unreadable: false,
        }
    }
}

impl<T> Deref for List<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.entries
    }
}

impl<T> List<T> {
    pub fn push(&mut self, entry: T) {
        self.entries.push(entry);
    }

    pub fn remove(&mut self, index: usize) -> T {
        shift(&mut self.unused, index);
        self.entries.remove(index)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let mut kept = 0;
        self.entries.retain(|entry| {
            let keep = keep(entry);
            if keep {
                kept += 1;
            } else {
                shift(&mut self.unused, kept);
            }
            keep
        });
    }
}

/// Moves up the unused entries that come after a removed one.
fn shift(unused: &mut [(usize, Box<RawValue>)], removed: usize) {
    for (before, _) in unused {
        if *before > removed {
            *before -= 1;
        }
    }
}

impl<T: Serialize> Serialize for List<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut list = serializer.serialize_seq(Some(self.entries.len() + self.unused.len()))?;
        let mut unused = self.unused.iter().peekable();
        for (index, entry) in self.entries.iter().enumerate() {
            while let Some((_, raw)) = unused.next_if(|(before, _)| *before <= index) {
                list.serialize_element(raw)?;
            }
            list.serialize_element(entry)?;
        }
        for (_, raw) in unused {
            list.serialize_element(raw)?;
        }
        list.end()
    }
}

impl<T: Listed> List<T> {
    /// Whether the file has more in it than the entries in use.
    pub fn incomplete(&self) -> bool {
        self.unreadable || !self.unused.is_empty()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn save(&mut self, _: Option<&Path>) {}
}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Listed> List<T> {
    /// Fails only if the file as a whole can't be read.
    pub fn read(dir: &Path) -> Result<Self, String> {
        let bytes = match fs::read(dir.join(T::FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(format!("can't read {}: {error}", T::FILE)),
        };
        let mut list = Self::default();
        let values = serde_json::from_slice::<Vec<Box<RawValue>>>(&bytes).or_else(|error| {
            let text = plain_json(&String::from_utf8_lossy(&bytes));
            if text.is_empty() {
                return Ok(Vec::new());
            }
            // The first error has the position in the file as it is.
            serde_json::from_str(&text).map_err(|_| format!("can't parse {}: {error}", T::FILE))
        })?;
        for (index, value) in values.into_iter().enumerate() {
            match read_entry(&value) {
                Ok(entry) => list.entries.push(entry),
                Err(error) => {
                    let (file, number) = (T::FILE, index + 1);
                    warn!("ignoring entry {number} in {file}, which stays in the file: {error}");
                    list.unused.push((list.entries.len(), value));
                }
            }
        }
        list.keep_last();
        Ok(list)
    }

    fn keep_last(&mut self) {
        let mut seen = HashSet::with_capacity(self.entries.len());
        let newest = self.entries.iter().rev();
        let mut last: Vec<bool> = newest.map(|entry| seen.insert(entry.key())).collect();
        drop(seen);
        if last.contains(&false) {
            self.retain(|_| last.pop() == Some(true));
        }
    }

    pub fn read_or_empty(dir: &Path) -> Self {
        Self::read(dir).unwrap_or_else(|error| {
            warn!("{error}. Starting with an empty list, the next change keeps a copy of the file");
            Self {
                unreadable: true,
                ..Self::default()
            }
        })
    }

    /// Keeps the entries in use if the file can't be read.
    pub fn reload(&mut self, dir: &Path) {
        match Self::read(dir) {
            Ok(list) => *self = list,
            Err(error) => {
                warn!(
                    "{error}. Keeping the list as it was, the next change keeps a copy of the file"
                );
                self.unreadable = true;
            }
        }
    }

    /// Does nothing without a folder.
    pub fn save(&mut self, dir: Option<&Path>) {
        let Some(dir) = dir else { return };
        let path = dir.join(T::FILE);
        let temp = path.with_extension("json.tmp");
        let written = serde_json::to_vec_pretty(self)
            .map_err(io::Error::from)
            .and_then(|bytes| fs::write(&temp, bytes));
        if written.is_ok() && self.unreadable {
            if !keep_copy(&path) {
                warn!("not saving the change to {}", T::FILE);
                return;
            }
            self.unreadable = false;
        }
        if let Err(error) = written.and_then(|()| fs::rename(&temp, &path)) {
            warn!(%error, "could not write {}", T::FILE);
        }
    }
}

/// The last of two fields with one name counts, as in vanilla.
#[cfg(not(target_arch = "wasm32"))]
fn read_entry<T: Listed>(entry: &RawValue) -> Result<T, serde_json::Error> {
    let fields = serde_json::from_str::<BTreeMap<String, &RawValue>>(entry.get())
        .map_err(|_| serde_json::Error::custom("it is not an object"))?;
    T::deserialize(MapDeserializer::new(fields.into_iter()))
}

/// Keeps a file that is about to be replaced as `<name>.unreadable-1`, or the
/// next free number, and logs it. A link needs no permission to read the file
/// and leaves it in place until something is renamed over it. A symlink's
/// target stays open to edits, so that is copied. False if the file would be
/// lost.
#[cfg(not(target_arch = "wasm32"))]
fn keep_copy(path: &Path) -> bool {
    let copy = (1..)
        .map(|n| path.with_extension(format!("json.unreadable-{n}")))
        .find(|copy| fs::symlink_metadata(copy).is_err())
        .expect("a free name");
    let kept = if path.is_symlink() {
        fs::copy(path, &copy).map(drop).inspect_err(|_| {
            // Half a copy is no use.
            let _ = fs::remove_file(&copy);
        })
    } else {
        fs::hard_link(path, &copy).or_else(|_| fs::rename(path, &copy))
    };
    let (from, to) = (path.display(), copy.display());
    match kept {
        Ok(()) => warn!("kept the unreadable {from} as {to}"),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            warn!(%error, "could not keep a copy of {from}");
            return false;
        }
    }
    true
}

/// Rewrites what vanilla also takes as JSON: a byte order mark, comments,
/// single quotes, bare words and semicolons between entries. A comma before a
/// closing bracket goes too, which stops vanilla from starting.
#[cfg(not(target_arch = "wasm32"))]
fn plain_json(text: &str) -> String {
    let line_end = ['\n', '\r'];
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    while let Some(c) = rest.chars().next() {
        let tail = &rest[c.len_utf8()..];
        rest = match c {
            '#' => tail.split_once(line_end).map_or("", |(_, tail)| tail),
            '/' if tail.starts_with('/') => tail.split_once(line_end).map_or("", |(_, tail)| tail),
            '/' if tail.starts_with('*') => match tail[1..].split_once("*/") {
                Some((_, tail)) => tail,
                None => {
                    // Never closed, so this can't pass for an empty file.
                    out.push(c);
                    ""
                }
            },
            '"' | '\'' => quoted(c, tail, &mut out),
            '[' | '{' | ':' | ',' => {
                out.push(c);
                tail
            }
            ';' => {
                out.push(',');
                tail
            }
            ']' | '}' => {
                out.truncate(out.trim_end_matches(',').len());
                out.push(c);
                tail
            }
            _ => {
                let end = rest
                    .find(|c: char| c.is_whitespace() || "[]{}:;,#/\"'".contains(c))
                    .unwrap_or(rest.len())
                    .max(c.len_utf8());
                let word = &rest[..end];
                if serde_json::from_str::<&RawValue>(word).is_ok() {
                    out.push_str(word);
                } else {
                    out.push_str(&Value::from(word).to_string());
                }
                // Two words in a row stay two.
                out.push(' ');
                &rest[end..]
            }
        }
        .trim_start();
    }
    out
}

/// Copies a string up to its closing quote, or leaves it open if it has none.
#[cfg(not(target_arch = "wasm32"))]
fn quoted<'a>(quote: char, text: &'a str, out: &mut String) -> &'a str {
    out.push('"');
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c == quote => {
                out.push('"');
                break;
            }
            '"' => out.push_str("\\\""),
            '\\' => match chars.next() {
                Some('\'') => out.push('\''),
                next => {
                    out.push(c);
                    out.extend(next);
                }
            },
            c => out.push(c),
        }
    }
    chars.as_str()
}

/// Vanilla takes a list of one value for the value itself.
fn single(raw: &RawValue) -> &str {
    let mut value = raw.get();
    while let Ok([only]) = serde_json::from_str::<[&RawValue; 1]>(value) {
        value = only.get();
    }
    value
}

/// What vanilla takes as text: any single value, with a number as written.
fn text(raw: &RawValue) -> Option<String> {
    let value = single(raw);
    match value.as_bytes()[0] {
        b'"' => serde_json::from_str(value).ok(),
        b'[' | b'{' | b'n' => None,
        _ => Some(value.to_owned()),
    }
}

pub(super) fn read_text<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let raw = <&RawValue>::deserialize(input)?;
    text(raw).ok_or_else(|| D::Error::custom(format!("{raw} is not text")))
}

/// A bad date, source or reason never lifts a ban.
pub(super) fn read_ban_text<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let raw = <&RawValue>::deserialize(input)?;
    Ok(text(raw).unwrap_or_else(|| raw.to_string()))
}

/// Keeps whatever it can't read as a date. Such a ban never ends.
pub(super) fn read_ban_date<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let text = read_ban_text(input)?;
    Ok(parse_ban_date(&text).map_or(text, format_ban_date))
}

pub(super) fn read_flag<'de, D: Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    Ok(read_text(input)?.eq_ignore_ascii_case("true"))
}

/// Vanilla cuts a number down to 32 bits, then to the levels there are.
pub(super) fn read_level<'de, D: Deserializer<'de>>(input: D) -> Result<u8, D::Error> {
    let raw = <&RawValue>::deserialize(input)?;
    let level = if single(raw).starts_with('"') {
        text(raw).and_then(|text| text.parse().ok())
    } else {
        low_bits(single(raw))
    };
    let level = level.ok_or_else(|| D::Error::custom(format!("{raw} is not a level")))?;
    Ok(level.clamp(0, 4) as u8)
}

/// The low 32 bits of the whole part of a JSON number. Works on the digits,
/// since a float can't hold them all.
fn low_bits(number: &str) -> Option<i32> {
    let (sign, digits) = match number.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, number),
    };
    let (digits, exponent) = digits.split_once(['e', 'E']).unwrap_or((digits, "0"));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let exponent: i64 = exponent.parse().ok()?;
    // Vanilla refuses a number whose point is this far out.
    if (fraction.len() as i64).checked_sub(exponent)?.abs() >= 10_000 {
        return None;
    }
    let length = whole.len() as i64 + exponent;
    let digits = whole.bytes().chain(fraction.bytes());
    let mut bits = 0_i32;
    for digit in digits
        .chain(std::iter::repeat(b'0'))
        .take(length.max(0) as usize)
    {
        let digit = char::from(digit).to_digit(10)?;
        bits = bits.wrapping_mul(10).wrapping_add(digit as i32);
    }
    Some(bits.wrapping_mul(sign))
}

pub(super) mod uuid_text {
    use super::*;

    pub fn serialize<S: Serializer>(uuid: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(uuid)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Uuid, D::Error> {
        let text = read_text(input)?;
        parse_uuid(&text).ok_or_else(|| D::Error::custom(format!("{text:?} is not a UUID")))
    }
}

/// Takes only what Java does, so nobody is let in by an id vanilla refuses:
/// up to 36 characters in five groups, each a signed 64-bit number. The low
/// digits of each group count.
fn parse_uuid(text: &str) -> Option<Uuid> {
    if text.len() > 36 {
        return None;
    }
    let groups = text
        .split('-')
        .map(|group| i64::from_str_radix(group, 16).ok());
    let [a, b, c, d, e] = groups.collect::<Option<Vec<_>>>()?.try_into().ok()?;
    let low = u64::from(d as u16) << 48 | e as u64 & 0xffff_ffff_ffff;
    let high = u64::from(a as u32) << 32 | u64::from(b as u16) << 16 | u64::from(c as u16);
    Some(Uuid::from_u64_pair(high, low))
}
