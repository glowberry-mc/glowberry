//! Where bakers read Minecraft's files from.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::Value;
use xxhash_rust::xxh3::xxh3_128;

use crate::Error;

/// A tree of files laid out as in the server jar, so paths start with
/// `data/minecraft/`.
pub trait Source: Send + Sync {
    /// What the source holds, for image keys: the jar's SHA-1.
    fn id(&self) -> [u8; 20];

    /// For messages.
    fn describe(&self) -> String;

    fn read(&self, path: &str) -> io::Result<Vec<u8>>;

    /// Every file under `dir`, relative to it with `/` separators, sorted.
    fn list(&self, dir: &str) -> io::Result<Vec<String>>;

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
}

/// The data generator's output directory, as `cargo xtask datagen` leaves
/// it in `data/generated`. A developer's source.
pub struct DirSource {
    root: PathBuf,
    id: [u8; 20],
}

impl DirSource {
    /// The directory's identity is its `version.json`: datagen rewrites the
    /// whole tree for a new version.
    pub fn new(root: &Path) -> Result<Self, Error> {
        let version = fs::read(root.join("version.json")).map_err(|_| {
            Error::new(format!(
                "no vanilla data at {}. Run `cargo xtask datagen` first.",
                root.display()
            ))
        })?;
        let mut id = [0; 20];
        id[..16].copy_from_slice(&xxh3_128(&version).to_le_bytes());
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
}
