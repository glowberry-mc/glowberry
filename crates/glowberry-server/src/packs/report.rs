//! What an enabled pack holds, sorted by what Glowberry does about it.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

use glowberry_bake::zip::Archive;
use glowberry_data::{
    packs::{element_kinds, is_baked_resource, tag_kinds},
    registries::is_open,
};
use tracing::{info, warn};

use super::{
    Found, file_type,
    meta::Compatibility,
    policy::{self, Verdict},
};

/// The most a JSON resource can hold.
const MAX_RESOURCE: u64 = 1 << 20;
/// Generated functions run to megabytes.
const MAX_FUNCTION: u64 = 64 << 20;
/// What the files of every pack that is on may come to between them, with
/// recipes and advancements counted at the size they take once parsed.
pub const ROOM: usize = 256 << 20;

/// Directory names vanilla read before 1.21 and no longer does. A pack that
/// still uses them does nothing in vanilla either, which is worth saying.
const LEGACY_KINDS: [&str; 13] = [
    "advancements",
    "functions",
    "item_modifiers",
    "loot_tables",
    "predicates",
    "recipes",
    "structures",
    "tags/blocks",
    "tags/entity_types",
    "tags/fluids",
    "tags/functions",
    "tags/game_events",
    "tags/items",
];

/// What a file under `data/<namespace>/` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind<'a> {
    /// An entry of a registry, a function or a structure template: the
    /// directory it sits in, such as `recipe` or `worldgen/biome`.
    Element(&'static str),
    /// A tag of the registry with this directory.
    Tags(&'static str),
    /// A file under a directory name from before 1.21.
    Legacy(&'a str),
    /// Nothing vanilla reads.
    Other,
}

/// Sorts a path below `data/<namespace>/` into its kind.
pub fn classify(rest: &str) -> Kind<'_> {
    // Registry directories nest (`worldgen/biome`), so the longest wins.
    let longest = |kinds: &mut dyn Iterator<Item = &'static str>, rest: &str| {
        kinds
            .filter(|kind| {
                rest.strip_prefix(kind)
                    .is_some_and(|file| file.starts_with('/'))
            })
            .max_by_key(|kind| kind.len())
    };
    let extension = |kind: &str| match kind {
        "function" => ".mcfunction",
        "structure" => ".nbt",
        _ => ".json",
    };
    if let Some(legacy) = LEGACY_KINDS.iter().find(|kind| {
        rest.strip_prefix(**kind)
            .is_some_and(|file| file.starts_with('/'))
    }) {
        return Kind::Legacy(legacy);
    }
    if let Some(tags) = rest.strip_prefix("tags/") {
        return match longest(&mut tag_kinds(), tags) {
            Some(kind) if rest.ends_with(".json") => Kind::Tags(kind),
            _ => Kind::Other,
        };
    }
    match longest(&mut element_kinds(), rest) {
        Some("structure") if rest == "structure/.nbt" => Kind::Other,
        Some(kind) if rest.ends_with(extension(kind)) => Kind::Element(kind),
        _ => Kind::Other,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Function files by id.
    pub functions: BTreeMap<String, Vec<u8>>,
    pub function_tags: BTreeMap<String, Vec<u8>>,
    /// Still compressed. The IO thread opens one when asked for it.
    pub templates: BTreeMap<String, Vec<u8>>,
    /// Reloadable content and trade registries in the same layout as the server jar.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Registry entries and game tests applied at startup.
    pub registries: BTreeMap<String, Vec<u8>>,
    pub clocks: BTreeSet<String>,
    pub timelines: BTreeMap<String, String>,
    /// Files that stop the world opening, counted by kind.
    pub refused: BTreeMap<String, usize>,
    /// Files that replace or edit a vanilla resource Glowberry can't apply.
    pub overrides: Vec<String>,
    /// New resources of kinds Glowberry doesn't load, counted by kind.
    pub ignored: BTreeMap<String, usize>,
    /// Directory names from before 1.21 the pack still uses.
    pub legacy: BTreeSet<String>,
    /// Filters that may hide files Glowberry doesn't apply them to.
    pub filters: usize,
}

impl Report {
    /// Reads the files Glowberry applies and sorts the rest. What is read
    /// comes out of `room`.
    pub fn scan(pack: &Found, room: &mut usize) -> io::Result<Self> {
        let mut report = Self::default();
        let mut archive = if pack.zip {
            Some(Archive::open(fs::File::open(&pack.path)?)?)
        } else {
            None
        };
        let paths = files(pack, archive.as_ref())?;
        let mut read = |path: &str, limit: u64, parsed: bool| {
            let mut bytes = resource(pack, path, archive.as_mut(), limit)?;
            if parsed && bytes.starts_with(b"\xef\xbb\xbf") {
                bytes.drain(..3);
            }
            let cost = if parsed {
                parsed_size(&bytes)
            } else {
                bytes.len()
            };
            *room = room.checked_sub(cost).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the data packs together hold more than Glowberry can load",
                )
            })?;
            Ok::<_, io::Error>(bytes)
        };
        for path in paths {
            let Some((namespace, rest)) = path.split_once('/') else {
                continue;
            };
            let kind = classify(rest);
            let label = match kind {
                Kind::Element("function") => {
                    let name = rest
                        .strip_prefix("function/")
                        .and_then(|name| name.strip_suffix(".mcfunction"))
                        .expect("classified by both");
                    let bytes = read(&path, MAX_FUNCTION, false)?;
                    report
                        .functions
                        .insert(format!("{namespace}:{name}"), bytes);
                    continue;
                }
                Kind::Tags("function") => {
                    let name = rest
                        .strip_prefix("tags/function/")
                        .and_then(|name| name.strip_suffix(".json"))
                        .expect("classified by both");
                    let bytes = read(&path, MAX_RESOURCE, false)?;
                    let id = format!("{namespace}:{name}");
                    report.function_tags.insert(id, bytes);
                    continue;
                }
                Kind::Other if rest.starts_with("worldgen/") && rest.ends_with(".json") => {
                    return Err(io::Error::other(format!(
                        "data/{path}: unsupported generation registry"
                    )));
                }
                Kind::Element(kind) if kind.starts_with("worldgen/") => {
                    let bytes = read(&path, MAX_RESOURCE, true)
                        .map_err(|e| io::Error::other(format!("data/{path}: {e}")))?;
                    report.registries.insert(format!("data/{path}"), bytes);
                    continue;
                }
                Kind::Element("dimension" | "dimension_type") if namespace != "minecraft" => {
                    let bytes = read(&path, MAX_RESOURCE, true)?;
                    report.registries.insert(format!("data/{path}"), bytes);
                    continue;
                }
                Kind::Element("block_transformer") if is_baked_resource(&path) => {
                    let bytes = read(&path, MAX_RESOURCE, true)?;
                    glowberry_data::transform::validate(&bytes).map_err(|field| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("{path}: unsupported {field}"),
                        )
                    })?;
                    report.registries.insert(format!("data/{path}"), bytes);
                    continue;
                }
                Kind::Element(kind)
                    if is_open(kind) || matches!(kind, "test_instance" | "test_environment") =>
                {
                    let bytes = read(&path, MAX_RESOURCE, true)?;
                    report.registries.insert(format!("data/{path}"), bytes);
                    continue;
                }
                // Even entries outside the synced registries must have valid
                // fields and clock references.
                Kind::Element(kind @ ("decorated_pot_pattern" | "world_clock" | "timeline")) => {
                    let bytes = read(&path, MAX_RESOURCE, true)?;
                    let value: serde_json::Value = serde_json::from_slice(&bytes)
                        .map_err(|e| io::Error::other(format!("{path}: {e}")))?;
                    if !value.is_object() {
                        return Err(io::Error::other(format!("{path}: expected an object")));
                    }
                    let field = |name: &str| {
                        value[name]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| {
                                io::Error::other(format!("{path}: missing or invalid {name}"))
                            })
                    };
                    match kind {
                        "world_clock" => {
                            let name = &rest[kind.len() + 1..rest.len() - 5];
                            report.clocks.insert(format!("{namespace}:{name}"));
                        }
                        "timeline" => {
                            let clock = field("clock")?;
                            let id = if clock.contains(':') {
                                clock.to_owned()
                            } else {
                                format!("minecraft:{clock}")
                            };
                            report.timelines.insert(path.clone(), id);
                            // Extra timelines can be referenced by game tests without
                            // adding them to the client's synced clock registry.
                            if !is_baked_resource(&path) {
                                report.registries.insert(format!("data/{path}"), bytes);
                                continue;
                            }
                        }
                        _ => {
                            field("asset_id")?;
                        }
                    }
                    kind.to_owned()
                }
                Kind::Element(kind) => kind.to_owned(),
                Kind::Tags(kind) => format!("tags/{kind}"),
                Kind::Legacy(kind) => {
                    report.legacy.insert(kind.to_owned());
                    continue;
                }
                Kind::Other => continue,
            };
            let baked = is_baked_resource(&path);
            match policy::verdict(kind, namespace, baked) {
                Verdict::Apply if kind == Kind::Element("structure") => {
                    let name = &rest["structure/".len()..rest.len() - ".nbt".len()];
                    let bytes = read(&path, 64 << 20, false)?;
                    report
                        .templates
                        .insert(format!("{namespace}:{name}"), bytes);
                }
                Verdict::Apply => {
                    let parsed = !matches!(kind, Kind::Tags(_));
                    let bytes = read(&path, MAX_RESOURCE, parsed)?;
                    report.files.insert(format!("data/{path}"), bytes);
                }
                Verdict::Refuse => {
                    *report
                        .refused
                        .entry(format!("{label} (data/{path})"))
                        .or_default() += 1
                }
                Verdict::Warn => report.overrides.push(format!("data/{path}")),
                Verdict::Count => *report.ignored.entry(label).or_default() += 1,
            }
        }
        let filters = &pack.meta.filters;
        let refused = policy::refused_filters(filters);
        if refused > 0 {
            report.refused.insert("filter".into(), refused);
        }
        report.filters = filters.iter().filter(|f| !policy::applied(f)).count();
        Ok(report)
    }

    /// Says what the pack holds that Glowberry doesn't apply. An error is the
    /// reason the world can't open with this pack on.
    pub fn log(&self, pack: &Found) -> Result<(), String> {
        let id = &pack.id;
        if !self.refused.is_empty() {
            return Err(format!(
                "data pack {id} can't be used: Glowberry can't apply {}",
                counts(&self.refused)
            ));
        }
        match pack.meta.compatibility {
            Compatibility::Compatible => {}
            Compatibility::TooOld => warn!("data pack {id} was made for an older Minecraft"),
            Compatibility::TooNew => warn!("data pack {id} was made for a newer Minecraft"),
            Compatibility::Unknown => {
                warn!("data pack {id} doesn't say which Minecraft it was made for")
            }
        }
        for path in &self.overrides {
            warn!("data pack {id} changes vanilla's {path}, which Glowberry can't apply yet");
        }
        if self.filters > 0 {
            warn!(
                "data pack {id} has a filter that isn't limited to kinds of files Glowberry \
                 loads, which is all it applies to"
            );
        }
        if !self.legacy.is_empty() {
            let names: Vec<_> = self.legacy.iter().map(String::as_str).collect();
            warn!(
                "data pack {id} uses directory names from before 1.21 ({}), which vanilla no \
                 longer reads either",
                names.join(", ")
            );
        }
        if self.ignored.is_empty() {
            info!("data pack {id} is on");
        } else {
            info!(
                "data pack {id} is on, but Glowberry loads nothing of these yet: {}",
                counts(&self.ignored)
            );
        }
        Ok(())
    }
}

