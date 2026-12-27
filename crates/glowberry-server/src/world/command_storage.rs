//! Vanilla stores all command values of a namespace in one level file.
use super::{World, io::LevelFile};
use glowberry_nbt::{Compound, Tag};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Storage(BTreeMap<String, Entry>);
struct Entry {
    data: Compound,
    dirty: bool,
    writable: bool,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            data: Compound::new().with("contents", Compound::new()),
            dirty: false,
            writable: true,
        }
    }
}

impl Entry {
    fn contents(&mut self) -> Option<&mut Compound> {
        self.data.compound_mut("contents")
    }
}

fn valid(namespace: &str) -> bool {
    !matches!(namespace, "" | "." | "..")
        && namespace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

impl Storage {
    pub(super) fn load<E: std::fmt::Display>(
        names: impl Iterator<Item = String>,
        read: impl Fn(&str) -> Result<Option<Compound>, E>,
    ) -> Self {
        let mut storage = Self::default();
        for name in names.filter(|s| valid(s)) {
            let path = format!("data/{name}/command_storage.dat");
            let (data, writable) = match read(&path) {
                Ok(Some(data)) => {
                    let valid = data.compound("contents").is_some();
                    (data, valid)
                }
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(%path,%error,"cannot read command storage");
                    (Compound::new(), false)
                }
            };
            storage.0.insert(
                name,
                Entry {
                    data,
                    writable,
                    dirty: false,
                },
            );
        }
        storage
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn open(dir: &std::path::Path) -> Self {
        let names = std::fs::read_dir(dir.join("data"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().into_string().ok());
        Self::load(names, |path| {
            glowberry_anvil::world_state::read_saved_data(&dir.join(path))
                .map(|v| v.map(|(data, _)| data))
        })
    }
}

impl World {
    pub(crate) fn command_storage_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.state()
            .storage
            .0
            .iter()
            .flat_map(|(namespace, entry)| {
                entry
                    .data
                    .compound("contents")
                    .into_iter()
                    .flat_map(Compound::iter)
                    .map(move |(key, _)| format!("{namespace}:{key}"))
            })
    }

    pub(crate) fn command_storage(&self, id: &str) -> Option<&Compound> {
        self.command_storage_tag(id)?.as_compound()
    }

    pub(crate) fn command_storage_tag(&self, id: &str) -> Option<&Tag> {
        let (namespace, key) = id.split_once(':')?;
        self.state()
            .storage
            .0
            .get(namespace)?
            .data
            .compound("contents")?
            .get(key)
    }

    /// Puts exactly this in a storage, even nothing, which no command can.
    #[cfg(test)]
    pub(crate) fn store_command_data(&mut self, id: &str, data: Compound) {
        let (namespace, key) = id.split_once(':').unwrap();
        let storages = &mut self.state_mut().storage.0;
        let entry = storages.entry(namespace.to_owned()).or_default();
        entry.contents().unwrap().insert(key, data);
        entry.dirty = true;
    }

    /// Whether the next save writes a namespace's file.
    #[cfg(test)]
    pub(crate) fn command_storage_unsaved(&self, namespace: &str) -> bool {
        let entry = self.state().storage.0.get(namespace);
        entry.is_some_and(|entry| entry.dirty)
    }

    /// Changes a storage in place. One starts when something first goes in
    /// it and is gone once nothing is left. `change` also says through its
    /// second argument whether it changed anything, which has it saved.
    pub(crate) fn edit_command_storage<E>(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut Tag, &mut bool) -> Result<usize, E>,
    ) -> Result<usize, E> {
        let mut fresh = Tag::compound(Compound::new());
        let mut changed = false;
        let Some((namespace, key)) = id.split_once(':').filter(|(name, _)| valid(name)) else {
            return change(&mut fresh, &mut changed);
        };
        let is_empty = |tag: &Tag| tag.as_compound().is_some_and(Compound::is_empty);
        let storages = &mut self.state_mut().storage.0;
        if let Some(entry) = storages.get_mut(namespace)
            && let Some(contents) = entry.contents()
            && let Some(old) = contents.get_mut(key)
        {
            let result = change(old, &mut changed);
            if changed {
                if is_empty(old) {
                    contents.remove(key);
                }
                entry.dirty = true;
            }
            return result;
        }
        let result = change(&mut fresh, &mut changed);
        // A path may have created parents without reaching a writable leaf.
        // Only a successful write installs a new storage.
        if matches!(result, Ok(1..)) && !is_empty(&fresh) {
            let entry = storages.entry(namespace.to_owned()).or_default();
            if let Some(contents) = entry.contents() {
                contents.insert(key, fresh);
                entry.dirty = true;
            }
        }
        result
    }

    pub(super) fn save_command_storage(&mut self) {
        let files: Vec<_> = self
            .state_mut()
            .storage
            .0
            .iter_mut()
            .filter_map(|(name, entry)| {
                (entry.writable && std::mem::take(&mut entry.dirty)).then(|| {
                    LevelFile::CommandStorage(
                        format!("data/{name}/command_storage.dat"),
                        entry.data.clone(),
                    )
                })
            })
            .collect();
        for file in files {
            self.save_file(file);
        }
    }
}
