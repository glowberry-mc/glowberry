use std::sync::OnceLock;

use glowberry_bake::{Error, Pod, Resource, Section, Source, Span, Str, Writer, Zeroable};
use serde_json::Value;

use super::{File, OrderedTags, Tag};
use crate::{
    BiomeClimate, EntityTypeId, SyncedRegistry,
    bake::entries::{self, Reader},
    spawns::{
        Category, SpawnBounds, SpawnCost, SpawnEntry, SpawnList, StructureSpawns, VariantPlace,
        VariantRule,
    },
};

const PATROLS: &str = "minecraft:gameplay/can_pillager_patrol_spawn";
const BIOMES: &str = "minecraft:worldgen/biome";
const CATEGORIES: [&str; Category::ALL.len()] = [
    "monster",
    "creature",
    "ambient",
    "axolotls",
    "underground_water_creature",
    "water_creature",
    "water_ambient",
];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Sections {
    biomes: Section<BiomeRoot>,
    biome_spawn_entries: Section<u8>,
    structures: Section<StructureRoot>,
    variants: Section<VariantRoot>,
    light: Section<LightRoot>,
    colours: Section<Span<Palette>>,
    environment: Section<Span<EnvironmentValue>>,
    targets: Section<TargetRoot>,
    landmarks: Section<LandmarkRoot>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BiomeRoot {
    climates: Span<Climate>,
    spawns: Span<BiomeLists>,
    costs: Span<SpawnCost>,
    max_probability: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Climate {
    temperature: f32,
    frozen: u8,
    precipitation: u8,
    increased_fire_burnout: u8,
    flags: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BiomeLists {
    lists: [List; CATEGORIES.len()],
    probability: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct List {
    entries: Span<SpawnEntry>,
    weight: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct StructureRoot {
    lists: [Span<Structure>; CATEGORIES.len()],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Structure {
    id: Str,
    list: List,
    // Negative for a piece's bounding box.
    padding: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VariantRoot {
    registries: Span<VariantRegistry>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VariantRegistry {
    name: Str,
    rules: Span<Rule>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Rule {
    /// The structures it takes, or the name of a biome tag only a pack has.
    names: Span<Str>,
    /// The least and the most moonlight.
    moon: [f32; 2],
    tag: Tag,
    priority: i32,
    biome: u16,
    kind: u8,
    id: u8,
}

impl Rule {
    const ANY: u8 = 0;
    const BIOME: u8 = 1;
    const TAG: u8 = 2;
    const NAMED_TAG: u8 = 3;
    const STRUCTURE: u8 = 4;
    const MOON: u8 = 5;
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LightRoot {
    patrol_start: i32,
    sky: Span<SkyFrame>,
    sky_factor: Span<SkyFrame>,
    stars: Span<SkyFrame>,
    surface_slime: [f32; 8],
    phases: [u8; 8],
    monster: [[u8; 3]; 3],
    padding: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SkyFrame {
    time: i64,
    level: f32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LandmarkRoot {
    dolphin: Span<Str>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TargetRoot {
    targets: Span<Target>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Target {
    ranges: [[f32; 2]; 6],
    present: u32,
}

pub(crate) struct Biomes {
    pub costs: &'static [SpawnCost],
    pub climates: &'static [BiomeClimate],
    pub natural: &'static [(f32, [SpawnList; CATEGORIES.len()])],
    pub max_probability: f32,
}

type Variants = [(&'static str, &'static [VariantRule])];

pub(crate) struct Light {
    pub patrol_start: i32,
    pub sky: &'static [(i64, f32)],
    pub surface_slime: [f32; 8],
    pub phases: [u8; 8],
    pub monster: [[u8; 3]; 3],
}

pub(crate) type SpawnTarget = [Option<[f32; 2]>; 6];

impl Sections {
    pub(in crate::bake) fn bake(
        source: &dyn Source,
        reader: &mut Reader,
        out: &mut Writer,
    ) -> Result<Self, Error> {
        let (biomes, biome_spawn_entries) =
            out.try_section_pair(|records, entries| Ok((biomes(source, records, entries)?, 0)))?;
        let files = source.resources("worldgen/structure")?;
        Ok(Self {
            biomes,
            biome_spawn_entries,
            structures: out.try_section(|out| structures(source, &files, out))?,
            variants: out.try_section(|out| variants(source, reader, &files, out))?,
            light: out.try_section(|out| light(source, out))?,
            colours: out.try_section(|out| colours(source, out))?,
            environment: out.try_section(|out| environment(source, out))?,
            targets: out.try_section(|out| targets(source, out))?,
            landmarks: out.try_section(|out| landmarks(source, out))?,
        })
    }
}

pub(crate) fn biome_data() -> &'static Biomes {
    static DATA: OnceLock<Biomes> = OnceLock::new();
    DATA.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.spawning.biomes);
        let entries = crate::bake::section(|root| root.spawning.biome_spawn_entries);
        let root = data.root();
        Biomes {
            costs: entries.slice(root.costs),
            climates: data
                .slice(root.climates)
                .iter()
                .map(|r| BiomeClimate {
                    temperature: r.temperature,
                    frozen: r.frozen != 0,
                    precipitation: r.precipitation != 0,
                    patrols: r.flags & 1 != 0,
                    melts_snow_golems: r.flags & 2 != 0,
                    increased_fire_burnout: r.increased_fire_burnout != 0,
                })
                .collect::<Vec<_>>()
                .leak(),
            natural: data
                .slice(root.spawns)
                .iter()
                .map(|r| {
                    (
                        r.probability,
                        r.lists.map(|list| SpawnList {
                            weight: list.weight,
                            entries: entries.slice(list.entries),
                        }),
                    )
                })
                .collect::<Vec<_>>()
                .leak(),
            max_probability: root.max_probability,
        }
    })
}

pub(crate) fn structure_data() -> &'static [&'static [StructureSpawns]; CATEGORIES.len()] {
    static DATA: OnceLock<[&[StructureSpawns]; CATEGORIES.len()]> = OnceLock::new();
    DATA.get_or_init(|| {
        let view = crate::bake::section(|root| root.spawning.structures);
        view.lists.map(|list| {
            let records = view
                .slice(list)
                .iter()
                .map(|r| StructureSpawns {
                    id: view.str(r.id),
                    bounds: if r.padding < 0 {
                        SpawnBounds::Piece
                    } else {
                        SpawnBounds::Full { padding: r.padding }
                    },
                    list: SpawnList {
                        weight: r.list.weight,
                        entries: view.slice(r.list.entries),
                    },
                })
                .collect::<Vec<_>>();
            &*records.leak()
        })
    })
}

pub(crate) fn variant_data() -> &'static Variants {
    static DATA: OnceLock<&Variants> = OnceLock::new();
    DATA.get_or_init(|| {
        let view = crate::bake::section(|root| root.spawning.variants);
        view.slice(view.registries)
            .iter()
            .map(|registry| {
                let rules = view
                    .slice(registry.rules)
                    .iter()
                    .map(|rule| VariantRule {
                        id: rule.id,
                        priority: rule.priority,
                        place: match rule.kind {
                            Rule::ANY => VariantPlace::Any,
                            Rule::BIOME => VariantPlace::Biome(rule.biome),
                            Rule::TAG => VariantPlace::Biomes(rule.tag.key()),
                            // Tags are checked as the packs load, so it is
                            // there.
                            Rule::NAMED_TAG => {
                                let name = view.str(view.slice(rule.names)[0]);
                                crate::TagKey::lookup(BIOMES, name)
                                    .map_or(VariantPlace::Nowhere, VariantPlace::Biomes)
                            }
                            Rule::STRUCTURE => {
                                let names = view.slice(rule.names).iter();
                                let names: Vec<_> = names.map(|&name| view.str(name)).collect();
                                VariantPlace::Structures(names.leak())
                            }
                            Rule::MOON => VariantPlace::Moon(rule.moon),
                            _ => unreachable!("invalid baked variant rule"),
                        },
                    })
                    .collect::<Vec<_>>();
                (view.str(registry.name), &*rules.leak())
            })
            .collect::<Vec<_>>()
            .leak()
    })
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Palette {
    key: Str,
    base: [u32; 3],
    biomes: Span<[u32; 2]>,
    day: Span<[u32; 2]>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EnvironmentValue {
    key: Str,
    // The three dimensions, followed by overrides in biome registry order.
    index: u32,
    value: Span<u8>,
}

fn environment(source: &dyn Source, out: &mut Writer) -> Result<Span<EnvironmentValue>, Error> {
    let mut rows = Vec::new();
    let mut add = |file: File, index: usize| -> Result<(), Error> {
        let doc = file.read(source)?;
        for (key, value) in doc["attributes"].as_object().into_iter().flatten() {
            let value = match key.as_str() {
                "minecraft:gameplay/bed_rule"
                | "minecraft:gameplay/straw_bed_rule"
                | "minecraft:visual/default_dripstone_particle"
                | "minecraft:audio/background_music"
                | "minecraft:audio/ambient_sounds" => value,
                "minecraft:visual/ambient_particles" | "minecraft:gameplay/natural_mob_spawns" => {
                    &value["argument"]
                }
                _ => continue,
            };
            let mut bytes = Vec::new();
            crate::bake::nbt::write_root(value, &mut bytes).ok_or_else(|| file.invalid(key))?;
            rows.push(EnvironmentValue {
                key: out.str(key),
                index: index as u32,
                value: out.slice(&bytes),
            });
        }
        Ok(())
    };
    for (index, name) in ["overworld", "the_nether", "the_end"]
        .into_iter()
        .enumerate()
    {
        add(File::resource("dimension_type", name), index)?;
    }
    for (index, name) in SyncedRegistry::get(BIOMES)
        .unwrap()
        .entries
        .iter()
        .enumerate()
    {
        add(File::resource("worldgen/biome", name), index + 3)?;
    }
    Ok(out.slice(&rows))
}

/// Compile an environment predicate once, leaving no NBT to parse when loot rolls.
pub struct EnvironmentMatches {
    dimensions: [bool; 3],
    overrides: Box<[(u16, bool)]>,
}

impl EnvironmentMatches {
    pub fn new(key: &str, default: bool, matches: impl Fn(&glowberry_nbt::Tag) -> bool) -> Self {
        static DATA: OnceLock<glowberry_bake::View<Span<EnvironmentValue>>> = OnceLock::new();
        let data = DATA.get_or_init(|| crate::bake::section(|root| root.spawning.environment));
        let mut dimensions = [default; 3];
        let mut overrides = Vec::new();
        for row in data
            .slice(**data)
            .iter()
            .filter(|row| data.str(row.key) == key)
        {
            let mut bytes = data.slice(row.value);
            let Ok(value) =
                glowberry_nbt::read_network_slice(&mut bytes, glowberry_nbt::Limits::network())
            else {
                continue;
            };
            let yes = matches(&value);
            if row.index < 3 {
                dimensions[row.index as usize] = yes;
            } else {
                overrides.push(((row.index - 3) as u16, yes));
            }
        }
        Self {
            dimensions,
            overrides: overrides.into_boxed_slice(),
        }
    }

    pub fn at(&self, dimension: usize, biome: impl FnOnce() -> u16) -> bool {
        (!self.overrides.is_empty())
            .then(biome)
            .and_then(|id| self.overrides.binary_search_by_key(&id, |&(i, _)| i).ok())
            .map_or_else(
                || self.dimensions.get(dimension).copied().unwrap_or(false),
                |i| self.overrides[i].1,
            )
    }
}

/// Only commands that compare colours need this part of the image.
pub fn environment_colour(
    name: &str,
    dimension: usize,
    biome: Option<u16>,
    time: i64,
    extra_days: usize,
) -> Option<[f32; 4]> {
    static DATA: OnceLock<glowberry_bake::View<Span<Palette>>> = OnceLock::new();
    let data = DATA.get_or_init(|| crate::bake::section(|root| root.spawning.colours));
    let row = data
        .slice(**data)
        .iter()
        .find(|p| data.str(p.key) == name)?;
    let channels = |v: u32| v.to_be_bytes().map(|byte| f32::from(byte) / 255.);
    let mut base = *row.base.get(dimension)?;
    if let Some(index) = biome {
        let overrides = data.slice(row.biomes);
        if let Ok(at) = overrides.binary_search_by_key(&u32::from(index), |pair| pair[0]) {
            base = overrides[at][1];
        }
    }
    let base = channels(base);
    let frames = data.slice(row.day);
    if dimension != 0 || frames.is_empty() {
        return Some(base);
    }
    let time = time.rem_euclid(24000) as u32;
    let next = frames.partition_point(|pair| pair[0] <= time);
    let [start, a] = frames[(next + frames.len() - 1) % frames.len()];
    let [end, b] = frames[next % frames.len()];
    let fraction = ((time + 24000 - start) % 24000) as f32 / ((end + 24000 - start) % 24000) as f32;
    let (a, b) = (channels(a), channels(b));
    Some(std::array::from_fn(|i| {
        let factor = a[i] + (b[i] - a[i]) * fraction;
        let value = base[i] * factor;
        if name == "minecraft:visual/sunrise_sunset_color" {
            value
        } else {
            (0..extra_days).fold(value, |v, _| v * factor)
        }
    }))
}

fn colours(source: &dyn Source, out: &mut Writer) -> Result<Span<Palette>, Error> {
    // Defaults from the environment reader without a dimension or biome.
    let defaults = [
        ("ambient_light_color", 0),
        ("block_light_tint", 0xffd88c),
        ("cloud_color", 0),
        ("fog_color", 0),
        ("night_vision_color", 0x999999),
        ("sky_color", 0),
        ("sky_light_color", 0xffffff),
        ("sunrise_sunset_color", 0),
        ("water_fog_color", 0x050533),
    ];
    let mut entries = Vec::new();
    for (name, default) in defaults {
        let key = format!("minecraft:visual/{name}");
        let mut base = [default; 3];
        if name == "sunrise_sunset_color" {
            // This track replaces its input. Other tracks multiply it.
            base[0] = 0xffffffff;
        }
        entries.push((key, base, Vec::new()));
    }
    let read = |file: &File, v: &Value| {
        v.as_str()
            .and_then(|s| s.strip_prefix('#'))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .ok_or_else(|| file.invalid("expected an environment colour"))
    };
    for (i, name) in ["overworld", "the_nether", "the_end"]
        .into_iter()
        .enumerate()
    {
        let file = File::resource("dimension_type", name);
        let doc = file.read(source)?;
        for (key, base, _) in &mut entries {
            if let Some(value) = doc["attributes"].get(&*key) {
                base[i] = read(&file, value)?;
            }
        }
    }
    for (i, name) in SyncedRegistry::get(BIOMES)
        .unwrap()
        .entries
        .iter()
        .enumerate()
    {
        let file = File::resource("worldgen/biome", name);
        let doc = file.read(source)?;
        for (key, _, biomes) in &mut entries {
            if let Some(value) = doc["attributes"].get(&*key) {
                biomes.push([i as u32, read(&file, value)?]);
            }
        }
    }
    let file = File::resource("timeline", "day");
    let doc = file.read(source)?;
    let mut rows = Vec::new();
    for (key, base, biomes) in entries {
        let mut day = Vec::new();
        if let Some(track) = doc["tracks"].get(&key) {
            for frame in file.array(&track["keyframes"], "colour keyframes")? {
                day.push([
                    file.integer(&frame["ticks"], "ticks")?,
                    read(&file, &frame["value"])?,
                ]);
            }
            if day.len() < 2
                || day.iter().any(|f| f[0] >= 24000)
                || day.windows(2).any(|w| w[0][0] >= w[1][0])
            {
                return Err(file.invalid("expected increasing times in the day"));
            }
        }
        rows.push(Palette {
            key: out.str(&key),
            base,
            biomes: out.slice(&biomes),
            day: out.slice(&day),
        });
    }
    Ok(out.slice(&rows))
}

/// Read visual tracks only when a command asks for one.
pub(crate) fn visual_track(stars: bool) -> &'static [(i64, f32)] {
    type Frames = OnceLock<Box<[(i64, f32)]>>;
    static SKY: Frames = OnceLock::new();
    static STARS: Frames = OnceLock::new();
    let frames = if stars { &STARS } else { &SKY };
    frames.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.spawning.light);
        let root = data.root();
        data.slice(if stars { root.stars } else { root.sky_factor })
            .iter()
            .map(|r| (r.time, r.level))
            .collect()
    })
}

pub(crate) fn light_data() -> &'static Light {
    static DATA: OnceLock<Light> = OnceLock::new();
    DATA.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.spawning.light);
        let root = data.root();
        Light {
            patrol_start: root.patrol_start,
            sky: data
                .slice(root.sky)
                .iter()
                .map(|r| (r.time, r.level))
                .collect::<Vec<_>>()
                .leak(),
            surface_slime: root.surface_slime,
            phases: root.phases,
            monster: root.monster,
        }
    })
}

pub(crate) fn spawn_targets() -> &'static [SpawnTarget] {
    static DATA: OnceLock<&[SpawnTarget]> = OnceLock::new();
    DATA.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.spawning.targets);
        data.slice(data.root().targets)
            .iter()
            .map(|r| std::array::from_fn(|i| ((r.present & (1 << i)) != 0).then_some(r.ranges[i])))
            .collect::<Vec<_>>()
            .leak()
    })
}

