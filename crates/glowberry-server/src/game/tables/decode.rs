//! Reads definitions, from a pack's files or a command's arguments, and says
//! what is wrong with the ones that can't be read.

use std::borrow::Cow;

use glowberry_data::{
    StaticRegistry, SyncedRegistry, TagKey,
    definitions::{self, Kind},
};
use glowberry_nbt::{Compound, Tag};

use super::{Definition, Ran, Ref, Roll, commands::snbt};
use crate::game::commands;

pub(crate) type Decoded<T> = Result<T, String>;

/// How far parts can be nested in one definition.
const DEPTH: u16 = 128;

/// The parts of a scene that only some tables have. A table of a named type
/// has to have all that its modifiers and numbers read.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Needs(pub u16);

impl Needs {
    pub const THIS: Self = Self(1);
    pub const ORIGIN: Self = Self(1 << 1);
    pub const TOOL: Self = Self(1 << 2);
    pub const STATE: Self = Self(1 << 3);
    pub const BLOCK_ENTITY: Self = Self(1 << 4);
    pub const ATTACKER: Self = Self(1 << 5);
    pub const DIRECT: Self = Self(1 << 6);
    pub const HUNTER: Self = Self(1 << 7);
    pub const TARGET: Self = Self(1 << 8);
    pub const USER: Self = Self(1 << 9);
    pub const LEVEL: Self = Self(1 << 10);

    const NAMES: [&str; 11] = [
        "this",
        "origin",
        "tool",
        "block_state",
        "block_entity",
        "attacking_entity",
        "direct_attacking_entity",
        "last_damage_player",
        "target_entity",
        "interacting_entity",
        "enchantment_level",
    ];

    /// What a command has: whoever runs it, and where.
    pub const COMMAND: Self = Self(1 | 1 << 1);

    pub fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn beyond(self, given: Self) -> Self {
        Self(self.0 & !given.0)
    }

    pub fn names(self) -> String {
        let bits = Self::NAMES.iter().enumerate();
        let names = bits.filter(|(bit, _)| self.0 & (1 << bit) != 0);
        names.map(|(_, name)| *name).collect::<Vec<_>>().join(", ")
    }
}

/// Reads one definition, and keeps note of what else it needs.
#[derive(Default)]
pub(crate) struct Decoder {
    /// The definitions it names, and how deep in this one each is.
    pub(super) refs: Vec<(Kind, Box<str>, u16)>,
    pub(super) needs: Needs,
    depth: u16,
    pub(super) deepest: u16,
    /// The bytes of the parts that `weigh` has been through.
    weighed: usize,
}

impl Decoder {
    /// Reads a part inside another.
    pub(super) fn nest<T>(&mut self, read: impl FnOnce(&mut Self) -> Decoded<T>) -> Decoded<T> {
        if self.depth == DEPTH {
            return Err(format!("Nested more than {DEPTH} deep"));
        }
        self.depth += 1;
        self.deepest = self.deepest.max(self.depth);
        let read = read(self);
        self.depth -= 1;
        read
    }

    /// Reads a part and says how many steps each use of it takes, going by
    /// its size. The parts in it that are weighed themselves don't count.
    pub(super) fn weigh<T>(
        &mut self,
        tag: &Tag,
        read: impl FnOnce(&mut Self) -> Decoded<T>,
    ) -> Decoded<(T, u32)> {
        let before = self.weighed;
        let read = read(self)?;
        let whole = super::bytes(tag);
        let own = whole.saturating_sub(self.weighed - before);
        self.weighed = before + whole;
        Ok((read, 1 + super::steps(own / super::STEP)))
    }

    pub(super) fn need(&mut self, needs: Needs) {
        self.needs = self.needs.and(needs);
    }

    /// Reads tests, which can ask about what isn't there: they just fail.
    pub(super) fn asking<T>(&mut self, read: impl FnOnce(&mut Self) -> Decoded<T>) -> Decoded<T> {
        let needs = self.needs;
        let read = read(self);
        self.needs = needs;
        read
    }

    /// Another definition by name. It has to exist already.
    pub(super) fn refer<T: Definition>(&mut self, name: &str) -> Decoded<Ref<T>> {
        let name = identifier(name)?;
        if !definitions::find(T::KIND, &name, |found| found.is_some()) {
            return Err(unknown(registry(T::KIND), &name));
        }
        self.note(T::KIND, &name);
        Ok(Ref::new(name))
    }

