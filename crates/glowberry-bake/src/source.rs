//! Where bakers read Minecraft's files from.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde_json::Value;
use xxhash_rust::xxh3::{Xxh3, xxh3_128};

use crate::Error;

/// A tree of files laid out as in the server jar, so paths start with
/// `data/<namespace>/`.
pub trait Source: Send + Sync {
    /// Which source this is, for image keys and messages. It names the
    /// place, not the contents: what a baker read is recorded in its image
    /// and checked against the source each time the image is opened.
    fn id(&self) -> [u8; 20];

    /// For messages.
    fn describe(&self) -> String;

    fn read(&self, path: &str) -> io::Result<Vec<u8>>;

    /// Every file under `dir`, relative to it with `/` separators, sorted.
    fn list(&self, dir: &str) -> io::Result<Vec<String>>;

    /// The namespaces under `data/`, sorted.
    fn namespaces(&self) -> io::Result<Vec<String>>;

    fn json(&self, path: &str) -> Result<Value, Error> {
        let bytes = self
            .read(path)
            .map_err(|e| Error::new(format!("{path} in {}: {e}", self.describe())))?;
        // Through `str`, as the generators parse their JSON, so the server
        // carries one copy of the parser.
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| Error::new(format!("{path} in {}: {e}", self.describe())))?;
        serde_json::from_str(text)
            .map_err(|e| Error::new(format!("{path} in {}: {e}", self.describe())))
    }

    /// Every JSON file of one kind (`recipe`, `worldgen/noise`) in every
    /// namespace, sorted by id. Folders below the kind's are part of the
    /// id, as in vanilla.
    fn resources(&self, kind: &str) -> Result<Vec<Resource>, Error> {
        let failed = |what: &str, e: io::Error| {
            Error::new(format!("listing {what} in {}: {e}", self.describe()))
        };
        let mut out = Vec::new();
        for namespace in self.namespaces().map_err(|e| failed("data", e))? {
            let dir = format!("data/{namespace}/{kind}");
            let files = match self.list(&dir) {
                Ok(files) => files,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(failed(&dir, e)),
            };
            out.extend(files.iter().filter_map(|file| {
                Some(Resource {
                    id: format!("{namespace}:{}", file.strip_suffix(".json")?),
                    path: format!("{dir}/{file}"),
                })
            }));
        }
        out.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }
}

/// One file found by [`Source::resources`].
#[derive(Debug, PartialEq, Eq)]
pub struct Resource {
    /// `namespace:path`.
    pub id: String,
    /// Where the source keeps it.
    pub path: String,
}

/// Where the source keeps the resource `id` of `kind`. An id without a
/// namespace is vanilla's, as Minecraft reads it.
pub fn resource_path(kind: &str, id: &str) -> String {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    format!("data/{namespace}/{kind}/{path}.json")
}

/// The data generator's output directory, as `cargo xtask datagen` leaves
/// it in `data/generated`. A developer's source.
pub struct DirSource {
    root: PathBuf,
    id: [u8; 20],
}

impl DirSource {
    /// The directory's identity is where it is. Its files can change in
    /// place, which the record each image keeps of its reads catches.
    pub fn new(root: &Path) -> Result<Self, Error> {
        let missing = || {
            Error::new(format!(
                "no vanilla data at {}. Run `cargo xtask datagen` first.",
                root.display()
            ))
        };
        if !root.join("version.json").is_file() {
            return Err(missing());
        }
        let canonical = fs::canonicalize(root).map_err(|_| missing())?;
        let mut id = [0; 20];
        id[..16].copy_from_slice(&xxh3_128(canonical.as_os_str().as_encoded_bytes()).to_le_bytes());
        Ok(Self {
            root: root.to_owned(),
            id,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Source for DirSource {
    fn id(&self) -> [u8; 20] {
        self.id
    }

    fn describe(&self) -> String {
        self.root.display().to_string()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        fs::read(self.root.join(path))
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| io::Error::other("a file name isn't UTF-8"))?;
                if entry.file_type()?.is_dir() {
                    walk(&entry.path(), &format!("{prefix}{name}/"), out)?;
                } else {
                    out.push(format!("{prefix}{name}"));
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        walk(&self.root.join(dir), "", &mut out)?;
        out.sort_unstable();
        Ok(out)
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(self.root.join("data"))? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                let name = entry.file_name().into_string();
                out.push(name.map_err(|_| io::Error::other("a namespace isn't UTF-8"))?);
            }
        }
        out.sort_unstable();
        Ok(out)
    }
}

/// A source that remembers every call a baker makes and hashes what each
/// returned, so an image can name exactly what it was baked from. Calls
/// are `read:<path>`, `list:<dir>` and `namespaces:`, each kept once: the
/// recipe book reads some tags hundreds of times.
pub(crate) struct Recorder<'a> {
    source: &'a dyn Source,
    calls: Mutex<Calls>,
}

#[derive(Default)]
struct Calls {
    order: Vec<String>,
    seen: HashSet<String>,
    hasher: Xxh3,
}

impl<'a> Recorder<'a> {
    pub fn new(source: &'a dyn Source) -> Self {
        Self {
            source,
            calls: Mutex::default(),
        }
    }

