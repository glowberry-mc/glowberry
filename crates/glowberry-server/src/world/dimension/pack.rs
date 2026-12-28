//! Pack-only levels are resolved at startup. Vanilla does not add them to
//! the saved world preset. Names therefore have to survive slot changes.

use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use glowberry_data::{
    DimensionType, OVERWORLD_TYPE, SyncedRegistry, THE_END_TYPE, THE_NETHER_TYPE,
};
use glowberry_light::Height;
use glowberry_nbt::{Compound, Limits};
use serde_json::Value;

use super::{Catalogue, Dimension, Extra, PACKS, Source};
use crate::world::flat::FlatGenerator;

pub(crate) struct File {
    pub file: String,
    pub id: String,
    pub is_type: bool,
    pub value: Value,
    pub custom: Option<Value>,
    pub list: Option<super::biomes::List>,
}

const SLOTS: [Dimension; 5] = [
    Dimension::Pack0,
    Dimension::Pack1,
    Dimension::Pack2,
    Dimension::Pack3,
    Dimension::Pack4,
];

pub(crate) fn check_file(kind: &str, bytes: &[u8]) -> Result<(), String> {
    fn bounded(value: &Value, left: usize) -> bool {
        left > 0
            && match value {
                Value::Object(map) => map.values().all(|v| bounded(v, left - 1)),
                Value::Array(list) => list.iter().all(|v| bounded(v, left - 1)),
                _ => true,
            }
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if !bounded(&value, 32) {
        return Err("dimension data exceeds 32 levels".into());
    }
    // The generic client encoder strips this field before type comparison.
    if kind == "dimension_type" && value.get("spawn_conditions").is_some() {
        return Err("unsupported dimension type field spawn_conditions".into());
    }
    if kind == "dimension" {
        keys(&value, &["type", "generator"])?;
        if !value["type"].is_string() || !value["generator"].is_object() {
            return Err("expected a dimension type id and generator".into());
        }
    }
    Ok(())
}

pub(super) fn keys(value: &Value, allowed: &[&str]) -> Result<(), String> {
    let object = value.as_object().ok_or("expected an object")?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("unsupported field {key}"));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Kind {
    base: Dimension,
    min_y: i32,
    height: i32,
    logical_height: i32,
    coordinate_scale: f64,
    sky: bool,
    ceiling: bool,
}

impl Kind {
    fn stock(base: Dimension) -> Self {
        let ty = base.settings();
        Self {
            base,
            min_y: ty.min_y,
            height: ty.height,
            logical_height: ty.logical_height,
            coordinate_scale: ty.coordinate_scale,
            sky: ty.has_skylight,
            ceiling: base.has_ceiling(),
        }
    }

    fn settings(self) -> DimensionType {
        let base = match self.base {
            Dimension::Nether => THE_NETHER_TYPE,
            Dimension::End => THE_END_TYPE,
            _ => OVERWORLD_TYPE,
        };
        DimensionType {
            min_y: self.min_y,
            height: self.height,
            logical_height: self.logical_height,
            coordinate_scale: self.coordinate_scale,
            has_skylight: self.sky,
            ..base
        }
    }

    // Check all other properties against the actual synced type. That keeps
    // the baked environment, light rules and client in agreement.
    fn read(file: &File) -> Result<Self, String> {
        let registry = SyncedRegistry::get("minecraft:dimension_type").unwrap();
        let properties = |id: &str| -> Result<Compound, String> {
            let index = registry
                .id_of(id)
                .ok_or_else(|| format!("unknown type {id}"))?;
            let mut value =
                glowberry_nbt::read_network(registry.entry_nbt(index as usize), Limits::network())
                    .map_err(|e| e.to_string())?
                    .into_compound()
                    .ok_or("expected dimension type")?;
            for key in [
                "min_y",
                "height",
                "logical_height",
                "coordinate_scale",
                "has_skylight",
                "has_ceiling",
            ] {
                value.remove(key);
            }
            Ok(value)
        };
        let given = properties(&file.id)?;
        let mut base = None;
        for level in Dimension::ALL {
            if properties(level.id())? == given {
                base = Some(level);
                break;
            }
        }
        let base = base.ok_or(
            "unsupported dimension type properties outside height, scale, ceiling and skylight",
        )?;
        let integer = |key: &str| {
            file.value[key]
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .ok_or_else(|| format!("expected integer {key}"))
        };
        let min_y = integer("min_y")?;
        let height = integer("height")?;
        let logical_height = integer("logical_height")?;
        // Scheduled ticks and block entities use LocalPos, whose vertical
        // range is the full built-in overworld.
        let bottom = crate::world::chunk::MIN_Y;
        let top = bottom + crate::world::chunk::HEIGHT;
        if !(bottom..top).contains(&min_y)
            || min_y % 16 != 0
            || !(16..=384).contains(&height)
            || height % 16 != 0
            || min_y + height > top
            || !(0..=height).contains(&logical_height)
        {
            return Err(format!(
                "unsupported min_y {min_y}, height {height} or logical_height {logical_height}"
            ));
        }
        let coordinate_scale = file.value["coordinate_scale"]
            .as_f64()
            .filter(|n| (0.00001..=30_000_000.).contains(n))
            .ok_or("invalid coordinate_scale")?;
        let sky = file.value["has_skylight"]
            .as_bool()
            .ok_or("invalid has_skylight")?;
        Ok(Self {
            base,
            min_y,
            height,
            logical_height,
            coordinate_scale,
            sky,
            ceiling: file.value["has_ceiling"]
                .as_bool()
                .ok_or("invalid has_ceiling")?,
        })
    }
}

fn generator(value: &Value, kind: Kind) -> Result<(Dimension, Source), String> {
    let name = value["type"].as_str().ok_or("missing generator type")?;
    let height = Height::new(kind.min_y, kind.height as usize / 16);
    let height = if kind.sky {
        height
    } else {
        height.without_sky()
    };
    let id = |s: &str| {
        if s.contains(':') {
            s.to_owned()
        } else {
            format!("minecraft:{s}")
        }
    };
    let mut value = value.clone();
    let name = id(name);
    value["type"] = name.clone().into();
    match name.as_str() {
        "minecraft:flat" => {
            keys(&value, &["type", "settings"])?;
            let settings = &mut value["settings"];
            keys(
                settings,
                &[
                    "layers",
                    "biome",
                    "lakes",
                    "features",
                    "structure_overrides",
                ],
            )?;
            let layers = settings["layers"]
                .as_array_mut()
                .ok_or("expected flat layers")?;
            if layers.len() > 4064 {
                return Err("over 4064 layers".into());
            }
            for layer in layers {
                keys(layer, &["height", "block"])?;
                layer["block"] = id(layer["block"].as_str().ok_or("expected layer block")?).into();
                if !matches!(layer["height"].as_i64(), Some(0..=4064)) {
                    return Err("invalid layer height".into());
                }
            }
            if let Some(biome) = settings.get_mut("biome") {
                *biome = id(biome.as_str().ok_or("expected biome id")?).into();
            }
            for flag in ["lakes", "features"] {
                if settings.get(flag).is_some_and(|v| !v.is_boolean()) {
                    return Err(format!("invalid {flag}"));
                }
            }
            if let Some(sets) = settings.get_mut("structure_overrides") {
                if sets.is_string() {
                    *sets = Value::Array(vec![sets.take()]);
                }
                let sets = sets.as_array_mut().ok_or("expected structure sets")?;
                if sets.len() > 256 {
                    return Err("over 256 structure sets".into());
                }
                for set in sets {
                    *set = id(set.as_str().ok_or("expected structure set id")?).into();
                }
            }
            let data = crate::game::json_to_nbt(settings).into_compound().unwrap();
            let flat = FlatGenerator::from_settings(&data, height)?;
            Ok((Dimension::Overworld, Source::Flat(flat)))
        }
        "minecraft:noise" => {
            keys(&value, &["type", "settings", "biome_source"])?;
            let settings = id(value["settings"]
                .as_str()
                .ok_or("unsupported inline noise settings")?);
            let terrain = match settings.as_str() {
                "minecraft:nether" => Dimension::Nether,
                "minecraft:end" => Dimension::End,
                "minecraft:overworld" | "minecraft:amplified" | "minecraft:large_biomes" => {
                    Dimension::Overworld
                }
                _ => return Err(format!("unsupported noise settings {settings}")),
            };
            if terrain.height() != height {
                return Err(format!(
                    "{settings} cannot generate this height or skylight"
                ));
            }
            value["settings"] = settings.into();
            let source = &mut value["biome_source"];
            let ty = id(source["type"].as_str().ok_or("missing biome source")?);
            let fields: &[&str] = match ty.as_str() {
                "minecraft:multi_noise" if terrain != Dimension::End => &["type", "preset"],
                "minecraft:fixed" => &["type", "biome"],
                "minecraft:the_end" => &["type"],
                _ => return Err(format!("unsupported biome source {ty}")),
            };
            keys(source, fields)?;
            for &field in fields {
                source[field] = id(source[field]
                    .as_str()
                    .ok_or_else(|| format!("expected {field} id"))?)
                .into();
            }
            let data = crate::game::json_to_nbt(&value).into_compound().unwrap();
            Ok((terrain, Source::read(terrain, &data)?))
        }
        _ => Err(format!("unsupported generator {name}")),
    }
}

fn check_path(world: &Path, id: &str) -> Result<String, String> {
    let (namespace, path) = id.split_once(':').ok_or("missing namespace")?;
    let folder = format!("dimensions/{namespace}/{path}");
    let mut current = world.to_owned();
    for (index, component) in folder.split('/').enumerate() {
        // A removed pack still owns the directories below its old level.
        if index > 2 {
            for child in ["glowberry-height", "region", "entities", "data", "poi"] {
                match current.join(child).symlink_metadata() {
                    Ok(_) => return Err(format!("inside a saved dimension: {id}")),
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
        if matches!(component, "" | "." | "..") || component.contains([':', '\\']) {
            return Err(format!("invalid dimension path {id}"));
        }
        current.push(component);
        match current.symlink_metadata() {
            Ok(meta) if !meta.is_dir() => {
                return Err(format!(
                    "not a directory or a symlink: {}",
                    current.display()
                ));
            }
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    for child in [
        "region",
        "entities",
        "data",
        "data/minecraft",
        "data/glowberry",
    ] {
        let path = current.join(child);
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_dir() => {
                return Err(format!("unsafe dimension path {}", path.display()));
            }
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(folder)
}

// Resolve pack-only inputs before installing the synced registry. A new
// fixed biome has a name at this point, but no numeric id until registration.
pub(crate) fn prepare(
    files: &mut [File],
    entries: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut count = 0;
    for index in 0..files.len() {
        let file = &files[index];
        if file.is_type {
            continue;
        }
        count += 1;
        if count > SLOTS.len() {
            return Err(format!("{}: over five extra dimensions", file.file));
        }
        if file.custom.is_none() && file.list.is_none() {
            continue;
        }
        let kind = file.value["type"]
            .as_str()
            .ok_or_else(|| format!("{}: expected type id", file.file))?;
        let compatible = match files.iter().find(|f| f.is_type && f.id == kind) {
            Some(ty) => {
                ty.value["min_y"] == OVERWORLD_TYPE.min_y
                    && ty.value["height"] == OVERWORLD_TYPE.height
                    && ty.value["has_skylight"] == OVERWORLD_TYPE.has_skylight
            }
            None => matches!(kind, "overworld" | "minecraft:overworld"),
        };
        if !compatible {
            return Err(format!(
                "{}: type: {kind} must have overworld height and skylight",
                file.file
            ));
        }
        let file = &mut files[index];
        let spec = &mut file.value["generator"];
        if file.custom.is_some() {
            spec["settings"] = "minecraft:overworld".into();
        }
        if let Some(name) = file.list.as_ref().and_then(super::biomes::List::only) {
            spec["biome_source"] = serde_json::json!({"type":"minecraft:fixed","biome":name});
            file.list = None;
        } else if file.list.is_some() {
            spec["biome_source"] =
                serde_json::json!({"type":"minecraft:multi_noise","preset":"minecraft:overworld"});
        }
        let mut check = spec.clone();
        let source = &mut check["biome_source"];
        if matches!(source["type"].as_str(), Some("fixed" | "minecraft:fixed"))
            && let Some(id) = source["biome"].as_str()
            && id.split_once(':').is_some_and(|(ns, _)| !ns.contains('/'))
            && entries.contains_key(&glowberry_bake::resource_path("worldgen/biome", id))
        {
            source["biome"] = "minecraft:plains".into();
        }
        generator(&check, Kind::stock(Dimension::Overworld))
            .map_err(|e| format!("{}: generator: {e}", file.file))?;
    }
    Ok(())
}

pub(crate) fn register(mut files: Vec<File>, world: &Path) -> Result<Vec<Marker>, String> {
    if files.is_empty() && PACKS.get().is_none() {
        return Ok(Vec::new());
    }
    let mut types = BTreeMap::new();
    for file in &files {
        if file.id.len() > 255 {
            return Err(format!("{}: id longer than 255 bytes", file.file));
        }
        if file.is_type {
            if types.len() >= 64 {
                return Err(format!("{}: over 64 pack dimension types", file.file));
            }
            let kind = Kind::read(file).map_err(|e| format!("{}: {e}", file.file))?;
            types.insert(file.id.clone(), kind);
        }
    }
    let mut extra = Vec::new();
    let mut extents = Vec::new();
    let mut names = Dimension::ALL.map(Dimension::id).to_vec();
    for file in files.iter_mut().filter(|f| !f.is_type) {
        let fail = |e: String| format!("{}: {e}", file.file);
        if extra.len() == SLOTS.len() {
            return Err(fail("over five extra dimensions".into()));
        }
        let folder = check_path(world, &file.id).map_err(fail)?;
        if names.iter().any(|&other| {
            file.id
                .strip_prefix(other)
                .is_some_and(|s| s.starts_with('/'))
                || other
                    .strip_prefix(&file.id)
                    .is_some_and(|s| s.starts_with('/'))
        }) {
            return Err(fail("overlapping dimension folders".into()));
        }
        let name = file.value["type"]
            .as_str()
            .ok_or_else(|| fail("expected type id".into()))?;
        let name = if name.contains(':') {
            name.to_owned()
        } else {
            format!("minecraft:{name}")
        };
        let kind = Dimension::ALL
            .into_iter()
            .find(|d| d.id() == name)
            .map(Kind::stock)
            .or_else(|| types.get(name.as_str()).copied())
            .ok_or_else(|| fail(format!("unknown dimension type {name}")))?;
        let (terrain, mut source) = generator(&file.value["generator"], kind).map_err(fail)?;
        if (file.custom.is_some() || file.list.is_some())
            && let Source::Noise(preset) = source
        {
            source = Source::Custom(preset, file.custom.take().map(Box::new));
        }
        extents.push((world.join(&folder), kind, &file.file));
        let id = file.id.clone().leak();
        names.push(id);
        extra.push(Extra {
            id,
            kind: name,
            settings: kind.settings(),
            environment: kind.base,
            ceiling: kind.ceiling,
            terrain,
            source,
            biomes: file.list.take().map(Box::new),
            border: format!("{folder}/data/minecraft/world_border.dat"),
        });
    }
    let mut pending = Vec::new();
    for (folder, kind, file) in extents {
        if let Some(marker) =
            check_extent(&folder, kind).map_err(|error| format!("{file}: {error}"))?
        {
            pending.push(marker);
        }
    }
    let levels = Dimension::ALL
        .into_iter()
        .chain(SLOTS.into_iter().take(extra.len()))
        .collect();
    let catalogue = Catalogue {
        levels,
        names: names.into(),
        extra: extra.into(),
    };
    PACKS
        .set(catalogue)
        .map_err(|_| "dimension definitions require a restart".to_owned())?;
    Ok(pending)
}

/// Keep the original file independently of the normal rotating backup before
/// admitting a player whose pack disappeared. A failed read protects the
/// player's file for this session.
pub(crate) fn read_player(
    world: &Path,
    uuid: u128,
) -> Result<Option<glowberry_anvil::PlayerData>, String> {
    load_player(world, uuid, |from, to| fs::hard_link(from, to))
}

fn load_player(
    world: &Path,
    uuid: u128,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<Option<glowberry_anvil::PlayerData>, String> {
    let Some(mut data) =
        glowberry_anvil::PlayerData::read(world, uuid).map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    if let Some(id) = data.dimension()
        && !id.starts_with("minecraft:")
        && Dimension::from_id(id).is_none()
    {
        let folder = glowberry_anvil::player::folder(world);
        let name = uuid::Uuid::from_u128(uuid);
        let file = folder.join(format!("{name}.dat"));
        let copy = folder.join(format!(
            "{name}.missing-dimension-{}.bak",
            uuid::Uuid::new_v4()
        ));
        match link(&file, &copy) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                link(&folder.join(format!("{name}.dat_old")), &copy)
            }
            result => result,
        }
        .map_err(|e| format!("preserving player in {id}: {e}"))?;
        tracing::warn!(%id, backup = %copy.display(), "missing dimension, keeping player position in the overworld");
        data.data.remove("sleeping_pos");
        data.data.remove("SleepTimer");
        data.set_dimension(Dimension::Overworld.id());
    }
    Ok(Some(data))
}

/// The preset file says nothing about pack dimensions. On first import,
/// check existing block sections before recording the extent. Light-only
/// sections above and below the world are allowed.
fn check_extent(folder: &Path, kind: Kind) -> Result<Option<Marker>, Box<dyn std::error::Error>> {
    use std::io::Read;
    let marker = folder.join("glowberry-height");
    let extent = format!("{} {} {}\n", kind.min_y, kind.height, kind.sky);
    match marker.symlink_metadata() {
        // Previous versions could leave a zero-byte marker on interruption.
        Ok(meta) if meta.is_file() && meta.len() == 0 => {}
        Ok(meta) => {
            if !meta.is_file() || meta.len() > 64 || fs::read_to_string(&marker)? != extent {
                return Err(
                    "saved min_y, height or skylight differs from the dimension type".into(),
                );
            }
            return Ok(None);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let region = folder.join("region");
    if region.try_exists()? {
        for entry in fs::read_dir(region)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "mca") {
                continue;
            }
            let name = entry.file_name();
            let parts = name
                .to_str()
                .ok_or("invalid region name")?
                .split('.')
                .collect::<Vec<_>>();
            let ["r", x, z, "mca"] = parts.as_slice() else {
                return Err("invalid region name".into());
            };
            let cx = x
                .parse::<i32>()?
                .checked_mul(32)
                .ok_or("invalid region x")?;
            let cz = z
                .parse::<i32>()?
                .checked_mul(32)
                .ok_or("invalid region z")?;
            let size = entry.metadata()?.len();
            if !entry.file_type()?.is_file() || size < 8192 || size % 4096 != 0 {
                return Err(format!("invalid region {}", path.display()).into());
            }
            let mut locations = [0; 4096];
            fs::File::open(&path)?.read_exact(&mut locations)?;
            let file = glowberry_anvil::RegionFile::open(&path, false)?.ok_or("missing region")?;
            for (i, &location) in locations.as_chunks::<4>().0.iter().enumerate() {
                if location == [0; 4] {
                    continue;
                }
                let x = cx + (i % 32) as i32;
                let z = cz + (i / 32) as i32;
                let bytes = file.read(x, z)?.ok_or("missing chunk")?;
                let chunk = glowberry_anvil::ChunkData::from_bytes(&bytes)?;
                let mut sections = 0;
                for section in chunk.sections {
                    if section.block_states.is_some()
                        || section.biomes.is_some()
                        || section.noise_biomes.is_some()
                    {
                        let index = i32::from(section.y) - kind.min_y / 16;
                        if !(0..kind.height / 16).contains(&index) {
                            return Err(
                                format!("section outside dimension in chunk {x},{z}").into()
                            );
                        }
                        sections |= 1u32 << index;
                    }
                }
                if chunk.y != kind.min_y / 16
                    || (chunk.status.as_ref() == "minecraft:full"
                        && sections != (1 << (kind.height / 16)) - 1)
                {
                    return Err(format!("incompatible saved height in chunk {x},{z}").into());
                }
            }
        }
    }
    Ok(Some(Marker {
        path: marker,
        extent,
    }))
}

pub(crate) struct Marker {
    path: PathBuf,
    extent: String,
}

impl Marker {
    pub(crate) fn publish(self) -> Result<(), String> {
        self.write()
            .map_err(|e| format!("writing {}: {e}", self.path.display()))
    }

    fn write(&self) -> std::io::Result<()> {
        use std::io::Write;
        let folder = self.path.parent().unwrap();
        fs::create_dir_all(folder)?;
        let temp = self.path.with_extension(uuid::Uuid::new_v4().to_string());
        let mut file = fs::File::create_new(&temp)?;
        let result = (|| {
            file.write_all(self.extent.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temp, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_source_is_not_a_multi_noise_preset() {
        let value = serde_json::json!({
            "type": "minecraft:noise",
            "settings": "minecraft:end",
            "biome_source": {"type": "minecraft:multi_noise", "preset": "minecraft:the_end"}
        });
        let error = generator(&value, Kind::stock(Dimension::End)).unwrap_err();
        assert!(error.contains("minecraft:multi_noise"));
    }

    #[test]
    fn missing_level_preserves_the_full_player_before_fallback() {
        use glowberry_anvil::PlayerData;
        use glowberry_nbt::Tag;
        let world = tempfile::tempdir().unwrap();
        let dir = world.path();
        let mut player = PlayerData::new(42, glowberry_data::WORLD_VERSION);
        player.set_dimension("test:lost");
        player.set_pos([2., 50., 3.]);
        player.data.insert(
            "RootVehicle",
            Compound::new().with("Entity", Compound::new().with("id", "minecraft:boat")),
        );
        player.data.insert(
            "ender_pearls",
            vec![Tag::compound(
                Compound::new()
                    .with("id", "minecraft:ender_pearl")
                    .with("dimension", "test:lost"),
            )],
        );
        player.write(dir, 42).unwrap();
        let folder = glowberry_anvil::player::folder(dir);
        let original = folder.join(format!("{}.dat", uuid::Uuid::from_u128(42)));
        let bytes = fs::read(&original).unwrap();
        let error =
            load_player(dir, 42, |_, _| Err(ErrorKind::PermissionDenied.into())).unwrap_err();
        assert!(error.contains("preserving player"));
        assert_eq!(fs::read(&original).unwrap(), bytes);
        let recovered = read_player(dir, 42).unwrap().unwrap();
        assert_eq!(recovered.dimension(), Some("minecraft:overworld"));
        assert_eq!(recovered.pos(), player.pos());
        recovered.write(dir, 42).unwrap();
        recovered.write(dir, 42).unwrap();
        let backup = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|ext| ext == "bak"))
            .unwrap();
        assert_eq!(fs::read(backup).unwrap(), bytes);
    }

    #[test]
    fn saved_extent_and_paths_survive_pack_removal() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        for id in ["test:../outside", "test:a//b", "test:a/./b", "test:"] {
            assert!(check_path(dir, id).is_err());
        }
        let folder = dir.join(check_path(dir, "test:a").unwrap());
        let original = Kind::stock(Dimension::Overworld);
        let marker = folder.join("glowberry-height");
        check_extent(&folder, original).unwrap().unwrap();
        assert!(!folder.exists());
        fs::create_dir_all(&folder).unwrap();
        fs::write(&marker, []).unwrap();
        check_extent(&folder, original)
            .unwrap()
            .unwrap()
            .publish()
            .unwrap();
        assert!(check_extent(&folder, original).unwrap().is_none());
        assert!(
            check_extent(
                &folder,
                Kind {
                    height: 256,
                    ..original
                }
            )
            .is_err()
        );
        assert!(
            check_extent(
                &folder,
                Kind {
                    sky: false,
                    ..original
                }
            )
            .is_err()
        );
        assert!(check_path(dir, "test:a/region").is_err());
        assert!(check_path(dir, "test:a/nested").is_err());
        assert!(check_path(dir, "test:another/nested").is_ok());
    }
}