    pub(super) fn note(&mut self, kind: Kind, name: &str) {
        self.refs.push((kind, name.into(), self.depth));
    }
}

/// A definition and what reading it found out.
pub(super) fn file<T: Definition>(text: &str) -> (Decoded<T>, Decoder) {
    let mut decoder = Decoder::default();
    let read = serde_json::from_str(text)
        .map_err(|error| error.to_string())
        .and_then(|value| {
            let tag = tag(&value);
            let number = matches!(T::KIND, Kind::IntProvider | Kind::FloatProvider)
                && tag.as_double().is_some();
            if !number {
                Map::of(&tag)?;
            }
            T::read(&mut decoder, &tag)
        });
    (read, decoder)
}

pub(in crate::game) fn registry(kind: Kind) -> &'static str {
    match kind {
        Kind::LootTable => "minecraft:loot_table",
        Kind::Predicate => "minecraft:predicate",
        Kind::ItemModifier => "minecraft:item_modifier",
        Kind::IntProvider => "minecraft:context_int_provider",
        Kind::FloatProvider => "minecraft:context_float_provider",
    }
}

/// JSON as the tags a command would write. Unlike `commands::json_to_nbt`
/// this leaves mixed lists alone.
pub(super) fn tag(value: &serde_json::Value) -> Tag {
    use serde_json::Value;
    match value {
        Value::Array(items) => Tag::list(items.iter().map(tag).collect::<Box<[_]>>()),
        Value::Object(fields) => {
            let mut map = Compound::with_capacity(fields.len());
            for (key, value) in fields {
                if !value.is_null() {
                    map.insert(key.as_str(), tag(value));
                }
            }
            Tag::compound(map)
        }
        plain => commands::json_to_nbt(plain),
    }
}

pub(super) fn shown(tag: &Tag) -> String {
    snbt::write(tag, 1000).unwrap_or_default()
}

pub(super) fn unknown(registry: &str, name: &str) -> String {
    format!("Failed to get element {name} from registry {registry}")
}

pub(super) fn unknown_type(kind: &str, id: &str) -> String {
    format!("Unknown registry key in ResourceKey[minecraft:root / {kind}]: {id}")
}

/// Fails a definition over something vanilla has and Glowberry hasn't.
pub(super) fn unsupported(what: &str) -> String {
    format!("Glowberry doesn't support {what} yet")
}

pub(crate) fn identifier(name: &str) -> Decoded<Cow<'_, str>> {
    let named = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.');
    let (namespace, path) = name.split_once(':').unwrap_or(("", name));
    if !namespace.chars().all(named) || !path.chars().all(|c| named(c) || c == '/') {
        return Err(format!("Not a valid resource location: {name}"));
    }
    Ok(commands::normalise_id(name))
}

pub(super) fn text(tag: &Tag) -> Decoded<&str> {
    tag.as_str()
        .ok_or_else(|| format!("Not a string: {}", shown(tag)))
}

pub(super) fn integer(tag: &Tag) -> Decoded<i32> {
    match tag {
        Tag::Long(n) => Ok(*n as i32),
        _ => tag.as_double().map(|n| n as i32).ok_or_else(not_number),
    }
}

pub(super) fn not_number() -> String {
    "Not a number".to_owned()
}

pub(super) fn double(tag: &Tag) -> Decoded<f64> {
    tag.as_double().ok_or_else(not_number)
}

pub(super) fn flag(tag: &Tag) -> Decoded<bool> {
    tag.as_bool().ok_or_else(not_number)
}

pub(super) fn list(tag: &Tag) -> Decoded<&[Tag]> {
    tag.as_list()
        .ok_or_else(|| format!("Not a list: {}", shown(tag)))
}

/// A list, or the one thing in place of a list.
pub(super) fn many(tag: &Tag) -> &[Tag] {
    tag.as_list().unwrap_or_else(|| std::slice::from_ref(tag))
}

/// One of a few names.
pub(super) fn choice<T: Copy>(tag: &Tag, names: &[(&str, T)]) -> Decoded<T> {
    let name = text(tag)?;
    let known = names.iter().find(|(known, _)| *known == name);
    known
        .map(|(_, value)| *value)
        .ok_or_else(|| format!("Unknown element name: {name}"))
}

