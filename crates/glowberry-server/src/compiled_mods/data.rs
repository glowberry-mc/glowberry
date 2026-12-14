use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Cursor, Write},
    path::{Path, PathBuf},
};

use glowberry_bake::merge_tags;
use glowberry_data::{SERVER_JAR_SHA1, SERVER_JAR_SIZE, SERVER_JAR_URL};
use serde_json::Value;
use sha2::{Digest, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

use super::{Result, build_process::BuildProcess, content_hash, hex};
use crate::content::{self, AcceptedEula};

/// Keep the stock tree separate from the staged copy that mods change.
fn cached_inputs(eula: AcceptedEula, process: &BuildProcess) -> Result<PathBuf> {
    let cache = content::cache_dir().join("mod-data");
    let key = Sha256::new()
        .chain_update(SERVER_JAR_SHA1)
        .chain_update(SERVER_JAR_SIZE.to_le_bytes())
        .chain_update(SERVER_JAR_URL)
        .chain_update(glowberry_datagen::FINGERPRINT)
        .finalize();
    let inputs = cache.join(hex(&key));
    if inputs.is_dir() {
        return Ok(inputs);
    }

    fs::create_dir_all(&cache)?;
    let stage = tempfile::tempdir_in(&cache)?;
    let root = stage.path().canonicalize()?;
    // Java opens a path. Give it a private copy of the verified handle so
    // replacing the original after verification cannot change what runs.
    let jar = root.join("server.jar");
    io::copy(&mut content::build_jar(eula)?, &mut File::create(&jar)?)?;
    let pin = glowberry_datagen::Pin {
        url: SERVER_JAR_URL.to_owned(),
        sha1: hex(&SERVER_JAR_SHA1),
        size: SERVER_JAR_SIZE,
    };
    glowberry_datagen::generate(&jar, &root, pin, |command| process.run(command))?;
    // Servers sharing a cache may have generated the same inputs concurrently.
    if let Err(error) = fs::rename(root.join("generated"), &inputs)
        && !inputs.is_dir()
    {
        return Err(error.into());
    }
    Ok(inputs)
}

pub(super) fn vanilla(
    eula: AcceptedEula,
    process: &BuildProcess,
    generated: Option<&(PathBuf, [u8; 32])>,
    dest: &Path,
) -> Result<()> {
    let source = match generated {
        Some((path, _)) => path.clone(),
        None => cached_inputs(eula, process)?,
    };
    for file in files(&source, &[])? {
        copy(&source.join(&file), &dest.join(file))?;
    }
    if let Some((path, digest)) = generated
        && content_hash(dest, &[])? != *digest
    {
        return Err(format!("{} changed while preparing the build", path.display()).into());
    }

    let version = read_json(&dest.join("version.json"))?;
    if version["name"].as_str() != Some(glowberry_data::VERSION_NAME)
        || dest.join("compiled-mods.json").exists()
    {
        return Err(format!(
            "build inputs must be stock data for Minecraft {}",
            glowberry_data::VERSION_NAME
        )
        .into());
    }
    Ok(())
}

/// Merge tags and the staged inputs the build scripts still need. The
/// ZIP holds only mod content and the tag files those mods touched.
pub(super) fn merge(dest: &Path, mods: &[(&str, PathBuf)]) -> Result<Vec<u8>> {
    let mut content = BTreeSet::new();
    let mut tags = BTreeMap::new();
    for (id, input) in mods {
        if !input.is_dir() {
            continue;
        }
        for file in files(input, &[])? {
            let path = file.to_str().ok_or("mod data paths must be UTF-8")?;
            let (namespace, relative) = path.split_once('/').unwrap_or_default();
            let tag = relative.starts_with("tags/");
            let worldgen = [
                "worldgen/carver/",
                "worldgen/density_function/",
                "worldgen/feature/",
                "worldgen/material_condition/",
                "worldgen/material_rule/",
                "worldgen/noise/",
                "worldgen/noise_settings/",
                "worldgen/placed_feature/",
            ]
            .iter()
            .any(|prefix| relative.starts_with(prefix));
            let supported = [
                "recipe/",
                "advancement/recipes/",
                "loot_table/chests/",
                "predicate/",
            ]
            .iter()
            .any(|prefix| relative.starts_with(prefix));
            let vanilla_loot =
                namespace == "minecraft" && relative.starts_with("loot_table/blocks/");
            let owned = namespace == *id;
            if !valid_resource_path(path)
                || !(tag && (owned || namespace == "minecraft")
                    || worldgen && (owned || namespace == "minecraft")
                    || owned && supported
                    || vanilla_loot)
            {
                return Err(format!("{id}: unsupported data file {path}").into());
            }

            let source = input.join(&file);
            let out = dest.join("data").join(&file);
            if tag {
                let upper = read_json(&source)?;
                let combined = match tags.remove(path) {
                    Some(previous) => merge_tags(previous, upper.clone()),
                    None => merge_tags(serde_json::json!({"values": []}), upper.clone()),
                }
                .map_err(|error| format!("{id}: {path}: {error}"))?;
                tags.insert(path.to_owned(), combined);
                if out.exists() {
                    let merged = merge_tags(read_json(&out)?, upper)
                        .map_err(|error| format!("{id}: {path}: {error}"))?;
                    write_json(&out, &merged)?;
                } else {
                    copy(&source, &out)?;
                }
            } else if content.contains(path) {
                return Err(format!("{id}: {path} is already supplied by another mod").into());
            } else {
                copy(&source, &out)?;
            }
            content.insert(path.to_owned());
        }
    }
    write_json(
        &dest.join("compiled-mods.json"),
        &serde_json::json!(mods.iter().map(|(id, _)| id).collect::<Vec<_>>()),
    )?;

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for file in content {
        let path = format!("data/{file}");
        zip.start_file(
            &path,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )?;
        if let Some(tag) = tags.remove(&file) {
            serde_json::to_writer(&mut zip, &tag)?;
        } else {
            zip.write_all(&fs::read(dest.join(path))?)?;
        }
    }
    Ok(zip.finish()?.into_inner())
}

fn valid_resource_path(path: &str) -> bool {
    path.bytes().all(|byte| {
        byte.is_ascii_lowercase()
            || byte.is_ascii_digit()
            || matches!(byte, b'_' | b'-' | b'.' | b'/')
    }) && path.ends_with(".json")
}

pub(super) fn files(root: &Path, ignore_at_root: &[&str]) -> Result<Vec<PathBuf>> {
    fn visit(root: &Path, relative: &Path, ignore: &[&str], out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(root.join(relative))? {
            let entry = entry?;
            if ignore.iter().any(|name| entry.file_name() == *name) {
                continue;
            }
            let path = relative.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                visit(root, &path, &[], out)?;
            } else if kind.is_file() {
                out.push(path);
            } else {
                return Err(format!(
                    "{} must be a regular file or directory",
                    entry.path().display()
                )
                .into());
            }
        }
        Ok(())
    }

    let mut out = Vec::new();
    visit(root, Path::new(""), ignore_at_root, &mut out)?;
    out.sort_unstable();
    Ok(out)
}