pub(crate) fn dolphin_landmarks() -> &'static [&'static str] {
    static DATA: OnceLock<&[&str]> = OnceLock::new();
    DATA.get_or_init(|| {
        let view = crate::bake::section(|root| root.spawning.landmarks);
        let names = view.slice(view.dolphin).iter().map(|&name| view.str(name));
        names.collect::<Vec<_>>().leak()
    })
}

fn landmarks(source: &dyn Source, out: &mut Writer) -> Result<LandmarkRoot, Error> {
    let mut tags = OrderedTags::default();
    let names = tags.entries(source, "worldgen/structure", "minecraft:dolphin_located")?;
    let names: Vec<_> = names.iter().map(|name| out.str_shared(name)).collect();
    Ok(LandmarkRoot {
        dolphin: out.slice(&names),
    })
}

fn biomes(source: &dyn Source, out: &mut Writer, entries: &mut Writer) -> Result<BiomeRoot, Error> {
    let registry = SyncedRegistry::get(BIOMES).expect("biome registry");
    let mut costs = Vec::new();
    let mut climates = Vec::with_capacity(registry.entries.len());
    let mut spawns = Vec::with_capacity(registry.entries.len());
    let mut max_probability = 0.0_f32;
    for name in registry.entries {
        let file = File::resource("worldgen/biome", name);
        let doc = file.read(source)?;
        climates.push(Climate {
            temperature: file.float(&doc["temperature"], "temperature")?,
            frozen: u8::from(doc["temperature_modifier"] == "frozen"),
            precipitation: u8::from(
                doc["has_precipitation"]
                    .as_bool()
                    .ok_or_else(|| file.invalid("expected has_precipitation"))?,
            ),
            increased_fire_burnout: u8::from(
                doc["attributes"]["minecraft:gameplay/increased_fire_burnout"] == true,
            ),
            flags: u8::from(doc["attributes"][PATROLS] != false)
                | (u8::from(doc["attributes"]["minecraft:gameplay/snow_golem_melts"] == true) << 1),
        });
        let attrs = &doc["attributes"];
        let probability = attrs
            .get("minecraft:gameplay/creature_world_gen_spawn_probability")
            .map_or(Ok(0.1), |p| {
                file.float(p, "creature_world_gen_spawn_probability")
            })?;
        if !(0.0..1.0).contains(&probability) {
            return Err(file.invalid("expected creature spawn probability in [0, 1)"));
        }
        max_probability = max_probability.max(probability);
        let natural = &attrs["minecraft:gameplay/natural_mob_spawns"];
        if !natural.is_null() && natural["modifier"] != "overlay" {
            return Err(file.invalid("expected overlay for natural_mob_spawns"));
        }
        if let Some(value) = natural["argument"].get("spawn_costs") {
            for (name, cost) in value
                .as_object()
                .ok_or_else(|| file.invalid("expected spawn costs"))?
            {
                let number = |key: &str| {
                    cost[key]
                        .as_f64()
                        .filter(|v| *v >= 0.0)
                        .ok_or_else(|| file.invalid(format!("invalid {key} for {name}")))
                };
                costs.push(SpawnCost {
                    biome: spawns.len() as u16,
                    entity: EntityTypeId::from_name(name)
                        .ok_or_else(|| file.invalid(format!("unknown entity {name}")))?,
                    charge: number("charge")?,
                    budget: number("energy_budget")?,
                    padding: 0,
                });
            }
        }
        let lists = &natural["argument"]["spawns_by_category"];
        let mut records = [List::zeroed(); CATEGORIES.len()];
        for (index, category) in CATEGORIES.into_iter().enumerate() {
            records[index] = spawn_list(entries, &file, &lists[category])?;
        }
        spawns.push(BiomeLists {
            lists: records,
            probability,
        });
    }
    Ok(BiomeRoot {
        climates: out.slice(&climates),
        spawns: out.slice(&spawns),
        costs: entries.slice(&costs),
        max_probability,
    })
}

