//! The data-driven registries a client is sent as it joins, and the entries
//! data packs add to them.
//!
//! An entry's id is its index, and stays that for as long as the server runs.
//! What packs add goes after the entries this build has. [`extend`] is called
//! before the data image is checked, so every table in the image that goes by
//! an entry's id is baked from the same list.

use std::sync::OnceLock;

use crate::{SYNCED_REGISTRIES, bake};

/// A data-driven registry the client receives during configuration.
#[derive(Debug, PartialEq, Eq)]
pub struct SyncedRegistry {
    pub name: &'static str,
    /// Entry names. An entry's network id is its index.
    pub entries: &'static [&'static str],
    /// How many of them this build has, sorted. Those of packs follow, sorted
    /// by path and then by namespace, as vanilla sorts all of them.
    pub(crate) stock: usize,
    /// Position in the synced registry list and the image's section directory.
    pub(crate) index: usize,
    /// Stock entries that packs have files of their own for, ascending.
    pub(crate) replaced: &'static [u16],
}

/// The most entries a registry can have, and the most for one whose ids a
/// mob keeps in a byte.
const MAX_ENTRIES: usize = 4096;
const MAX_VARIANTS: usize = 256;

static EXTENDED: OnceLock<Vec<SyncedRegistry>> = OnceLock::new();

/// Sorts ids as vanilla does. The order is the same as that of whole ids
/// where they share a namespace, as the stock entries do.
fn order(id: &str) -> (&str, &str) {
    let (namespace, path) = id.split_once(':').unwrap_or(("", id));
    (path, namespace)
}

impl SyncedRegistry {
    /// Every registry, in the order they are sent.
    pub fn all() -> &'static [Self] {
        #[cfg(test)]
        if let Some(all) = trial::ALL.get() {
            return all;
        }
        EXTENDED.get().map_or(SYNCED_REGISTRIES, Vec::as_slice)
    }

    pub fn get(name: &str) -> Option<&'static Self> {
        Self::all().iter().find(|registry| registry.name == name)
    }

    pub fn id_of(&self, entry: &str) -> Option<u32> {
        let (stock, added) = self.entries.split_at(self.stock);
        let index = match stock.binary_search(&entry) {
            Ok(index) => index,
            Err(_) if added.is_empty() => return None,
            Err(_) => {
                let known = |other: &&str| order(other).cmp(&order(entry));
                stock.len() + added.binary_search_by(known).ok()?
            }
        };
        Some(index as u32)
    }

    /// Opens this registry's network NBT section once, dropping it when done.
    pub fn nbt_section(&self) -> bake::RegistryNbtSection {
        bake::registry_nbt(self.index)
    }

    /// An entry's full contents as network NBT, for clients that can't know
    /// them. Read transiently from the data image.
    pub fn entry_nbt(&self, index: usize) -> Box<[u8]> {
        assert!(
            index < self.entries.len(),
            "{} has no entry {index}",
            self.name
        );
        bake::entry_nbt(self.index, index)
    }

    /// Whether every entry in this registry is an unmodified vanilla stock entry.
    pub fn is_all_vanilla(&self) -> bool {
        self.entries.len() == self.stock && self.replaced.is_empty()
    }

    /// What an entry of a pack sounds like, for the registries of animals'
    /// voices: a sound's id and how far it carries, if the pack says. The key
    /// is one of the entry's fields, such as `ambient_sound`.
    pub fn voice(
        registry: &str,
        index: u8,
        baby: bool,
        key: &str,
    ) -> Option<(&'static str, Option<f32>)> {
        EXTENDED.get()?;
        bake::voices::voice(registry, index.into(), baby, key)
    }

    /// Whether a client with vanilla's data pack has an entry's contents.
    pub fn is_vanilla(&self, index: usize) -> bool {
        index < self.stock && self.replaced.binary_search(&(index as u16)).is_err()
    }
}

/// Whether packs can add entries to a registry, given the directory its files
/// are in, such as `damage_type`.
pub fn is_open(kind: &str) -> bool {
    bake::entries::is_open(kind)
}

/// The directories of the registries packs can add entries to.
pub fn open_kinds() -> impl Iterator<Item = &'static str> {
    bake::entries::open_kinds()
}

/// Stock files packs can replace, including existing transformers, such as
/// `data/minecraft/damage_type/fall.json`.
pub fn stock_files() -> impl Iterator<Item = String> {
    let kinds = SYNCED_REGISTRIES.iter().map(|registry| {
        let kind = bake::registry_dir(registry.name);
        (
            is_open(&kind) || registry.name == bake::transform::KEY,
            kind,
            registry.entries,
        )
    });
    kinds
        .filter(|(open, ..)| *open)
        .flat_map(|(_, kind, entries)| {
            entries
                .iter()
                .map(move |id| glowberry_bake::resource_path(&kind, id))
        })
        .chain([
            glowberry_bake::resource_path("test_instance", "minecraft:always_pass"),
            glowberry_bake::resource_path("test_environment", "minecraft:default"),
        ])
}

