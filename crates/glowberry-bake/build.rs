//! Records what goes into every image key besides a crate's own
//! fingerprint: the target triple, since records are laid out natively, and
//! a hash of this crate's source, since it decides the format, with the
//! workspace's `Cargo.lock`, since the bakers' encoders (serde_json above
//! all) are dependencies whose versions change what they write. Their
//! features can't be seen from here; `store::encoder` asks them at run time.

use std::{
    fs,
    hash::{DefaultHasher, Hasher},
    path::Path,
};

fn main() {
    let target = std::env::var("TARGET").unwrap();
    println!("cargo:rustc-env=GLOWBERRY_BAKE_TARGET={target}");
    println!("cargo:rerun-if-changed=src");
    let mut hasher = DefaultHasher::new();
    hash_dir(Path::new("src"), &mut hasher);
    // Hashing every locked version rebakes on any dependency bump, which
    // costs a second or two; missing one that matters would be silent.
    let lock = Path::new("../../Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock.display());
    hasher.write(&fs::read(lock).expect("the workspace's Cargo.lock"));
    println!(
        "cargo:rustc-env=GLOWBERRY_BAKE_FORMAT={:016x}",
        hasher.finish()
    );
}

fn hash_dir(dir: &Path, hasher: &mut DefaultHasher) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            hash_dir(&path, hasher);
        } else {
            hasher.write(path.to_string_lossy().as_bytes());
            hasher.write(&fs::read(&path).unwrap());
        }
    }
}