fn spawn_list(out: &mut Writer, file: &File, list: &Value) -> Result<List, Error> {
    let mut entries = Vec::new();
    let mut weight = 0;
    if !list.is_null() {
        for entry in file.array(list, "spawns")? {
            let name = file.text(&entry["type"], "entity type")?;
            let entity = EntityTypeId::from_name(name)
                .ok_or_else(|| file.invalid(format!("unknown entity {name}")))?;
            let (min, max) = count_range(file, &entry["count"])?;
            let points = entry
                .get("weight")
                .map_or(Ok(1_u8), |value| file.integer(value, "weight"))?;
            weight += u32::from(points);
            entries.push(SpawnEntry {
                entity,
                weight: points,
                min,
                max,
                padding: 0,
            });
        }
    }
    Ok(List {
        weight,
        entries: out.slice_shared(&entries),
    })
}

fn count_range(file: &File, value: &Value) -> Result<(u8, u8), Error> {
    if value.is_number() {
        let count = file.integer(value, "count")?;
        return Ok((count, count));
    }
    if value["type"] != "minecraft:uniform" {
        return Err(file.invalid("expected a constant or uniform range"));
    }
    let min = file.integer(&value["min_inclusive"], "min_inclusive")?;
    let max = file.integer(&value["max_inclusive"], "max_inclusive")?;
    if min > max {
        return Err(file.invalid("inverted range"));
    }
    Ok((min, max))
}