/// Names the entries packs have files for, as pairs of a registry's directory
/// and a full id. Nothing can have looked at the data image yet. A server does
/// this once: other entries need another process, since ids are kept all over.
pub fn extend<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<(), String> {
    let Some(extended) = extended(files)? else {
        return match EXTENDED.get() {
            None => Ok(()),
            Some(_) => Err(FIXED.into()),
        };
    };
    match EXTENDED.get() {
        None => drop(EXTENDED.set(extended)),
        Some(known) if *known == extended => {}
        Some(_) => return Err(FIXED.into()),
    }
    Ok(())
}

const FIXED: &str = "registry entries only change with a restart";

/// Every registry with the entries of packs, if they have any.
fn extended<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<Option<Vec<SyncedRegistry>>, String> {
    let mut files = files.into_iter().peekable();
    if files.peek().is_none() {
        return Ok(None);
    }
    let mut added: Vec<Vec<&str>> = vec![Vec::new(); SYNCED_REGISTRIES.len()];
    let mut replaced: Vec<Vec<u16>> = vec![Vec::new(); SYNCED_REGISTRIES.len()];
    for (kind, id) in files {
        let index = SYNCED_REGISTRIES
            .iter()
            .position(|registry| bake::registry_dir(registry.name) == kind)
            .ok_or_else(|| format!("{kind} isn't a registry clients are sent"))?;
        match SYNCED_REGISTRIES[index].entries.binary_search(&id) {
            Ok(entry) => replaced[index].push(entry as u16),
            Err(_) => added[index].push(id),
        }
    }
    let mut extended = Vec::with_capacity(SYNCED_REGISTRIES.len());
    for ((stock, mut new), mut replaced) in SYNCED_REGISTRIES.iter().zip(added).zip(replaced) {
        new.sort_unstable_by_key(|id| order(id));
        new.dedup();
        replaced.sort_unstable();
        replaced.dedup();
        let count = stock.entries.len() + new.len();
        let most = if stock.name.ends_with("_variant") {
            MAX_VARIANTS
        } else {
            MAX_ENTRIES
        };
        if count > most {
            return Err(format!(
                "the data packs bring {} to {count} entries, and Glowberry has room for {most}",
                stock.name
            ));
        }
        extended.push(SyncedRegistry {
            name: stock.name,
            entries: if new.is_empty() {
                stock.entries
            } else {
                let new = new.into_iter().map(|id| &*id.to_owned().leak());
                let all: Vec<_> = stock.entries.iter().copied().chain(new).collect();
                all.leak()
            },
            stock: stock.entries.len(),
            index: stock.index,
            replaced: replaced.leak(),
        });
    }
    Ok(Some(extended))
}

/// Entries for one thread's test alone.
#[cfg(test)]
pub(crate) mod trial {
    use super::*;

    thread_local! {
        pub(super) static ALL: std::cell::Cell<Option<&'static [SyncedRegistry]>> =
            const { std::cell::Cell::new(None) };
    }

    pub fn run<'a, T>(
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
        test: impl FnOnce() -> T,
    ) -> Result<T, String> {
        let extended = extended(files)?;
        ALL.set(extended.map(|all| &*all.leak()));
        let result = test();
        ALL.set(None);
        Ok(result)
    }
}

/// Checks that the tags packs' entries name are there, once the packs' tags
/// can be looked up. A client drops its connection over one that isn't.
pub fn check_tags() -> Result<(), String> {
    if EXTENDED.get().is_none() {
        return Ok(());
    }
    let data = bake::content();
    for reference in data.slice(data.registry_tags) {
        let [registry, tag, path] = reference.map(|text| data.str(text));
        if crate::TagKey::lookup(registry, tag).is_none() {
            return Err(format!("{path}: unknown {registry} tag #{tag}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_entries_are_found_by_name() {
        for registry in SyncedRegistry::all() {
            for (id, name) in registry.entries.iter().enumerate() {
                assert_eq!(registry.id_of(name), Some(id as u32));
                assert!(registry.is_vanilla(id));
            }
            assert_eq!(registry.id_of("minecraft:no such entry"), None);
        }
    }

    #[test]
    fn new_entries_sort_by_path_before_namespace() {
        let registry = SyncedRegistry {
            name: "test",
            entries: &["minecraft:b", "minecraft:c", "z:a", "a:b", "z:b", "a:b/c"],
            stock: 2,
            index: 0,
            replaced: &[1],
        };
        let mut added = registry.entries[2..].to_vec();
        added.sort_unstable_by_key(|id| order(id));
        assert_eq!(added, registry.entries[2..]);
        for (id, name) in registry.entries.iter().enumerate() {
            assert_eq!(registry.id_of(name), Some(id as u32));
        }
        assert_eq!(registry.id_of("a:a"), None);
        let vanilla: Vec<_> = (0..6).map(|id| registry.is_vanilla(id)).collect();
        assert_eq!(vanilla, [true, false, false, false, false, false]);
    }

    #[test]
    fn limits_count_stock_and_new_entries_once() {
        for (kind, limit) in [("damage_type", 4096), ("cat_variant", 256)] {
            let stock = SyncedRegistry::get(&format!("minecraft:{kind}")).unwrap();
            let names: Vec<_> = (0..=limit - stock.entries.len())
                .map(|i| format!("test:{i}"))
                .collect();
            let files = names.iter().map(|name| (kind, name.as_str()));
            assert!(extended(files.clone().skip(1).chain([(kind, stock.entries[0])])).is_ok());
            assert!(extended(files).is_err());
        }
    }
}