pub(super) fn copy(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination.parent().unwrap())?;
    fs::copy(source, destination)
        .map_err(|error| format!("copying {}: {error}", source.display()))?;
    Ok(())
}

fn read_json(path: &Path) -> Result<Value> {
    serde_json::from_reader(io::BufReader::new(File::open(path)?))
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut file = io::BufWriter::new(File::create(path)?);
    serde_json::to_writer(&mut file, value)?;
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_and_duplicate_mod_data() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one");
        let two = dir.path().join("two");
        let dest = dir.path().join("generated");
        let mods = &[("one", one.clone()), ("two", two.clone())];
        for file in ["two/recipe/test.json", "one/recipe/test.txt"] {
            let input = one.join(file);
            fs::create_dir_all(input.parent().unwrap()).unwrap();
            fs::write(&input, "{}").unwrap();
            let error = merge(&dest, mods).unwrap_err().to_string();
            assert_eq!(error, format!("one: unsupported data file {file}"));
            fs::remove_file(input).unwrap();
        }
        let file = "minecraft/loot_table/blocks/dirt.json";
        for root in [&one, &two] {
            let input = root.join(file);
            fs::create_dir_all(input.parent().unwrap()).unwrap();
            fs::write(input, "{}").unwrap();
        }
        let error = merge(&dest, mods).unwrap_err().to_string();
        assert_eq!(
            error,
            format!("two: {file} is already supplied by another mod")
        );
    }
}
