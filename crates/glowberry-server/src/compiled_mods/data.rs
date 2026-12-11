use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
};

use flate2::read::GzDecoder;
use glowberry_bake::{Source, merge_tags, zip::Archive};
use serde_json::Value;
use zip::{ZipWriter, write::SimpleFileOptions};

use super::{Result, content_hash};
use crate::content::{self, AcceptedEula};

const RELEASE_FACTS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mod-build-facts.zip.gz"));

/// Prepare the data tree read by the build scripts. A checkout can supply
/// datagen output. A release brings the reports and reads the rest from
/// the same pinned jar the server uses to bake its content.
pub(super) fn vanilla(
    eula: AcceptedEula,
    generated: Option<&(PathBuf, [u8; 32])>,
    dest: &Path,
) -> Result<()> {
    if let Some((generated, digest)) = generated {
        for file in files(generated, &[])? {
            copy(&generated.join(&file), &dest.join(file))?;
        }
        if content_hash(dest, &[])? != *digest {
            return Err(
                format!("{} changed while preparing the build", generated.display()).into(),
            );
        }
    } else {
        if RELEASE_FACTS.is_empty() {
            return Err(
                "Run cargo xtask datagen in GLOWBERRY_SOURCE or set GLOWBERRY_DATA_DIR.".into(),
            );
        }
        let mut input = Vec::new();
        GzDecoder::new(RELEASE_FACTS).read_to_end(&mut input)?;
        let mut archive = Archive::open(Cursor::new(input))?;
        let files: Vec<_> = archive.names().map(str::to_owned).collect();
        for name in files {
            let out = dest.join(&name);
            fs::create_dir_all(out.parent().unwrap())?;
            archive.copy(&name, 64 << 20, &mut File::create(out)?)?;
        }

        let jar = content::build_source(eula)?;
        for namespace in jar.namespaces()? {
            let parent = format!("data/{namespace}");
            for relative in jar.list(&parent)? {
                let path = format!("{parent}/{relative}");
                let out = dest.join(&path);
                fs::create_dir_all(out.parent().unwrap())?;
                fs::write(out, jar.read(&path)?)?;
            }
        }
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
        zip.start_file(&path, SimpleFileOptions::default())?;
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
