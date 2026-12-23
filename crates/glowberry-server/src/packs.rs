//! Data packs: finding them, settling which are on, and saying what Glowberry
//! does with what they hold. Advancements, block transformers and supported recipes
//! feed the data image. Functions go to the game thread, which compiles them.
//! Other resources are reported, and unsafe changes stop the world opening.
//!
//! Packs come from `mods/` beside the server, for every world, and from the
//! world's `datapacks/`, as vanilla's do. `docs/extensibility.md` has the
//! design.

pub(crate) mod meta;
#[cfg(not(target_arch = "wasm32"))]
mod policy;
#[cfg(not(target_arch = "wasm32"))]
mod report;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::{fs, io, io::Read};

use glowberry_anvil::LevelData;
#[cfg(not(target_arch = "wasm32"))]
use glowberry_bake::zip::Archive;
#[cfg(not(target_arch = "wasm32"))]
use glowberry_data::packs::experiment_packs;
#[cfg(not(target_arch = "wasm32"))]
use tracing::{info, warn};

use meta::Meta;
#[cfg(not(target_arch = "wasm32"))]
use report::Report;

/// Where packs for every world live, beside `plugins/`.
pub const MODS_DIR: &str = "mods";
/// The world's own pack folder, as in vanilla.
const WORLD_DIR: &str = "datapacks";
/// The id of vanilla's own pack in `level.dat`. Glowberry bakes it in.
const VANILLA: &str = "vanilla";
/// A `pack.mcmeta` is a few hundred bytes; this is room for a long description.
const MAX_META: u64 = 1 << 20;

/// A pack found in a folder, with its metadata read.
struct Found {
    /// `file/<name>` for a world's pack, as vanilla names it, or `mods/<name>`.
    id: String,
    path: PathBuf,
    zip: bool,
    meta: Meta,
}

/// Where a listed pack comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Mods,
    World,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: Box<str>,
    pub origin: Origin,
    pub enabled: bool,
}

/// The packs of a world beyond the baked one, for `/datapack list`: those
/// that are on, lowest first, then the world's that are off. Empty on a
/// stock server, where it holds no heap.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Packs {
    listed: Vec<Listed>,
}

/// A function or function tag file, and the pack it came from.
pub struct FunctionFile {
    pub id: String,
    pub pack: String,
    pub bytes: Vec<u8>,
}

/// What the enabled packs hold for `/function`, until the game compiles it.
#[derive(Default)]
pub struct FunctionFiles {
    /// One file per id, from the highest pack that has it.
    pub functions: Vec<FunctionFile>,
    /// Every file, lowest pack first: a tag adds to those below.
    pub tags: Vec<FunctionFile>,
}

impl Packs {
    pub fn enabled(&self) -> impl Iterator<Item = &Listed> {
        self.listed.iter().filter(|pack| pack.enabled)
    }

    /// Packs that could be turned on.
    pub fn available(&self) -> impl Iterator<Item = &Listed> {
        self.listed.iter().filter(|pack| !pack.enabled)
    }
}

