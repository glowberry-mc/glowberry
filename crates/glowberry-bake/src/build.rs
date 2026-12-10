//! For content crates' build scripts: the fingerprint that goes into their
//! image keys.
//!
//! It hashes the files that decide what a crate's images hold and how their
//! records are laid out (`src/bake.rs` and `src/bake/`), and the generated
//! fact tables the baker reads. Nobody bumps a version: a stale image read
//! with new layouts would be silent garbage, and a forgotten bump is how that
//! happens. Hashing too much only costs a rebake.

use std::{fs, path::Path};

use xxhash_rust::xxh3::Xxh3;

/// Collects a crate's fingerprint inputs.
#[derive(Default)]
pub struct Fingerprint {
    hasher: Xxh3,
}

impl Fingerprint {
    pub fn new() -> Self {
        Self::default()
    }

    /// A source file or directory, relative to the crate. The build script
    /// reruns when it changes.
    pub fn watch(&mut self, path: &str) -> &mut Self {
        println!("cargo:rerun-if-changed={path}");
        self.add(Path::new(path));
        self
    }

    /// A file the build script itself generated, such as a fact table.
    /// Only its name and contents count, so the output directory's path
    /// doesn't.
    pub fn generated(&mut self, path: &Path) -> &mut Self {
        let name = path
            .file_name()
            .expect("a generated file")
            .to_string_lossy();
        self.file(&name, path);
        self
    }

    /// Every file a build script generated into `dir` (its `OUT_DIR`), by
    /// name. Call it once the script has written them all.
    pub fn generated_dir(&mut self, dir: &Path) -> &mut Self {
        let mut files: Vec<_> = fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        for file in files {
            self.generated(&file);
        }
        self
    }

    fn add(&mut self, path: &Path) {
        if path.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                .map(|entry| entry.unwrap().path())
                .collect();
            entries.sort();
            for entry in entries {
                self.add(&entry);
            }
        } else if path.exists() {
            self.file(&path.to_string_lossy().replace('\\', "/"), path);
        }
    }

    fn file(&mut self, label: &str, path: &Path) {
        let bytes = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        self.hasher.update(label.as_bytes());
        self.hasher.update(&(bytes.len() as u64).to_le_bytes());
        self.hasher.update(&bytes);
    }

    /// Hands the fingerprint to the crate as `GLOWBERRY_BAKE_FINGERPRINT`,
    /// for [`crate::fingerprint`].
    pub fn emit(&self) {
        println!(
            "cargo:rustc-env=GLOWBERRY_BAKE_FINGERPRINT={:016x}",
            self.hasher.digest()
        );
    }
}
