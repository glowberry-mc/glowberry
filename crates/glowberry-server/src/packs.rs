//! Data packs: finding them, settling which are on, and reading what
//! Glowberry applies. Tags, recipes and advancements go to
//! `glowberry_data::reload`, functions to the game's commands, and block
//! transformers and entries of the registries clients are sent to the data
//! image, which only a start does. Other resources are reported, and unsafe
//! changes stop the world opening or the reload.
//!
//! Packs come from `mods/` beside the server, for every world, and from the
//! world's `datapacks/`, as vanilla's do. `docs/extensibility.md` has the
//! design.

#[cfg(not(target_arch = "wasm32"))]
mod create;
#[cfg(not(target_arch = "wasm32"))]
mod filter;
#[cfg(not(target_arch = "wasm32"))]
mod generation;
pub(crate) mod meta;
#[cfg(not(target_arch = "wasm32"))]
mod policy;
#[cfg(not(target_arch = "wasm32"))]
mod report;
#[cfg(not(target_arch = "wasm32"))]
mod select;
#[cfg(test)]
pub(crate) mod tests;

use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::{collections::BTreeMap, fs, io, io::Read, path::PathBuf};

use glowberry_anvil::LevelData;
#[cfg(not(target_arch = "wasm32"))]
use glowberry_bake::{MemorySource, Source, zip::Archive};
#[cfg(not(target_arch = "wasm32"))]
use glowberry_data::reload::Layer;
#[cfg(not(target_arch = "wasm32"))]
use tracing::{info, warn};

#[cfg(not(target_arch = "wasm32"))]
use crate::config::Config;
#[cfg(not(target_arch = "wasm32"))]
pub use create::{CreateError, create};
#[cfg(not(target_arch = "wasm32"))]
use meta::Meta;
#[cfg(not(target_arch = "wasm32"))]
use report::Report;
#[cfg(not(target_arch = "wasm32"))]
pub use select::{Refusal, Saved, Selection};

/// Where packs for every world live, beside `plugins/`.
pub const MODS_DIR: &str = "mods";
/// The world's own pack folder, as in vanilla.
const WORLD_DIR: &str = "datapacks";
/// The id of vanilla's own pack in `level.dat`. Glowberry bakes it in.
pub const VANILLA: &str = "vanilla";
/// A `pack.mcmeta` is a few hundred bytes; this is room for a long description.
const MAX_META: u64 = 1 << 20;

/// A pack found in a folder, with its metadata read.
#[cfg(not(target_arch = "wasm32"))]
pub struct Found {
    /// `file/<name>` for a world's pack, as vanilla names it, or `mods/<name>`.
    id: String,
    path: PathBuf,
    zip: bool,
    meta: Meta,
}

/// Where a listed pack comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    /// Shipped with the game for an experiment the world has.
    Feature,
    Mods,
    World,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: std::borrow::Cow<'static, str>,
    pub origin: Origin,
    pub enabled: bool,
}

impl Listed {
    pub fn new(id: &str, origin: Origin, enabled: bool) -> Self {
        Self {
            id: id.to_owned().into(),
            origin,
            enabled,
        }
    }
}

/// The packs of a world, for `/datapack`: those that are on, lowest first,
/// then the world's that are off. A stock server has only vanilla's own and
/// holds no heap.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Packs {
    /// Empty if there is nothing beyond vanilla's.
    listed: Vec<Listed>,
    /// Packs found that the world can't turn on for want of a feature.
    barred: Vec<String>,
}

static STOCK: [Listed; 1] = [Listed {
    id: std::borrow::Cow::Borrowed(VANILLA),
    origin: Origin::Builtin,
    enabled: true,
}];

/// A function or function tag file, and the pack it came from.
pub struct FunctionFile {
    pub id: String,
    pub pack: String,
    pub bytes: Vec<u8>,
}

/// What the enabled packs hold for `/function`, until it is compiled.
#[derive(Default)]
pub struct FunctionFiles {
    /// One file per id, from the highest pack that has it, sorted by id.
    pub functions: Vec<FunctionFile>,
    /// Every file, lowest pack first: a tag adds to those below.
    pub tags: Vec<FunctionFile>,
}

impl Packs {
    fn listed(&self) -> &[Listed] {
        if self.listed.is_empty() {
            &STOCK
        } else {
            &self.listed
        }
    }

