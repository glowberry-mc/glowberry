//! The loot tables, predicates, item modifiers and number providers that data
//! packs hold, kept as the text of their files. The server reads one the first
//! time something uses it.
//!
//! Vanilla's own loot tables are baked records (see `loot.rs`). Its few
//! predicates and number providers are here as text, in a section of the data
//! image that nothing opens until one is asked for by name.

use std::sync::OnceLock;

use glowberry_bake::{Span, View};

use crate::{
    bake::{definitions::Stock, section},
    generation::current,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Kind {
    LootTable,
    Predicate,
    ItemModifier,
    IntProvider,
    FloatProvider,
}

impl Kind {
    pub const ALL: [Self; 5] = [
        Self::LootTable,
        Self::Predicate,
        Self::ItemModifier,
        Self::IntProvider,
        Self::FloatProvider,
    ];

    /// The folder its files are in, under each namespace.
    pub fn dir(self) -> &'static str {
        match self {
            Self::LootTable => "loot_table",
            Self::Predicate => "predicate",
            Self::ItemModifier => "item_modifier",
            Self::IntProvider => "context_int_provider",
            Self::FloatProvider => "context_float_provider",
        }
    }

    pub fn of_dir(dir: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.dir() == dir)
    }
}

/// What a name leads to.
#[derive(Clone, Copy, Debug)]
pub enum Found<'a> {
    /// One of vanilla's loot tables, or a compiled mod's, as baked.
    Baked,
    /// The text of its file.
    Text(&'a str),
}

/// Where one entry's name and text sit in the blob.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Record {
    pub kind: Kind,
    pub name: (u32, u32),
    /// `None` hides one of vanilla's.
    pub text: Option<(u32, u32)>,
}

/// Everything packs add, replace or hide, sorted by kind and name.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Definitions<'a> {
    pub blob: &'a str,
    pub records: &'a [Record],
}

impl<'a> Definitions<'a> {
    fn text(&self, (start, len): (u32, u32)) -> &'a str {
        &self.blob[start as usize..][..len as usize]
    }

    fn get(&self, kind: Kind, name: &str) -> Option<Option<&'a str>> {
        let at = self
            .records
            .binary_search_by(|record| (record.kind, self.text(record.name)).cmp(&(kind, name)))
            .ok()?;
        Some(self.records[at].text.map(|text| self.text(text)))
    }

    /// What a full name leads to with these in place.
    pub fn find(&self, kind: Kind, name: &str) -> Option<Found<'a>> {
        match self.get(kind, name) {
            Some(text) => text.map(Found::Text),
            None => stock(kind, name),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (Kind, &'a str, Option<&'a str>)> {
        self.records.iter().map(|record| {
            let text = record.text.map(|text| self.text(text));
            (record.kind, self.text(record.name), text)
        })
    }
}

fn stock_texts() -> View<Span<Stock>> {
    static STOCK: OnceLock<View<Span<Stock>>> = OnceLock::new();
    *STOCK.get_or_init(|| section(|root| root.definitions))
}

fn stock(kind: Kind, name: &str) -> Option<Found<'static>> {
    if kind == Kind::LootTable {
        return crate::loot::named_table(name).map(|_| Found::Baked);
    }
    let view = stock_texts();
    let entries = view.slice(*view);
    let at = entries
        .binary_search_by(|entry| (entry.kind, view.str(entry.name)).cmp(&(kind as u32, name)))
        .ok()?;
    Some(Found::Text(view.str(entries[at].text)))
}

/// The full names vanilla's own data has.
pub fn stock_names(kind: Kind) -> Vec<String> {
    if kind == Kind::LootTable {
        return crate::loot::names();
    }
    let view = stock_texts();
    let entries = view.slice(*view).iter();
    entries
        .filter(|entry| entry.kind == kind as u32)
        .map(|entry| view.str(entry.name).to_owned())
        .collect()
}

/// Whether a pack brings or hides anything at all. When none does, which
/// costs one read to find out, only what is baked applies.
#[inline]
pub fn any() -> bool {
    current().definitions.is_some()
}

/// Shows `read` what a full name leads to, or `None` if there is no such
/// thing.
pub fn find<R>(kind: Kind, name: &str, read: impl FnOnce(Option<Found<'_>>) -> R) -> R {
    #[cfg(not(target_arch = "wasm32"))]
    if crate::reload::previewing() {
        return crate::reload::previewed_definitions(|found| {
            read(match found {
                Some(found) => found.find(kind, name),
                None => stock(kind, name),
            })
        });
    }
    read(match current().definitions {
        Some(found) => found.find(kind, name),
        None => stock(kind, name),
    })
}

/// Whether packs say anything about this name, so that what is baked under
/// it doesn't apply.
pub fn replaced(kind: Kind, name: &str) -> bool {
    current()
        .definitions
        .is_some_and(|found| found.get(kind, name).is_some())
}

/// Everything packs bring or hide, with `None` for the text of what they
/// hide.
pub fn each(mut show: impl FnMut(Kind, &str, Option<&str>)) {
    let mut all = |found: Option<&Definitions<'_>>| {
        for (kind, name, text) in found.into_iter().flat_map(Definitions::iter) {
            show(kind, name, text);
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    if crate::reload::previewing() {
        return crate::reload::previewed_definitions(all);
    }
    all(current().definitions);
}

/// Every full name there is, sorted.
pub fn names(kind: Kind) -> Vec<String> {
    let mut names = stock_names(kind);
    if let Some(found) = current().definitions {
        names.retain(|name| found.get(kind, name).is_none());
        let own = found.iter();
        let own = own.filter(|(of, _, text)| *of == kind && text.is_some());
        names.extend(own.map(|(_, name, _)| name.to_owned()));
    }
    names.sort_unstable();
    names
}
