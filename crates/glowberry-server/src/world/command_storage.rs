//! Vanilla stores all command values of a namespace in one level file.
use super::{World, io::LevelFile};
use glowberry_nbt::Compound;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Storage(BTreeMap<String, Entry>);
struct Entry {
    data: Compound,
    dirty: bool,
    writable: bool,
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
        let (namespace, key) = id.split_once(':')?;
        self.state()
            .storage
            .0
            .get(namespace)?
            .data
            .compound("contents")?
            .compound(key)
    }

    pub(crate) fn store_command_data(&mut self, id: &str, value: Compound) {
        let Some((namespace, key)) = id.split_once(':') else {
            return;
        };
        if !valid(namespace) {
            return;
        }
        let entry = self
            .state_mut()
            .storage
            .0
            .entry(namespace.to_owned())
            .or_insert_with(|| Entry {
                data: Compound::new().with("contents", Compound::new()),
                dirty: false,
                writable: true,
            });
        if let Some(contents) = entry.data.compound_mut("contents") {
            contents.insert(key, value);
            entry.dirty = true;
        }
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