    pub fn enabled(&self) -> impl Iterator<Item = &Listed> {
        self.listed().iter().filter(|pack| pack.enabled)
    }

    /// Packs that could be turned on.
    pub fn available(&self) -> impl Iterator<Item = &Listed> {
        self.listed().iter().filter(|pack| !pack.enabled)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn knows(&self, id: &str) -> bool {
        self.listed.iter().any(|pack| pack.id == id) || self.barred.iter().any(|known| known == id)
    }
}

/// Where a pack goes when it is turned on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum Place {
    First,
    Last,
    Before(String),
    After(String),
}

/// The world's pack lists, as `level.dat` keeps them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lists {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

const CARTS: &str = "minecart_improvements";
pub(crate) const WIRES: &str = "redstone_experiments";
pub(crate) const TRADES: &str = "trade_rebalance";

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct Features {
    pub carts: bool,
    pub trades: bool,
    pub wires: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Features {
    pub fn names(self) -> &'static [&'static str] {
        const BASE: &str = "minecraft:vanilla";
        const MINECARTS: &str = "minecraft:minecart_improvements";
        const REBALANCE: &str = "minecraft:trade_rebalance";
        const DUST: &str = "minecraft:redstone_experiments";
        match (self.carts, self.trades, self.wires) {
            (false, false, false) => &[BASE],
            (true, false, false) => &[BASE, MINECARTS],
            (false, true, false) => &[BASE, REBALANCE],
            (true, true, false) => &[BASE, REBALANCE, MINECARTS],
            (false, false, true) => &[BASE, DUST],
            (true, false, true) => &[BASE, DUST, MINECARTS],
            (false, true, true) => &[BASE, REBALANCE, DUST],
            (true, true, true) => &[BASE, REBALANCE, DUST, MINECARTS],
        }
    }

    pub fn write(self, level: &mut LevelData) {
        if self.carts || self.trades || self.wires {
            let flags: Vec<_> = self
                .names()
                .iter()
                .copied()
                .map(glowberry_nbt::Tag::string)
                .collect();
            level.data.insert("enabled_features", flags);
        }
    }

    fn allows(self, id: &str) -> bool {
        (id == CARTS && self.carts) || (id == TRADES && self.trades) || (id == WIRES && self.wires)
    }
}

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
        flags.into_iter().find(|flag| {
            !matches!(
                meta::feature_id(flag),
                Some(meta::VANILLA_FLAG | CARTS | TRADES | WIRES)
            )
        })
    }) {
        return Err(format!(
            "{} was made with the experimental feature {flag}, which Glowberry doesn't have",
            world.display()
        ));
    }
    Ok(())
}

/// What a level says about its packs.
#[cfg(not(target_arch = "wasm32"))]
pub fn saved(level: &LevelData) -> Saved {
    let owned = |ids: Vec<&str>| ids.into_iter().map(str::to_owned).collect();
    Saved {
        lists: level.data_packs().map(|(enabled, disabled)| Lists {
            enabled: owned(enabled),
            disabled: owned(disabled),
        }),
        features: Features {
            carts: improved_carts(level),
            trades: has_feature(level, TRADES),
            wires: has_feature(level, WIRES),
        },
    }
}

/// The folders packs are found in.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct Folders {
    pub mods: PathBuf,
    pub world: PathBuf,
}

/// Why the folders are being looked through.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub enum Look<'a> {
    /// To load the packs, with any new ones turned on.
    Load,
    /// To load them again after turning one on or off. As in vanilla, only
    /// those an earlier look found count.
    Known(&'a Packs),
    /// To list them.
    List,
}

/// Looks through the folders and settles which packs are on. To load them,
/// an enabled pack that can't be inspected is an error, so that it isn't
/// taken off the list. Just to look, it is left out.
#[cfg(not(target_arch = "wasm32"))]
pub fn find(folders: &Folders, saved: Saved, look: Look<'_>) -> Result<Selection, String> {
    let load = !matches!(look, Look::List);
    let mut mods = discover(&folders.mods, "mods", false, &[])?;
    mods.retain(|pack| {
        let wanted = &pack.meta.features;
        if !wanted.is_empty() {
            warn!(
                "data pack {} needs {}, which a pack for every world can't have; leaving it off",
                pack.id,
                wanted.join(", ")
            );
        }
        wanted.is_empty()
    });
    let enabled = match &saved.lists {
        Some(lists) if load => &lists.enabled[..],
        _ => &[],
    };
    let world = discover(&folders.world.join(WORLD_DIR), "file", load, enabled)?;
    Selection::new(saved, mods, world, look)
}