/// The world's pack lists, as `level.dat` keeps them.
#[derive(Debug, PartialEq, Eq)]
pub struct Lists {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

const CARTS: &str = "minecart_improvements";

pub(crate) fn has_feature(level: &LevelData, feature: &str) -> bool {
    let target = meta::feature_id(feature);
    match level.enabled_features() {
        Some(flags) => flags
            .into_iter()
            .any(|flag| meta::feature_id(flag) == target),
        None => target == Some(meta::VANILLA_FLAG),
    }
}

pub(crate) fn improved_carts(level: &LevelData) -> bool {
    has_feature(level, CARTS)
}

pub(crate) fn check_features(world: &Path, level: &LevelData) -> Result<(), String> {
    if let Some(flag) = level.enabled_features().and_then(|flags| {
        flags
            .into_iter()
            .find(|flag| !matches!(meta::feature_id(flag), Some(meta::VANILLA_FLAG | CARTS)))
    }) {
        return Err(format!(
            "{} was made with the experimental feature {flag}, which Glowberry doesn't have",
            world.display()
        ));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub struct Opened {
    pub packs: Packs,
    pub lists: Option<Lists>,
    pub recipes: Option<glowberry_bake::MemorySource>,
    pub functions: FunctionFiles,
}

/// Finds the packs for a world, settles which are on and reports what each
/// holds that Glowberry doesn't apply. `level` is `None` for a world about to
/// be created. Returns the packs and, when the world has any of its own, the
/// lists to save. An error means the world can't be opened as it is.
#[cfg(not(target_arch = "wasm32"))]
pub fn open(mods: &Path, world: &Path, level: Option<&LevelData>) -> Result<Opened, String> {
    if let Some(level) = level {
        check_features(world, level)?;
    }
    let saved = level.and_then(LevelData::data_packs);
    let global = discover(mods, "mods", false, &[])?;
    let explicitly_enabled = saved.as_ref().map_or(&[][..], |(on, _)| on.as_slice());
    let local = discover(&world.join(WORLD_DIR), "file", true, explicitly_enabled)?;
    if saved.is_none() && global.is_empty() && local.is_empty() {
        return Ok(Opened {
            packs: Packs::default(),
            lists: None,
            recipes: None,
            functions: FunctionFiles::default(),
        });
    }

    let wants_features = |pack: &Found| {
        let wanted = !pack.meta.features.is_empty();
        if wanted {
            warn!(
                "data pack {} needs {}, which this world doesn't have; leaving it off",
                pack.id,
                pack.meta.features.join(", ")
            );
        }
        wanted
    };
    let mut enabled: Vec<Found> = global
        .into_iter()
        .filter(|pack| !wants_features(pack))
        .collect();
    let globals = enabled.len();
    let Selection { on, off, lists } = select(saved, local, wants_features)?;
    enabled.extend(on);

    let mut functions = std::collections::BTreeMap::new();
    let mut tags = Vec::new();
    let mut recipes = std::collections::BTreeMap::new();
    let mut refusals = Vec::new();
    for pack in &enabled {
        let outcome = Report::scan(pack)
            .map_err(|e| format!("data pack {} can't be read: {e}", pack.id))
            .and_then(|report| {
                report.log(pack)?;
                let file = |(id, bytes): (String, Vec<u8>)| FunctionFile {
                    id,
                    pack: pack.id.clone(),
                    bytes,
                };
                tags.extend(report.function_tags.into_iter().map(file));
                for file in report.functions.into_iter().map(file) {
                    functions.insert(file.id.clone(), file);
                }
                recipes.extend(report.recipes);
                Ok(())
            });
        refusals.extend(outcome.err());
    }
    if !refusals.is_empty() {
        return Err(refusals.join("\n"));
    }

    let listed = |origin, enabled| {
        move |pack: Found| Listed {
            id: pack.id.into(),
            origin,
            enabled,
        }
    };
    let mut enabled = enabled.into_iter();
    let mut packs: Vec<Listed> = enabled
        .by_ref()
        .take(globals)
        .map(listed(Origin::Mods, true))
        .collect();
    packs.extend(enabled.map(listed(Origin::World, true)));
    packs.extend(off.into_iter().map(listed(Origin::World, false)));
    Ok(Opened {
        packs: Packs { listed: packs },
        functions: FunctionFiles {
            functions: functions.into_values().collect(),
            tags,
        },
        lists,
        recipes: (!recipes.is_empty()).then(|| glowberry_bake::MemorySource::new(recipes)),
    })
}

/// The packs in one folder, by file name. A folder that doesn't exist has
/// none. `strangers` says whether to mention entries that aren't packs:
/// `mods/` also holds mod crates and build output.
#[cfg(not(target_arch = "wasm32"))]
fn discover(
    dir: &Path,
    prefix: &str,
    strangers: bool,
    explicitly_enabled: &[&str],
) -> Result<Vec<Found>, String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "can't list data packs in {}: {error}",
                dir.display()
            ));
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|error| format!("can't list data packs in {}: {error}", dir.display()))?;
        if let Ok(name) = entry.file_name().into_string() {
            paths.push((name, entry.path()));
        }
    }
    if prefix == "file" {
        paths.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
    } else {
        paths.sort_by(|(a, _), (b, _)| a.cmp(b));
    }
    let mut found = Vec::new();
    for (name, path) in paths {
        let id = format!("{prefix}/{name}");
        // Vanilla follows links it has been told to trust. Glowberry has no
        // such list, and a pack folder isn't worth reading outside itself for.
        let kind = match file_type(&path) {
            Ok(Some(kind)) => kind,
            Ok(None) => continue,
            Err(error) => {
                unreadable(&id, error, explicitly_enabled)?;
                continue;
            }
        };
        let zip = kind.is_file() && name.ends_with(".zip");
        if kind.is_symlink() {
            warn!("ignoring {id}: it is a symbolic link");
            continue;
        }
        let bytes = if zip || kind.is_dir() {
            match read_meta(&path, zip) {
                Ok(bytes) => bytes,
                Err(error) => {
                    unreadable(&id, error, explicitly_enabled)?;
                    continue;
                }
            }
        } else {
            None
        };
        let Some(bytes) = bytes else {
            if strangers {
                info!("{id} isn't a data pack: no pack.mcmeta at its root");
            }
            continue;
        };
        let meta = match std::str::from_utf8(&bytes)
            .map_err(|_| "its pack.mcmeta isn't UTF-8".into())
            .and_then(meta::parse)
        {
            Ok(meta) => meta,
            Err(reason) => {
                warn!("ignoring data pack {id}: {reason}");
                continue;
            }
        };
        if meta.overlays.iter().any(|dir| dir == "..") {
            unreadable(
                &id,
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "an active overlay points outside the pack",
                ),
                explicitly_enabled,
            )?;
            continue;
        }
        if !zip {
            match contains_links(&path) {
                Ok(false) => {}
                Ok(true) => {
                    warn!("ignoring {id}: it contains a symbolic link");
                    continue;
                }
                Err(error) => {
                    unreadable(&id, error, explicitly_enabled)?;
                    continue;
                }
            }
        }
        found.push(Found {
            id,
            path,
            zip,
            meta,
        });
    }
    Ok(found)
}

