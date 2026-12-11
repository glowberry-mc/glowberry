//! Data used by simulation rather than sent verbatim as registry NBT.

pub(crate) mod enchantments;
pub(crate) mod spawning;
pub(crate) mod villagers;

use std::collections::HashMap;

use glowberry_bake::{Error, Pod, RawSpan, Source, Span, View, resource_path};
use serde_json::Value;

/// Adds the resource path to errors raised after JSON parsing.
struct File(String);

impl File {
    fn resource(kind: &str, id: &str) -> Self {
        Self(resource_path(kind, id))
    }

    fn read(&self, source: &dyn Source) -> Result<Value, Error> {
        source.json(&self.0)
    }

    fn invalid(&self, reason: impl std::fmt::Display) -> Error {
        Error::new(format!("{}: {reason}", self.0))
    }

    fn array<'a>(&self, field: &'a Value, name: &str) -> Result<&'a [Value], Error> {
        field
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| self.invalid(format!("expected an array for {name}")))
    }

    fn text<'a>(&self, field: &'a Value, name: &str) -> Result<&'a str, Error> {
        field
            .as_str()
            .ok_or_else(|| self.invalid(format!("expected a string for {name}")))
    }

    fn integer<T: TryFrom<i64>>(&self, field: &Value, name: &str) -> Result<T, Error> {
        field
            .as_i64()
            .and_then(|n| T::try_from(n).ok())
            .ok_or_else(|| self.invalid(format!("invalid integer for {name}")))
    }

    fn float(&self, field: &Value, name: &str) -> Result<f32, Error> {
        field
            .as_f64()
            .map(|n| n as f32)
            .filter(|n| n.is_finite())
            .ok_or_else(|| self.invalid(format!("invalid number for {name}")))
    }
}

/// Non-networked tags are absent from the fact tables. Flatten them in the
/// order they appear, sharing both the source reads and the resulting spans.
#[derive(Default)]
struct OrderedTags {
    entries: HashMap<(&'static str, String), Vec<String>>,
}

impl OrderedTags {
    fn entries(
        &mut self,
        source: &dyn Source,
        registry: &'static str,
        tag: &str,
    ) -> Result<&[String], Error> {
        let key = (registry, tag.to_owned());
        if !self.entries.contains_key(&key) {
            self.resolve(source, registry, tag, &mut Vec::new())?;
        }
        Ok(&self.entries[&key])
    }

    fn resolve(
        &mut self,
        source: &dyn Source,
        registry: &'static str,
        tag: &str,
        stack: &mut Vec<String>,
    ) -> Result<(), Error> {
        let key = (registry, tag.to_owned());
        if self.entries.contains_key(&key) {
            return Ok(());
        }
        let file = File::resource(&format!("tags/{registry}"), tag);
        if stack.contains(&key.1) {
            return Err(file.invalid("cyclic tag"));
        }
        stack.push(key.1.clone());
        let json = file.read(source)?;
        let mut entries = Vec::new();
        for entry in file.array(&json["values"], "values")? {
            let id = file.text(entry.get("id").unwrap_or(entry), "tag member")?;
            if let Some(child) = id.strip_prefix('#') {
                self.resolve(source, registry, child, stack)?;
                for member in &self.entries[&(registry, child.to_owned())] {
                    if !entries.contains(member) {
                        entries.push(member.clone());
                    }
                }
            } else if !entries.iter().any(|entry| entry == id) {
                entries.push(id.to_owned());
            }
        }
        stack.pop();
        self.entries.insert(key, entries);
        Ok(())
    }
}

/// Keeps shared image spans shared when consumers need native Rust records.
struct Decoded<T>(HashMap<RawSpan, &'static [T]>)
where
    T: 'static;

impl<T> Default for Decoded<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> Decoded<T> {
    fn get<U: Pod, R>(
        &mut self,
        view: View<R>,
        span: Span<U>,
        decode: impl FnMut(&U) -> T,
    ) -> &'static [T] {
        if span.is_empty() {
            return &[];
        }
        self.0.entry(span.raw()).or_insert_with(|| {
            view.slice(span)
                .iter()
                .map(decode)
                .collect::<Vec<_>>()
                .leak()
        })
    }
}

/// Tag indices refer to the generated fact tables covered by the image key.
#[repr(transparent)]
#[derive(Clone, Copy, Pod, glowberry_bake::Zeroable)]
struct Tag(u32);

impl Tag {
    fn resolve(file: &File, registry: &str, name: &str) -> Result<Self, Error> {
        let name = name.trim_start_matches('#');
        let qualified;
        let name = if name.contains(':') {
            name
        } else {
            qualified = format!("minecraft:{name}");
            &qualified
        };
        let key = crate::TagKey::lookup(registry, name)
            .ok_or_else(|| file.invalid(format!("unknown {registry} tag {name}")))?;
        Ok(Self((u32::from(key.registry) << 16) | u32::from(key.index)))
    }

    fn key(self) -> crate::TagKey {
        crate::TagKey::new((self.0 >> 16) as u8, self.0 as u16)
    }
}
