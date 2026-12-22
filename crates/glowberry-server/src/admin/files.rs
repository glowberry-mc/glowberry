//! Reading and writing one admin list. An entry that can't be used never costs
//! the list its other entries, and nothing in the file is lost on a write.

#[cfg(not(target_arch = "wasm32"))]
use std::{collections::HashSet, fs, io, io::ErrorKind};
use std::{
    hash::Hash,
    ops::{Deref, DerefMut},
    path::Path,
};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeOwned, Error as _},
    ser::SerializeSeq,
};
use serde_json::Value;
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

pub(super) struct List<T> {
    entries: Vec<T>,
    /// Entries that can't be used. They go back in the file on every write.
    unused: Vec<Value>,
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

impl<T> DerefMut for List<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.entries
    }
}

impl<T: Serialize> Serialize for List<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut list = serializer.serialize_seq(Some(self.entries.len() + self.unused.len()))?;
        for entry in &self.entries {
            list.serialize_element(entry)?;
        }
        for entry in &self.unused {
            list.serialize_element(entry)?;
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
        if let Ok(entries) = serde_json::from_slice(&bytes) {
            list.entries = entries;
        } else {
            let values = serde_json::from_slice::<Vec<Value>>(&bytes).or_else(|error| {
                let text = plain_json(&String::from_utf8_lossy(&bytes));
                if text.is_empty() {
                    return Ok(Vec::new());
                }
                // The first error has the position in the file as it is.
                serde_json::from_str(&text).map_err(|_| format!("can't parse {}: {error}", T::FILE))
            })?;
            for (index, value) in values.into_iter().enumerate() {
                match T::deserialize(&value) {
                    Ok(entry) => list.entries.push(entry),
                    Err(error) => {
                        let (file, number) = (T::FILE, index + 1);
                        warn!(
                            "ignoring entry {number} in {file}, which stays in the file: {error}"
                        );
                        list.unused.push(value);
                    }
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
            self.entries.retain(|_| last.pop() == Some(true));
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
            if !crate::damaged::keep_copy(&path) {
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

/// Rewrites what vanilla also takes as JSON: a byte order mark, comments,
/// single quotes, bare words and semicolons between entries. A comma before a
/// closing bracket goes too, which stops vanilla from starting.
#[cfg(not(target_arch = "wasm32"))]
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    while let Some(c) = rest.chars().next() {
        let tail = &rest[c.len_utf8()..];
        rest = match c {
            '#' => tail.split_once('\n').map_or("", |(_, tail)| tail),
            '/' if tail.starts_with('/') => tail.split_once('\n').map_or("", |(_, tail)| tail),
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
                if serde_json::from_str::<Value>(word).is_ok() {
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

/// What vanilla takes as text: any single value, even alone in a list.
fn text(value: Value) -> Result<String, Value> {
    match value {
        Value::String(text) => Ok(text),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Array(mut only) if only.len() == 1 => text(only.remove(0)),
        other => Err(other),
    }
}

pub(super) fn read_text<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    text(Value::deserialize(input)?)
        .map_err(|value| D::Error::custom(format!("{value} is not text")))
}

/// A bad date, source or reason never lifts a ban.
pub(super) fn read_ban_text<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    Ok(text(Value::deserialize(input)?).unwrap_or_else(|value| value.to_string()))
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
    let level = match Value::deserialize(input)? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|level| level as i64))
            .map(|level| level as i32),
        other => text(other).ok().and_then(|text| text.parse().ok()),
    };
    let level = level.ok_or_else(|| D::Error::custom("the level is not a number"))?;
    Ok(level.clamp(0, 4) as u8)
}

pub(super) mod uuid_text {
    use super::*;

    pub fn serialize<S: Serializer>(uuid: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(uuid)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Uuid, D::Error> {
        let text = read_text(input)?;
        Uuid::parse_str(&text)
            .ok()
            .or_else(|| short_uuid(&text))
            .ok_or_else(|| D::Error::custom(format!("{text:?} is not a UUID")))
    }
}

/// Vanilla takes five groups of any length and keeps the low digits of each.
fn short_uuid(text: &str) -> Option<Uuid> {
    let groups = text
        .split('-')
        .map(|group| u64::from_str_radix(group, 16).ok());
    let [a, b, c, d, e] = groups.collect::<Option<Vec<_>>>()?.try_into().ok()?;
    let low = u64::from(d as u16) << 48 | e & 0xffff_ffff_ffff;
    let high = u64::from(a as u32) << 32 | u64::from(b as u16) << 16 | u64::from(c as u16);
    Some(Uuid::from_u64_pair(high, low))
}
