//! `/datapack create`: an empty pack in the world's folder, turned off.

use std::{fs, io, path::Path};

use glowberry_data::DATA_PACK_VERSION;
use serde::Serialize;
use serde_json::Value;
use tracing::warn;

use super::WORLD_DIR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateError {
    /// A name with a character that can't be used.
    Name,
    /// A name some systems keep for themselves.
    FullName,
    Exists,
    Io,
}

#[derive(Serialize)]
struct Meta {
    pack: Pack,
}

#[derive(Serialize)]
struct Pack {
    description: Value,
    min_format: u32,
    max_format: u32,
}

/// Makes the folder for a pack, its metadata and an empty `data` folder.
pub fn create(world: &Path, name: &str, description: Value) -> Result<(), CreateError> {
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-.".contains(&b);
    if name.is_empty() || matches!(name, "." | "..") || !name.bytes().all(allowed) {
        return Err(CreateError::Name);
    }
    if name.ends_with('.') || reserved(name) {
        return Err(CreateError::FullName);
    }
    let root = world.join(WORLD_DIR).join(name);
    match fs::symlink_metadata(&root) {
        Ok(_) => return Err(CreateError::Exists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(name, &error)),
    }
    let (major, _) = DATA_PACK_VERSION;
    let meta = Meta {
        pack: Pack {
            description,
            min_format: major,
            max_format: major,
        },
    };
    fs::create_dir_all(root.join("data"))
        .and_then(|()| {
            let text = serde_json::to_string_pretty(&meta).expect("JSON with string keys");
            fs::write(root.join("pack.mcmeta"), text)
        })
        .map_err(|error| failed(name, &error))
}

fn failed(name: &str, error: &io::Error) -> CreateError {
    warn!("can't create the data pack {name}: {error}");
    CreateError::Io
}

/// Device names Windows won't have as a file, whatever the extension.
fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().expect("a split has a first part");
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || stem
            .strip_prefix("com")
            .or(stem.strip_prefix("lpt"))
            .is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
}