fn structures(
    source: &dyn Source,
    files: &[Resource],
    out: &mut Writer,
) -> Result<StructureRoot, Error> {
    let mut lists: [Vec<Structure>; CATEGORIES.len()] = std::array::from_fn(|_| Vec::new());
    for resource in files {
        let file = File(resource.path.clone());
        let doc = file.read(source)?;
        for (index, category) in CATEGORIES.into_iter().enumerate() {
            let entry = &doc["spawn_overrides"][category];
            if entry.is_null() {
                continue;
            }
            let padding = match file.text(&entry["bounding_box"], "bounding_box")? {
                "piece" => -1,
                "full" if doc["terrain_adaptation"].as_str().unwrap_or("none") == "none" => 0,
                "full" => 12,
                other => return Err(file.invalid(format!("unknown spawn bounds {other}"))),
            };
            let list = spawn_list(out, &file, &entry["spawns"])?;
            lists[index].push(Structure {
                id: out.str_shared(&resource.id),
                list,
                padding,
            });
        }
    }
    Ok(StructureRoot {
        lists: lists.map(|list| out.slice_shared(&list)),
    })
}

fn variants(
    source: &dyn Source,
    reader: &mut Reader,
    structures: &[Resource],
    out: &mut Writer,
) -> Result<VariantRoot, Error> {
    let biomes = SyncedRegistry::get(BIOMES).expect("biome registry");
    let mut tags = OrderedTags::default();
    let mut registries = Vec::new();
    for registry in SyncedRegistry::all()
        .iter()
        .filter(|r| r.name.ends_with("_variant"))
    {
        // Spawn conditions are omitted from the wire, so the packet
        // budget alone cannot bound the work of choosing a variant.
        let mut remaining = 4096usize;
        let mut rules = Vec::new();
        let kind = crate::bake::registry_dir(registry.name);
        for (id, name) in registry.entries.iter().enumerate() {
            let file = File::resource(&kind, name);
            let doc = entries::read(reader, source, registry.name, name)?;
            for entry in doc["spawn_conditions"].as_array().into_iter().flatten() {
                let condition = &entry["condition"];
                let mut spend = |count: usize| -> Result<(), Error> {
                    remaining = remaining.checked_sub(count).ok_or_else(|| {
                        file.invalid("more than 4096 spawn condition tests in this registry")
                    })?;
                    Ok(())
                };
                spend(1)?;
                let mut rule = Rule {
                    id: u8::try_from(id).map_err(|e| file.invalid(e))?,
                    priority: file.integer(&entry["priority"], "priority")?,
                    ..Rule::zeroed()
                };
                match condition["type"].as_str() {
                    Some("minecraft:biome") => {
                        let named = &condition["biomes"];
                        if let Some(tag) = named.as_str().and_then(|name| name.strip_prefix('#')) {
                            if crate::generation::BAKED.lookup(BIOMES, tag).is_some() {
                                rule.kind = Rule::TAG;
                                rule.tag = Tag::resolve(&file, BIOMES, tag)?;
                            } else {
                                rule.kind = Rule::NAMED_TAG;
                                let name = out.str_shared(tag);
                                rule.names = out.slice_shared(&[name]);
                            }
                            rules.push(rule);
                            continue;
                        }
                        let list = named.as_array().map_or(std::slice::from_ref(named), |l| l);
                        spend(list.len().saturating_sub(1))?;
                        for name in list {
                            let known = name.as_str().and_then(|name| biomes.id_of(name));
                            rule.kind = Rule::BIOME;
                            rule.biome = known
                                .and_then(|id| u16::try_from(id).ok())
                                .ok_or_else(|| file.invalid(format!("unknown biome {name}")))?;
                            rules.push(rule);
                        }
                        continue;
                    }
                    Some("minecraft:structure") => {
                        rule.kind = Rule::STRUCTURE;
                        let named = &condition["structures"];
                        let names = if let Some(tag) =
                            named.as_str().and_then(|name| name.strip_prefix('#'))
                        {
                            let ids = tags.entries(source, "worldgen/structure", tag)?;
                            spend(ids.len().saturating_sub(1))?;
                            ids.iter().map(|id| out.str_shared(id)).collect::<Vec<_>>()
                        } else {
                            let list = named
                                .as_array()
                                .map_or(std::slice::from_ref(named), Vec::as_slice);
                            spend(list.len().saturating_sub(1))?;
                            let mut names = Vec::new();
                            for name in list {
                                let id = entries::full_id(name)
                                    .map_err(|problem| file.invalid(problem))?;
                                // The spawn overrides have already read these files in id order.
                                if structures.binary_search_by(|r| r.id.cmp(&id)).is_err() {
                                    return Err(file.invalid(format!("there is no structure {id}")));
                                }
                                names.push(out.str_shared(&id));
                            }
                            names
                        };
                        rule.names = out.slice_shared(&names);
                    }
                    Some("minecraft:moon_brightness") => {
                        rule.kind = Rule::MOON;
                        let range = &condition["range"];
                        let bound = |key: &str, open: f64| {
                            let exact = range.as_f64();
                            exact.or(range[key].as_f64()).unwrap_or(open) as f32
                        };
                        rule.moon = [bound("min", f32::MIN.into()), bound("max", f32::MAX.into())];
                    }
                    _ => (),
                }
                rules.push(rule);
            }
        }
        if !rules.is_empty() {
            registries.push(VariantRegistry {
                name: out.str_shared(registry.name),
                rules: out.slice_shared(&rules),
            });
        }
    }
    Ok(VariantRoot {
        registries: out.slice(&registries),
    })
}