/// Roughly what a JSON file takes in memory once parsed, on the high side. An
/// object costs several hundred bytes however little it holds.
fn parsed_size(json: &[u8]) -> usize {
    let extra = |byte: &u8| match byte {
        b'{' => 640,
        b',' | b'[' => 64,
        _ => 0,
    };
    json.len() + json.iter().map(extra).sum::<usize>()
}

/// Later active overlays take precedence over the pack root.
fn resource(
    pack: &Found,
    path: &str,
    mut archive: Option<&mut Archive<fs::File>>,
    limit: u64,
) -> io::Result<Vec<u8>> {
    let roots = pack
        .meta
        .overlays
        .iter()
        .rev()
        .map(|s| format!("{s}/"))
        .chain(std::iter::once(String::new()));
    for root in roots {
        let name = format!("{root}data/{path}");
        let bytes = match &mut archive {
            Some(zip) => zip.read(&name, limit)?,
            None => super::read_file(&pack.path.join(name), limit)?,
        };
        if let Some(bytes) = bytes {
            return Ok(bytes);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, path.to_owned()))
}

fn counts(kinds: &BTreeMap<String, usize>) -> String {
    let parts: Vec<_> = kinds
        .iter()
        .map(|(kind, count)| format!("{count} {kind}"))
        .collect();
    parts.join(", ")
}

