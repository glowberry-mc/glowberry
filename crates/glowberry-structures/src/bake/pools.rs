//! Jigsaw settings, weighted pools and their distinct elements.

use std::collections::{BTreeMap, BTreeSet};

use glowberry_bake::{Error, Image, Pod, Section, Source, Span, Str, View, Writer, Zeroable};
use glowberry_terrain::Adjustment;
use serde_json::Value;

use super::{flag, int, text};
use crate::{
    pieces::jigsaw::{Element, ElementAsset, Pool, Settings},
    template::TemplateId,
};

pub(crate) const EMPTY: &str = "minecraft:empty_pool_element";
pub(crate) const FEATURE: &str = "minecraft:feature_pool_element";
pub(crate) const LIST: &str = "minecraft:list_pool_element";
pub(crate) const LEGACY: &str = "minecraft:legacy_single_pool_element";
pub(crate) const SINGLE: &str = "minecraft:single_pool_element";
pub(crate) const RIGID: &str = "rigid";
pub(crate) const MATCH_TERRAIN: &str = "terrain_matching";
pub(crate) const MISSING_STAIR: &str =
    "minecraft:ancient_city/walls/intact_horizontal_wall_stairs_5";

pub(super) fn builds(id: &str) -> bool {
    id.starts_with("minecraft:village_")
        || id.starts_with("minecraft:abandoned_camp_")
        || matches!(
            id,
            "minecraft:pillager_outpost"
                | "minecraft:bastion_remnant"
                | "minecraft:trail_ruins"
                | "minecraft:ancient_city"
                | "minecraft:trial_chambers"
        )
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct SettingsRecord {
    pool: Str,
    anchor: Str,
    aliases: Span<Span<AliasRecord>>,
    distance: i32,
    heights: [i32; 2],
    padding: i32,
    depth: u8,
    flags: u8,
    adjustment: u8,
    reserved: u8,
}

const RESERVE: u8 = 1;
const PROJECT: u8 = 2;
const KEEP_WATER: u8 = 4;

pub(super) fn decode_settings(view: View<SettingsRecord>) -> Settings {
    let anchor = view.str(view.anchor);
    Settings {
        pool: view.str(view.pool),
        depth: view.depth,
        distance: view.distance,
        heights: view.heights,
        reserve: view.flags & RESERVE != 0,
        project: view.flags & PROJECT != 0,
        anchor: (!anchor.is_empty()).then_some(anchor),
        padding: view.padding,
        keep_water: view.flags & KEEP_WATER != 0,
        aliases: Aliases(view.image(), view.slice(view.aliases)),
        adjustment: match view.adjustment {
            0 => None,
            1 => Some(Adjustment::Thin),
            2 => Some(Adjustment::Box),
            3 => Some(Adjustment::Bury),
            4 => Some(Adjustment::Encapsulate),
            _ => unreachable!("baked terrain adjustment"),
        },
    }
}

pub(super) fn bake_settings(out: &mut Writer, json: &Value) -> SettingsRecord {
    let adjustment = match json["terrain_adaptation"].as_str() {
        None => 0,
        Some("beard_thin") => 1,
        Some("beard_box") => 2,
        Some("bury") => 3,
        Some("encapsulate") => 4,
        Some(other) => panic!("unknown jigsaw terrain adjustment {other}"),
    };
    let project = json.get("project_start_to_heightmap").is_some();
    if project {
        assert_eq!(json["project_start_to_heightmap"], "WORLD_SURFACE_WG");
    }
    let height = &json["start_height"];
    let heights = if height.get("absolute").is_some() {
        [int(height, "absolute"); 2]
    } else {
        assert_eq!(height["type"], "minecraft:uniform");
        [
            int(&height["min_inclusive"], "absolute"),
            int(&height["max_inclusive"], "absolute"),
        ]
    };
    SettingsRecord {
        pool: out.str(text(json, "start_pool")),
        anchor: out.str(json["start_jigsaw_name"].as_str().unwrap_or_default()),
        aliases: bake_aliases(out, &json["pool_aliases"]),
        distance: int(json, "max_distance_from_center"),
        heights,
        padding: json
            .get("dimension_padding")
            .map_or(0, |_| int(json, "dimension_padding")),
        depth: u8::try_from(int(json, "size")).expect("a jigsaw depth"),
        flags: flag(json, "use_expansion_hack", RESERVE)
            | if project { PROJECT } else { 0 }
            | if json["liquid_settings"] == "ignore_waterlogging" {
                0
            } else {
                KEEP_WATER
            },
        adjustment,
        reserved: 0,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct AliasRecord {
    maps: Span<[Str; 2]>,
    weight: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Aliases(&'static Image, &'static [Span<AliasRecord>]);

impl Aliases {
    pub(crate) fn none() -> Self {
        Self(super::CONTENT.get().image(), &[])
    }

    pub(crate) fn groups(self) -> impl ExactSizeIterator<Item = AliasGroup> {
        self.1
            .iter()
            .map(move |group| AliasGroup(self.0.view(group)))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AliasGroup(View<Span<AliasRecord>>);

impl AliasGroup {
    pub(crate) fn choices(self) -> impl Iterator<Item = AliasChoice> {
        self.0
            .slice(*self.0)
            .iter()
            .map(move |choice| AliasChoice(self.0.image().view(choice)))
    }
}

pub(crate) struct AliasChoice(View<AliasRecord>);

impl AliasChoice {
    pub(crate) fn weight(&self) -> i32 {
        self.0.weight
    }

    pub(crate) fn maps(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.0
            .slice(self.0.maps)
            .iter()
            .map(move |&[alias, target]| (self.0.str(alias), self.0.str(target)))
    }
}

fn bake_aliases(out: &mut Writer, json: &Value) -> Span<Span<AliasRecord>> {
    let mut groups = Vec::new();
    for binding in json.as_array().into_iter().flatten() {
        let mut choices = Vec::new();
        match text(binding, "type") {
            "minecraft:random" => {
                let alias = out.str(text(binding, "alias"));
                for target in binding["targets"].as_array().expect("alias targets") {
                    let target_id = out.str(text(target, "data"));
                    choices.push(AliasRecord {
                        weight: int(target, "weight"),
                        maps: out.slice(&[[alias, target_id]]),
                    });
                }
            }
            "minecraft:random_group" => {
                for group in binding["groups"].as_array().expect("alias groups") {
                    let maps: Vec<_> = group["data"]
                        .as_array()
                        .expect("alias mappings")
                        .iter()
                        .map(|map| {
                            assert_eq!(map["type"], "minecraft:direct");
                            [out.str(text(map, "alias")), out.str(text(map, "target"))]
                        })
                        .collect();
                    choices.push(AliasRecord {
                        weight: int(group, "weight"),
                        maps: out.slice(&maps),
                    });
                }
            }
            other => panic!("unknown jigsaw pool alias {other}"),
        }
        groups.push(out.slice(&choices));
    }
    out.slice(&groups)
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct PoolRecord {
    pub id: Str,
    fallback: Str,
    entries: Span<[u16; 2]>,
}

pub(super) fn decode_pool(view: View<PoolRecord>) -> Pool {
    Pool {
        fallback: view.str(view.fallback),
        entries: view.slice(view.entries),
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ElementRecord {
    children: Span<u16>,
    // Zero means use the named asset table, otherwise this is a one-based template index.
    template: u16,
    named_asset: u16,
    // One-based so zero can represent an empty processor list.
    processors: u16,
    kind: u8,
    projection: u8,
}

const KINDS: [&str; 5] = [EMPTY, FEATURE, LEGACY, LIST, SINGLE];
const PROJECTIONS: [&str; 3] = ["", RIGID, MATCH_TERRAIN];

pub(super) fn decode_element(root: View<Baked>, entry: &ElementRecord) -> Element {
    let asset = match entry.template.checked_sub(1) {
        Some(index) => ElementAsset::Template(TemplateId(index)),
        None => ElementAsset::Named(
            root.str(root.slice(root.named_assets)[usize::from(entry.named_asset)]),
        ),
    };
    Element {
        asset,
        processors: entry.processors.checked_sub(1),
        projection: PROJECTIONS[usize::from(entry.projection)],
        kind: KINDS[usize::from(entry.kind)],
        children: root.slice(entry.children),
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    asset: String,
    processors: String,
    projection: String,
    kind: String,
    children: Vec<Self>,
}

impl Entry {
    fn read(json: &Value) -> Self {
        let kind = text(json, "element_type");
        let asset = match kind {
            LEGACY | SINGLE => text(json, "location"),
            FEATURE => text(json, "feature"),
            EMPTY | LIST => "",
            _ => panic!("unknown jigsaw pool element {kind}"),
        };
        let processors = json["processors"].as_str().unwrap_or_default();
        if matches!(kind, LEGACY | SINGLE) && processors.is_empty() {
            assert_eq!(json["processors"]["processors"], serde_json::json!([]));
        }
        Self {
            asset: asset.to_owned(),
            processors: processors.to_owned(),
            projection: json["projection"].as_str().unwrap_or_default().to_owned(),
            kind: kind.to_owned(),
            children: json["elements"]
                .as_array()
                .map_or_else(Vec::new, |entries| entries.iter().map(Self::read).collect()),
        }
    }

    fn gather<'a>(&'a self, all: &mut BTreeSet<&'a Self>) {
        all.insert(self);
        for child in &self.children {
            child.gather(all);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Baked {
    pub pools: Span<PoolRecord>,
    pub elements: Span<ElementRecord>,
    pub processors: Span<super::processors::ListRecord>,
    named_assets: Span<Str>,
}

#[cold]
pub(super) fn bake(
    source: &dyn Source,
    out: &mut Writer,
    template_index: impl Fn(&str) -> Option<usize>,
) -> Result<Section<Baked>, Error> {
    let mut pools = BTreeMap::new();
    for resource in source.resources("worldgen/template_pool")? {
        let json = source.json(&resource.path)?;
        let fallback = text(&json, "fallback").to_owned();
        let entries: Vec<_> = json["elements"]
            .as_array()
            .expect("a pool's elements")
            .iter()
            .map(|entry| {
                let weight = u16::try_from(int(entry, "weight")).expect("a pool element weight");
                (Entry::read(&entry["element"]), weight)
            })
            .collect();
        pools.insert(resource.id, (fallback, entries));
    }

    // The element key used by saved pieces must stay in the same sort order.
    let mut distinct = BTreeSet::new();
    for (entry, _) in pools.values().flat_map(|(_, entries)| entries) {
        entry.gather(&mut distinct);
    }
    let indices: BTreeMap<_, _> = distinct
        .into_iter()
        .enumerate()
        .map(|(index, entry)| (entry, u16::try_from(index).expect("a jigsaw element index")))
        .collect();

    let processor_ids: BTreeSet<_> = indices
        .keys()
        .map(|element| element.processors.as_str())
        .filter(|id| !id.is_empty())
        .collect();
    let processor_lists = super::processors::read(source, processor_ids)?;

    Ok(out.section(|out| {
        let mut strings = BTreeMap::new();
        let mut intern =
            |out: &mut Writer, value| *strings.entry(value).or_insert_with(|| out.str(value));
        let mut named_assets = Vec::new();
        let mut named_indices = BTreeMap::new();
        let mut elements = Vec::with_capacity(indices.len());
        for &entry in indices.keys() {
            let children: Vec<_> = entry.children.iter().map(|child| indices[child]).collect();
            let template =
                if matches!(entry.kind.as_str(), LEGACY | SINGLE) && entry.asset != MISSING_STAIR {
                    template_index(&entry.asset)
                } else {
                    None
                };
            let (template, named_asset) = match template {
                Some(index) => (u16::try_from(index + 1).expect("a template index"), 0),
                None => {
                    let index = *named_indices.entry(&entry.asset).or_insert_with(|| {
                        let index = u16::try_from(named_assets.len()).expect("a named asset index");
                        named_assets.push(out.str(&entry.asset));
                        index
                    });
                    (0, index)
                }
            };
            let processors = if entry.processors.is_empty() {
                0
            } else {
                let index = processor_lists
                    .binary_search_by_key(&entry.processors.as_str(), |&(id, _)| id)
                    .expect("a baked processor list");
                u16::try_from(index + 1).expect("a processor list index")
            };
            elements.push(ElementRecord {
                children: out.slice(&children),
                template,
                named_asset,
                processors,
                kind: KINDS.iter().position(|&kind| kind == entry.kind).unwrap() as u8,
                projection: PROJECTIONS
                    .iter()
                    .position(|&projection| projection == entry.projection)
                    .expect("a jigsaw projection") as u8,
            });
        }
        let records: Vec<_> = pools
            .iter()
            .map(|(id, (fallback, entries))| {
                assert!(
                    pools.contains_key(fallback),
                    "unknown fallback pool {fallback}"
                );
                let entries: Vec<_> = entries
                    .iter()
                    .map(|(entry, weight)| [indices[entry], *weight])
                    .collect();
                PoolRecord {
                    id: intern(out, id),
                    fallback: intern(out, fallback),
                    entries: out.slice(&entries),
                }
            })
            .collect();
        let processors = super::processors::bake(out, &processor_lists);
        Baked {
            pools: out.slice(&records),
            elements: out.slice(&elements),
            processors,
            named_assets: out.slice(&named_assets),
        }
    }))
}