    /// The calls in order, and the hash of what they returned.
    pub fn finish(self) -> (Vec<String>, [u8; 16]) {
        let calls = self.calls.into_inner().unwrap();
        (calls.order, calls.hasher.digest128().to_le_bytes())
    }

    fn record(&self, call: String, answer: Result<&[u8], io::ErrorKind>) {
        let mut calls = self.calls.lock().unwrap();
        if calls.seen.insert(call.clone()) {
            feed(&mut calls.hasher, &call, answer);
            calls.order.push(call);
        }
    }

    fn record_names(&self, call: String, names: &io::Result<Vec<String>>) {
        let answer = names.as_ref().map(|names| joined(names));
        self.record(call, answer.as_deref().map_err(|e| e.kind()));
    }
}

/// Checks the calls an image recorded against `source` now: the hash of
/// what they return, or `None` if a call can't be made at all.
pub(crate) fn replay<'c>(
    source: &dyn Source,
    calls: impl Iterator<Item = &'c str>,
) -> Option<[u8; 16]> {
    let mut hasher = Xxh3::new();
    for call in calls {
        let answer = match call.split_once(':')? {
            ("read", path) => source.read(path),
            ("list", dir) => source.list(dir).map(|names| joined(&names)),
            ("namespaces", "") => source.namespaces().map(|names| joined(&names)),
            _ => return None,
        };
        feed(
            &mut hasher,
            call,
            answer.as_deref().map_err(io::Error::kind),
        );
    }
    Some(hasher.digest128().to_le_bytes())
}

/// One call and its answer. Only a missing file is an answer a baker can
/// act on; any other failure fails the bake, so it never reaches an image.
fn feed(hasher: &mut Xxh3, call: &str, answer: Result<&[u8], io::ErrorKind>) {
    hasher.update(&(call.len() as u64).to_le_bytes());
    hasher.update(call.as_bytes());
    match answer {
        Ok(bytes) => {
            hasher.update(&[1]);
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        Err(io::ErrorKind::NotFound) => hasher.update(&[0]),
        Err(_) => hasher.update(&[2]),
    }
}

fn joined(names: &[String]) -> Vec<u8> {
    names.join("\0").into_bytes()
}

impl Source for Recorder<'_> {
    fn id(&self) -> [u8; 20] {
        self.source.id()
    }

    fn describe(&self) -> String {
        self.source.describe()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let bytes = self.source.read(path);
        let answer = bytes.as_deref().map_err(io::Error::kind);
        self.record(format!("read:{path}"), answer);
        bytes
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let names = self.source.list(dir);
        self.record_names(format!("list:{dir}"), &names);
        names
    }

    fn namespaces(&self) -> io::Result<Vec<String>> {
        let names = self.source.namespaces();
        self.record_names("namespaces:".into(), &names);
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resources_keep_every_namespace() {
        let dir = std::env::temp_dir().join(format!("glowberry-bake-ns-{}", std::process::id()));
        for file in [
            "data/minecraft/worldgen/noise/cave.json",
            "data/minecraft/worldgen/noise/nested/deep.json",
            "data/mymod/worldgen/noise/glow.json",
            "data/othermod/recipe/cake.json",
        ] {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}").unwrap();
        }
        fs::write(dir.join("version.json"), "{}").unwrap();
        let source = DirSource::new(&dir).unwrap();

        let ids: Vec<_> = source
            .resources("worldgen/noise")
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            ids,
            ["minecraft:cave", "minecraft:nested/deep", "mymod:glow"]
        );
        for id in ids {
            source.json(&resource_path("worldgen/noise", &id)).unwrap();
        }
        assert_eq!(
            resource_path("recipe", "cake"),
            "data/minecraft/recipe/cake.json"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