/// Every data file the pack provides, as `<namespace>/<path>`, from its root
/// and from the overlays that apply. A file an overlay replaces counts once.
fn files(pack: &Found, archive: Option<&Archive<fs::File>>) -> io::Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    let roots = std::iter::once(String::new()).chain(
        pack.meta
            .overlays
            .iter()
            .map(|overlay| format!("{overlay}/")),
    );
    if let Some(archive) = archive {
        let roots: Vec<_> = roots.map(|root| format!("{root}data/")).collect();
        for name in archive.names() {
            if let Some(path) = roots
                .iter()
                .find_map(|root| name.strip_prefix(root.as_str()))
                && resource_path(path)
            {
                files.insert(path.to_owned());
            }
        }
    } else {
        for root in roots {
            let root = pack.path.join(root.trim_end_matches('/'));
            let data = root.join("data");
            let linked = || io::Error::new(io::ErrorKind::InvalidData, "linked pack data root");
            if file_type(&root)?.is_some_and(|kind| kind.is_symlink()) {
                return Err(linked());
            }
            let kind = file_type(&data)?;
            if kind.is_some_and(|kind| kind.is_symlink()) {
                return Err(linked());
            }
            if kind.is_some_and(|kind| kind.is_dir()) {
                walk(&data, &mut String::new(), &mut files)?;
            }
        }
    }
    Ok(files)
}

fn walk(dir: &Path, prefix: &mut String, files: &mut BTreeSet<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let len = prefix.len();
        prefix.push_str(&name);
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "linked pack resource",
            ));
        }
        if kind.is_dir() {
            prefix.push('/');
            walk(&entry.path(), prefix, files)?;
        } else if kind.is_file() && resource_path(prefix) {
            files.insert(prefix.clone());
        }
        prefix.truncate(len);
    }
    Ok(())
}

/// Whether `<namespace>/<path>` is one vanilla would read: a file, with only
/// the characters a resource location allows.
fn resource_path(path: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b);
    // ZIP entries can have much longer names than files on disk.
    path.len() <= 1024
        && path.split_once('/').is_some_and(|(namespace, rest)| {
            !namespace.is_empty()
                && namespace.bytes().all(allowed)
                && !rest.is_empty()
                && !rest.ends_with('/')
                && rest.bytes().all(|b| allowed(b) || b == b'/')
        })
}

#[test]
fn pack_resource_paths_are_bounded() {
    let mut path = format!(
        "t/damage_type/{}.json",
        "a".repeat(1024 - "t/damage_type/.json".len())
    );
    assert!(resource_path(&path));
    path.push('x');
    assert!(!resource_path(&path));
}