fn light(source: &dyn Source, out: &mut Writer) -> Result<LightRoot, Error> {
    let mut monster = [[0; 3]; 3];
    for (index, name) in ["overworld", "the_nether", "the_end"]
        .into_iter()
        .enumerate()
    {
        let file = File::resource("dimension_type", name);
        let doc = file.read(source)?;
        let block = file.integer(
            &doc["monster_spawn_block_light_limit"],
            "monster_spawn_block_light_limit",
        )?;
        let (min, max) = count_range(&file, &doc["monster_spawn_light_level"])?;
        monster[index] = [block, min, max];
    }
    let file = File::resource("timeline", "day");
    let doc = file.read(source)?;
    let mut track = |name: &str| -> Result<_, Error> {
        let mut values = Vec::new();
        for frame in file.array(&doc["tracks"][name]["keyframes"], "day keyframes")? {
            values.push(SkyFrame {
                time: file.integer(&frame["ticks"], "ticks")?,
                level: file.float(&frame["value"], "light level")?,
                padding: 0,
            });
        }
        if values.is_empty() {
            return Err(file.invalid("expected at least one light keyframe"));
        }
        Ok(out.slice(&values))
    };
    let sky = track("minecraft:gameplay/sky_light_level")?;
    let sky_factor = track("minecraft:visual/sky_light_factor")?;
    let stars = track("minecraft:visual/star_brightness")?;
    let file = File::resource("timeline", "moon");
    let doc = file.read(source)?;
    let track = &doc["tracks"]["minecraft:gameplay/surface_slime_spawn_chance"];
    let frames = file.array(&track["keyframes"], "surface slime keyframes")?;
    let mut surface_slime = [0.0; 8];
    if doc["period_ticks"] != 192000
        || track["ease"] != "constant"
        || frames.len() != surface_slime.len()
    {
        return Err(file.invalid("expected a surface slime chance for each moon phase"));
    }
    for (day, frame) in frames.iter().enumerate() {
        if frame["ticks"] != day * 24_000 {
            return Err(file.invalid("expected daily surface slime keyframes"));
        }
        surface_slime[day] = file.float(&frame["value"], "surface slime chance")?;
    }
    let track = &doc["tracks"]["minecraft:visual/moon_phase"];
    let frames = file.array(&track["keyframes"], "moon phases")?;
    let mut phases = [0; 8];
    if frames.len() != phases.len() {
        return Err(file.invalid("expected eight moon phases"));
    }
    for (day, frame) in frames.iter().enumerate() {
        if frame["ticks"] != day * 24_000 {
            return Err(file.invalid("expected daily moon phases"));
        }
        let name = file.text(&frame["value"], "moon phase")?;
        phases[day] = crate::spawns::MOON_PHASES
            .iter()
            .position(|&id| id == name)
            .ok_or_else(|| file.invalid(format!("unknown moon phase {name}")))?
            as u8;
    }
    let file = File::resource("timeline", "early_game");
    let doc = file.read(source)?;
    let frames = file.array(&doc["tracks"][PATROLS]["keyframes"], "patrol keyframes")?;
    let [before, after] = frames else {
        return Err(file.invalid("expected two patrol keyframes"));
    };
    if before["ticks"] != 0 || before["value"] != false || after["value"] != true {
        return Err(file.invalid("expected patrols to switch on once"));
    }
    Ok(LightRoot {
        patrol_start: file.integer(&after["ticks"], "ticks")?,
        sky,
        sky_factor,
        stars,
        surface_slime,
        phases,
        monster,
        padding: [0; 3],
    })
}