/// What the packs that are on hold for Glowberry to apply.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct Loaded {
    /// Reloadable content and trade registries, lowest pack first.
    pub layers: Vec<Layer>,
    /// How many of the layers sit below vanilla's own data.
    pub below: usize,
    pub functions: FunctionFiles,
    pub templates: BTreeMap<String, Vec<u8>>,
    pub registries: Registries,
}

/// Registry entries and game tests applied at startup.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct Registries {
    /// Each file from the highest pack that has it.
    pub files: Option<MemorySource>,
    /// Which pack each came from.
    packs: BTreeMap<String, String>,
    /// Vanilla's files that a filter hides, and the pack with the filter.
    hidden: BTreeMap<String, String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Registries {
    /// Names the files, to tell whether a reload changed them.
    pub fn id(&self) -> Option<[u8; 20]> {
        self.files.as_ref().map(MemorySource::id)
    }

    pub fn needs_restart(&self, current: Option<[u8; 20]>) -> bool {
        !self.hidden.is_empty() || self.id() != current
    }

    pub(crate) fn dimensions(
        &self,
        world: &Path,
    ) -> Result<crate::world::dimension::pack::Prepared, String> {
        use glowberry_bake::Source;
        let mut dimensions = Vec::new();
        for (path, pack) in &self.packs {
            let Some((namespace, rest)) =
                path.strip_prefix("data/").and_then(|p| p.split_once('/'))
            else {
                continue;
            };
            let Some((kind @ ("dimension" | "dimension_type"), name)) =
                rest.strip_suffix(".json").and_then(|p| p.split_once('/'))
            else {
                continue;
            };
            let file = format!("data pack {pack}, {path}");
            if dimensions.len() >= 69 {
                return Err(format!("{file}: too many dimensions or types"));
            }
            let value = self
                .files
                .as_ref()
                .unwrap()
                .json(path)
                .map_err(|error| format!("{file}: {error}"))?;
            crate::world::dimension::pack::check_file(kind, &value)
                .map_err(|error| format!("{file}: {error}"))?;
            let mut custom = None;
            let mut list = None;
            if kind == "dimension"
                && matches!(
                    value["generator"]["type"].as_str(),
                    Some("noise" | "minecraft:noise")
                )
            {
                list = crate::world::dimension::biomes::List::parse(
                    &value["generator"],
                    self.files.as_ref().unwrap(),
                )
                .map_err(|e| format!("{file}: generator.biome_source: {e}"))?;
                let name = value["generator"]["settings"]
                    .as_str()
                    .ok_or_else(|| format!("{file}: generator.settings: expected name"))?;
                if !matches!(
                    name.strip_prefix("minecraft:").unwrap_or(name),
                    "overworld" | "amplified" | "large_biomes" | "nether" | "end"
                ) {
                    if name.len() > 255
                        || name.split_once(':').is_none_or(|(ns, _)| ns.contains('/'))
                    {
                        return Err(format!(
                            "{file}: generator.settings: expected full resource id"
                        ));
                    }
                    let path = glowberry_bake::resource_path("worldgen/noise_settings", name);
                    if !self.packs.contains_key(&path) {
                        return Err(format!(
                            "{file}: generator.settings: unknown noise settings {name}"
                        ));
                    }
                    custom = Some(
                        self.files
                            .as_ref()
                            .unwrap()
                            .json(&path)
                            .map_err(|e| format!("{file}: generator.settings: {e}"))?,
                    );
                }
            }
            dimensions.push(crate::world::dimension::pack::File {
                custom,
                list,
                file,
                id: format!("{namespace}:{name}"),
                is_type: kind == "dimension_type",
                value,
            });
        }
        crate::world::dimension::pack::prepare(dimensions, world, &self.packs)
    }

    /// Adds the entries to the registries. This comes before anything reads
    /// the data image.
    fn extend(&self) -> Result<(), String> {
        if let Some((path, pack)) = self.hidden.first_key_value() {
            return Err(format!(
                "data pack {pack} can't be used: its filter hides {path}, which has to be there"
            ));
        }
        let entries = self.packs.keys().filter_map(|path| {
            let (namespace, rest) = path.strip_prefix("data/")?.split_once('/')?;
            let (kind, name) = rest.strip_suffix(".json")?.split_once('/')?;
            if kind == "worldgen" {
                return name
                    .strip_prefix("biome/")
                    .map(|id| ("worldgen/biome", format!("{namespace}:{id}")));
            }
            // Game tests share the startup image but have no network ids.
            if matches!(
                kind,
                "test_instance" | "test_environment" | "timeline" | "dimension"
            ) {
                return None;
            }
            Some((kind, format!("{namespace}:{name}")))
        });
        let entries: Vec<_> = entries.collect();
        glowberry_data::registries::extend(entries.iter().map(|(kind, id)| (*kind, &**id)))
    }

    /// Opens the data image with the entries, given what bakes it.
    pub fn open(
        &mut self,
        bake: impl FnOnce(Option<crate::content::Overlay>) -> Result<(), String>,
    ) -> Result<(), String> {
        self.extend()?;
        bake(
            self.files
                .take()
                .map(|files| crate::content::Overlay::new(files, self.packs.keys())),
        )
        .map_err(|error| self.blame(&error))
    }

    /// Names the pack whose file an error is about.
    pub fn blame(&self, error: &str) -> String {
        let found = self.packs.iter().find_map(|(path, pack)| {
            let (_, rest) = error.split_once(&**path)?;
            // The file, perhaps where it was read from, and what is wrong.
            let (_, problem) = rest.split_once(": ")?;
            Some(format!("data pack {pack} can't be used: {path}: {problem}"))
        });
        found.unwrap_or_else(|| error.to_owned())
    }
}