#[derive(Clone, Copy)]
pub(crate) struct Map<'t> {
    pub tag: &'t Tag,
    pub fields: &'t Compound,
}

impl<'t> Map<'t> {
    pub fn of(tag: &'t Tag) -> Decoded<Self> {
        match tag.as_compound() {
            Some(fields) => Ok(Self { tag, fields }),
            None => Err(format!("Not a map: {}", shown(tag))),
        }
    }

    pub fn get(self, key: &str) -> Option<&'t Tag> {
        self.fields.get(key)
    }

    pub fn need(self, key: &str) -> Decoded<&'t Tag> {
        self.get(key)
            .ok_or_else(|| format!("No key {key} in MapLike[{}]", shown(self.tag)))
    }

    /// Its `type`, in full.
    pub fn kind(self) -> Decoded<Cow<'t, str>> {
        identifier(text(self.need("type")?)?)
    }

    /// A field that needn't be there, read by `read`.
    pub fn maybe<T>(
        self,
        key: &str,
        read: impl FnOnce(&'t Tag) -> Decoded<T>,
    ) -> Decoded<Option<T>> {
        self.get(key).map(read).transpose()
    }

    pub fn flag(self, key: &str, default: bool) -> Decoded<bool> {
        Ok(self.maybe(key, flag)?.unwrap_or(default))
    }
}

pub(super) fn plain(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

pub(super) fn id_of(registry: &str, name: &str) -> Option<u32> {
    StaticRegistry::get(registry)
        .and_then(|entries| entries.id_of(name))
        .or_else(|| SyncedRegistry::get(registry).and_then(|entries| entries.id_of(name)))
}

/// One entry of a registry.
pub(super) fn entry(registry: &str, tag: &Tag) -> Decoded<u32> {
    let name = identifier(text(tag)?)?;
    id_of(registry, &name).ok_or_else(|| unknown(registry, &name))
}

/// Some entries of a registry: a tag, or any number of them by name.
pub(super) enum Names {
    Tag(TagKey),
    Ids(Box<[u16]>),
}

impl Names {
    pub fn read(registry: &str, tag: &Tag) -> Decoded<Self> {
        if let Some(name) = tag.as_str().and_then(|name| name.strip_prefix('#')) {
            return Self::tag(registry, name).map(Self::Tag);
        }
        let names = many(tag).iter();
        let ids = names.map(|name| Ok(entry(registry, name)? as u16));
        Ok(Self::Ids(ids.collect::<Decoded<_>>()?))
    }

    pub fn tag(registry: &str, name: &str) -> Decoded<TagKey> {
        let name = identifier(name)?;
        TagKey::lookup(registry, &name)
            .ok_or_else(|| format!("Missing tag: '{name}' in '{registry}'"))
    }

    pub fn has(&self, id: u32) -> bool {
        match self {
            Self::Tag(tag) => tag.contains(id),
            Self::Ids(ids) => ids.iter().any(|&own| u32::from(own) == id),
        }
    }

    /// All of them, counted before anything goes through them.
    pub fn members(&self, roll: &Roll<'_>) -> Ran<&[u16]> {
        let ids = match self {
            Self::Tag(tag) => tag.ids(),
            Self::Ids(ids) => ids,
        };
        roll.spend(super::steps(ids.len()))?;
        Ok(ids)
    }
}

/// A number, or the least and the most it can be.
#[derive(Clone, Copy, Default)]
pub(super) struct Bounds {
    min: Option<f64>,
    max: Option<f64>,
}

impl Bounds {
    pub fn read(tag: &Tag) -> Decoded<Self> {
        if let Some(exact) = tag.as_double() {
            return Ok(Self {
                min: Some(exact),
                max: Some(exact),
            });
        }
        let map = Map::of(tag)?;
        Ok(Self {
            min: map.maybe("min", double)?,
            max: map.maybe("max", double)?,
        })
    }

    pub fn hold(self, value: f64) -> bool {
        self.min.is_none_or(|min| value >= min) && self.max.is_none_or(|max| value <= max)
    }

    /// For bounds read as integers.
    pub fn whole(tag: &Tag) -> Decoded<Self> {
        let Self { min, max } = Self::read(tag)?;
        Ok(Self {
            min: min.map(f64::trunc),
            max: max.map(f64::trunc),
        })
    }
}