fn targets(source: &dyn Source, out: &mut Writer) -> Result<TargetRoot, Error> {
    // Keep this order in step with the terrain generator's climate samples.
    let parameters = [
        "temperature",
        "vegetation",
        "continents",
        "erosion",
        "depth",
        "ridges",
    ];
    let file = File::resource("worldgen/noise_settings", "overworld");
    let doc = file.read(source)?;
    let mut targets = Vec::new();
    for target in file.array(&doc["spawn_target"], "spawn_target")? {
        let fields = target
            .as_object()
            .ok_or_else(|| file.invalid("expected a spawn target object"))?;
        let mut record = Target::zeroed();
        for (name, range) in fields {
            let index = name
                .strip_prefix("minecraft:overworld/")
                .and_then(|name| parameters.iter().position(|parameter| *parameter == name))
                .ok_or_else(|| file.invalid(format!("unknown spawn target parameter {name}")))?;
            let [min, max] = file.array(range, name)? else {
                return Err(file.invalid(format!("expected two bounds for {name}")));
            };
            let min = file.float(min, name)?;
            let max = file.float(max, name)?;
            if min > max {
                return Err(file.invalid(format!("inverted spawn target bounds for {name}")));
            }
            record.present |= 1 << index;
            record.ranges[index] = [min, max];
        }
        targets.push(record);
    }
    if targets.is_empty() {
        return Err(file.invalid("expected at least one spawn target"));
    }
    Ok(TargetRoot {
        targets: out.slice(&targets),
    })
}

#[test]
fn structure_lists_spend_the_spawn_budget_before_lookup() {
    use glowberry_bake::{LayeredSource, MemorySource};
    let run = |count, id| {
        let variant = serde_json::json!({"asset_id":"test:a","baby_asset_id":"test:b",
            "spawn_conditions":[{"priority":1,"condition":{"type":"structure",
                "structures":vec![id;count]}}]});
        let source = LayeredSource {
            base: crate::tests::files(),
            overlay: MemorySource::new([(
                "data/minecraft/cat_variant/all_black.json".into(),
                variant.to_string().into_bytes(),
            )]),
        };
        Sections::bake(&source, &mut Reader::default(), &mut Writer::new()).err()
    };
    let error = run(4097, "test:missing").unwrap().to_string();
    assert!(error.contains("4096 spawn condition tests"), "{error}");
    let others = SyncedRegistry::get("minecraft:cat_variant")
        .unwrap()
        .entries
        .len()
        - 1;
    assert!(run(4096 - others, "minecraft:swamp_hut").is_none());
    assert!(run(4097 - others, "minecraft:swamp_hut").is_some());
}