/// The experiment is a normal layer at its saved priority. Its files are
/// nested inside vanilla's resources in both the jar and generated tree.
#[cfg(not(target_arch = "wasm32"))]
fn trade_layer(room: &mut usize) -> Result<Layer, String> {
    let source = crate::content::generation_source()?;
    let root = format!("data/minecraft/datapacks/{TRADES}/data");
    let paths = source.list(&root).map_err(|e| format!("{root}: {e}"))?;
    let mut files = BTreeMap::new();
    for path in paths {
        let file = format!("{root}/{path}");
        let bytes = source.read(&file).map_err(|e| format!("{file}: {e}"))?;
        *room = room
            .checked_sub(bytes.len())
            .ok_or("data packs too large")?;
        files.insert(format!("data/{path}"), bytes);
    }
    Ok(Layer {
        pack: TRADES.into(),
        files,
        hides: None,
    })
}

#[cfg(not(target_arch = "wasm32"))]
impl Loaded {
    /// Reads every pack that is on and reports what each holds that Glowberry
    /// doesn't apply. An error names every pack that can't be used.
    pub fn read(selection: &Selection) -> Result<Self, String> {
        let mut functions: BTreeMap<String, FunctionFile> = BTreeMap::new();
        let mut entries = BTreeMap::new();
        let mut clocks = std::collections::BTreeSet::new();
        let mut timelines = BTreeMap::new();
        let mut loaded = Self::default();
        let mut refusals = Vec::new();
        let mut room = report::ROOM;
        for pack in selection.enabled() {
            let pack = match pack {
                select::Input::Folder(pack) => pack,
                select::Input::Trades => {
                    loaded.layers.push(trade_layer(&mut room)?);
                    continue;
                }
                select::Input::Vanilla => {
                    // A pack placed below vanilla can still add new names.
                    if !entries.is_empty() {
                        generation::apply_vanilla(&mut entries, &mut loaded.registries.packs)?;
                        for path in glowberry_data::registries::stock_files() {
                            entries.remove(&path);
                            loaded.registries.packs.remove(&path);
                        }
                    }
                    loaded.registries.hidden.clear();
                    loaded.below = loaded.layers.len();
                    continue;
                }
            };
            let read = Report::scan(pack, &mut room)
                .map_err(|e| format!("data pack {} can't be read: {e}", pack.id))
                .and_then(|report| report.log(pack).map(|()| report))
                .and_then(|report| Ok((report, filter::compile(pack)?)));
            let (report, hides) = match read {
                Ok(read) => read,
                Err(refusal) => {
                    refusals.push(refusal);
                    continue;
                }
            };
            if let Some(hides) = &hides {
                let kept = |id: &str, dir: &str, extension: &str| {
                    let (namespace, path) = id.split_once(':').expect("a full id");
                    !hides(namespace, &format!("{dir}/{path}.{extension}"))
                };
                functions.retain(|id, _| kept(id, "function", "mcfunction"));
                loaded
                    .templates
                    .retain(|id, _| kept(id, "structure", "nbt"));
                let Registries { packs, hidden, .. } = &mut loaded.registries;
                let seen = |path: &str| {
                    let path = path.strip_prefix("data/").and_then(|p| p.split_once('/'));
                    path.is_some_and(|(namespace, path)| !hides(namespace, path))
                };
                clocks.retain(|id: &String| kept(id, "world_clock", "json"));
                timelines.retain(|path: &String, _| seen(path));
                entries.retain(|path: &String, _| seen(path));
                packs.retain(|path, _| seen(path));
                for path in glowberry_data::registries::stock_files() {
                    if !seen(&path) {
                        hidden.insert(path, pack.id.clone());
                    }
                }
                let tags = &mut loaded.functions.tags;
                tags.retain(|file| kept(&file.id, "tags/function", "json"));
            }
            let file = |(id, bytes): (String, Vec<u8>)| FunctionFile {
                id,
                pack: pack.id.clone(),
                bytes,
            };
            let tags = report.function_tags.into_iter().map(file);
            loaded.functions.tags.extend(tags);
            for file in report.functions.into_iter().map(file) {
                functions.insert(file.id.clone(), file);
            }
            loaded.templates.extend(report.templates);
            clocks.extend(report.clocks);
            for (path, clock) in report.timelines {
                timelines.insert(format!("data/{path}"), (pack.id.clone(), clock));
            }
            for (path, bytes) in report.registries {
                loaded.registries.hidden.remove(&path);
                let from = pack.id.clone();
                loaded.registries.packs.insert(path.clone(), from);
                entries.insert(path, bytes);
            }
            loaded.layers.push(Layer {
                pack: pack.id.clone(),
                files: report.files,
                hides,
            });
        }
        for (path, (pack, clock)) in timelines {
            if !clocks.contains(&clock) && glowberry_data::world_clock_id(&clock).is_none() {
                refusals.push(format!(
                    "data pack {pack} can't be used: {path}: unknown clock {clock}"
                ));
            }
        }
        if !refusals.is_empty() {
            return Err(refusals.join("\n"));
        }
        generation::validate(&entries, &loaded.registries.packs)?;
        loaded.functions.functions = functions.into_values().collect();
        loaded.registries.files = (!entries.is_empty()).then(|| MemorySource::new(entries));
        Ok(loaded)
    }
}