#[cfg(not(target_arch = "wasm32"))]
fn unreadable(id: &str, error: io::Error, explicitly_enabled: &[&str]) -> Result<(), String> {
    if explicitly_enabled.contains(&id) {
        return Err(format!(
            "enabled data pack {id} can't be inspected: {error}"
        ));
    }
    warn!("ignoring data pack {id}: {error}");
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn file_type(path: &Path) -> io::Result<Option<fs::FileType>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta.file_type())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_meta(path: &Path, zip: bool) -> io::Result<Option<Vec<u8>>> {
    if zip {
        return Archive::open(fs::File::open(path)?)?.read("pack.mcmeta", MAX_META);
    }
    read_file(&path.join("pack.mcmeta"), MAX_META)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_file(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let Some(kind) = file_type(path)? else {
        return Ok(None);
    };
    if kind.is_symlink() {
        warn!("ignoring {}: it is a symbolic link", path.display());
    }
    if !kind.is_file() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is too large", path.display()),
        ));
    }
    Ok(Some(bytes))
}

#[cfg(not(target_arch = "wasm32"))]
fn contains_links(path: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() || (kind.is_dir() && contains_links(&entry.path())?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The world's packs, settled.
struct Selection {
    /// Those that are on, lowest first.
    on: Vec<Found>,
    /// Those that are off and could be turned on.
    off: Vec<Found>,
    /// What `level.dat` should say, if the world has pack lists at all.
    lists: Option<Lists>,
}

/// Settles which of the world's packs are on, as vanilla does at startup: the
/// saved order first, then packs seen for the first time, by id.
#[cfg(not(target_arch = "wasm32"))]
fn select(
    saved: Option<(Vec<&str>, Vec<&str>)>,
    found: Vec<Found>,
    wants_features: impl Fn(&Found) -> bool,
) -> Result<Selection, String> {
    let had_lists = saved.is_some();
    let (order, disabled) = saved.unwrap_or_else(|| (vec![VANILLA], Vec::new()));
    if let Some(experiment) = order
        .iter()
        .find(|id| **id != CARTS && experiment_packs().any(|pack| pack == **id))
    {
        return Err(format!(
            "level.dat turns on the experimental data pack {experiment}, which Glowberry \
             doesn't have"
        ));
    }

    let mut slots: Vec<Option<Found>> = found.into_iter().map(Some).collect();
    let mut on = Vec::new();
    let mut vanilla_at = None;
    for (index, id) in order.iter().enumerate() {
        if *id == CARTS || order[..index].contains(id) {
            continue;
        }
        if *id == VANILLA {
            vanilla_at = Some(on.len());
            continue;
        }
        match slots
            .iter_mut()
            .find(|slot| slot.as_ref().is_some_and(|pack| pack.id == *id))
        {
            Some(slot) if !wants_features(slot.as_ref().expect("checked above")) => {
                on.extend(slot.take());
            }
            Some(_) => {}
            None => warn!("data pack {id} is missing"),
        }
    }
    for slot in &mut slots {
        let Some(pack) = slot.as_ref() else {
            continue;
        };
        if !disabled.contains(&pack.id.as_str()) && !wants_features(pack) {
            info!("found new data pack {}, turning it on", pack.id);
            on.extend(slot.take());
        }
    }
    let off: Vec<Found> = slots.into_iter().flatten().collect();

    // Vanilla adds its pack last if it wasn't listed or disabled. If nothing
    // was selected it falls back to vanilla alone, even if it was disabled.
    let vanilla_disabled = disabled.contains(&VANILLA);
    if vanilla_at.is_none() && !vanilla_disabled {
        vanilla_at = Some(on.len());
    }
    let fallback = vanilla_at.is_none() && on.is_empty();
    if !fallback && vanilla_at != Some(0) {
        return Err(
            "level.dat selects data packs without vanilla at the bottom, which Glowberry can't do"
                .into(),
        );
    }
    // A stock world keeps a level.dat without the lists, as it was.
    // The empty-selection fallback also keeps the world's explicit choice.
    let lists = (!fallback && (had_lists || !on.is_empty() || !off.is_empty())).then(|| {
        let carts = order.contains(&CARTS);
        let mut disabled: Vec<String> = experiment_packs()
            .filter(|pack| !carts || *pack != CARTS)
            .map(str::to_owned)
            .chain(off.iter().map(|pack| pack.id.clone()))
            .collect();
        disabled.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        Lists {
            enabled: std::iter::once(VANILLA.to_owned())
                .chain(carts.then(|| CARTS.to_owned()))
                .chain(on.iter().map(|pack| pack.id.clone()))
                .collect(),
            disabled,
        }
    });
    // A pack that wants an experiment can't be turned on, so it isn't offered.
    let off = off
        .into_iter()
        .filter(|pack| pack.meta.features.is_empty())
        .collect();
    Ok(Selection { on, off, lists })
}
