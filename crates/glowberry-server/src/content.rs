//! Checks the content images at startup, baking any that are missing,
//! damaged or out of date, so a problem stops the server before the world
//! opens rather than mid-tick. Each image is read into memory when its
//! content is first used.
//!
//! The source is the data generator's output: `GLOWBERRY_DATA_DIR`, or the
//! checkout's `data/generated` this binary was built in. Release artefacts
//! look for `data/generated` in the working directory. Reading the server
//! jar itself, with the EULA check and the download, comes next.
//! Images go in `cache/<version>` in the working directory, or under
//! `GLOWBERRY_CACHE`.

use std::{env, path::PathBuf};

use glowberry_bake::{DirSource, Source};
use glowberry_data::VERSION_NAME;

const DEFAULT_DATA_DIR: &str = match option_env!("GLOWBERRY_BUILD_DATA_DIR") {
    Some(path) => path,
    None => concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/generated"),
};

pub fn open() -> Result<(), String> {
    let data = env::var_os("GLOWBERRY_DATA_DIR")
        .map_or_else(|| PathBuf::from(DEFAULT_DATA_DIR), PathBuf::from);
    let source = DirSource::new(&data).map_err(|e| e.to_string())?;
    // The binary's fact tables and the content must come from one version.
    // No baker reads this file, so reading it here doesn't record it.
    let version = source.json("version.json").map_err(|e| e.to_string())?;
    let version = version["name"].as_str().unwrap_or("an unknown version");
    if version != VERSION_NAME {
        return Err(format!(
            "{} holds Minecraft {version}'s data, but this build of Glowberry is for {VERSION_NAME}",
            data.display(),
        ));
    }
    let cache = env::var_os("GLOWBERRY_CACHE")
        .map_or_else(|| PathBuf::from("cache"), PathBuf::from)
        .join(VERSION_NAME);
    glowberry_bake::configure(Box::new(source), cache).map_err(|e| e.to_string())?;
    // Through the crates' specs, not their code, which a flat world may
    // never run.
    for image in [
        glowberry_data::IMAGE,
        glowberry_terrain::IMAGE,
        glowberry_features::IMAGE,
    ] {
        glowberry_bake::check(&image).map_err(|e| e.to_string())?;
    }
    Ok(())
}