/// The packs a new world starts with. Naming an experiment's pack is what
/// turns the experiment on.
#[cfg(not(target_arch = "wasm32"))]
fn initial(config: &Config) -> Saved {
    let (enabled, disabled) = (
        &config.initial_enabled_packs,
        &config.initial_disabled_packs,
    );
    if disabled.is_empty() && matches!(&enabled[..], [only] if only == VANILLA) {
        return Saved::default();
    }
    Saved {
        features: Features {
            carts: enabled.iter().any(|id| id == CARTS),
            trades: enabled.iter().any(|id| id == TRADES),
            wires: enabled.iter().any(|id| id == WIRES),
        },
        lists: Some(Lists {
            enabled: enabled.clone(),
            disabled: disabled.clone(),
        }),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub struct Opened {
    pub features: Features,
    pub packs: Packs,
    /// The lists to save, when the world has any packs of its own.
    pub lists: Option<Lists>,
    pub loaded: Loaded,
}

/// Finds the packs for a world and reads those that are on. `level` is `None`
/// for a world about to be created, which starts from the settings. An error
/// means the world can't be opened as it is.
#[cfg(not(target_arch = "wasm32"))]
pub fn open(
    folders: &Folders,
    level: Option<&LevelData>,
    config: &Config,
) -> Result<Opened, String> {
    let saved = match level {
        Some(level) => {
            check_features(&folders.world, level)?;
            saved(level)
        }
        None => initial(config),
    };
    let features = saved.features;
    let selection = find(folders, saved, Look::Load)?;
    Ok(Opened {
        features,
        packs: selection.packs(),
        lists: selection.lists(),
        loaded: Loaded::read(&selection)?,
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
    explicitly_enabled: &[String],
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
fn unreadable(id: &str, error: io::Error, explicitly_enabled: &[String]) -> Result<(), String> {
    if explicitly_enabled.iter().any(|enabled| enabled == id) {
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
