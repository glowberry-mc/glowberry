//! The features image: what carvers and features need from the worldgen
//! data, as one minified JSON document that each dimension's `Features`
//! parses when it's built. Each biome's carvers and feature steps; every
//! carver, configured feature, placed feature and block state provider by
//! id; the processor lists features name; and each dimension's biomes in its
//! biome source's order, which decides how features are ordered within a
//! step.
//!
//! Record layouts live here, because this file is what the image's
//! fingerprint covers.

use std::{collections::HashSet, sync::OnceLock};

use glowberry_bake::{
    Content, Error, Pod, Section, Source, Span, Spec, Str, View, Writer, Zeroable,
};
use glowberry_data::BlockState;
use glowberry_terrain::climate;
use serde_json::{Map, Value};

pub mod templates;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FeaturesRoot {
    pub worldgen: Section<Str>,
    templates: Span<TemplateRecord>,
    /// Every configured feature's id, sorted, for commands to name.
    features: Span<Str>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TemplateRecord {
    blocks: Section<Span<TemplateBlock>>,
    name: Str,
    size: [u8; 3],
    padding: [u8; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct TemplateBlock {
    pub position: [u8; 3],
    padding: u8,
    pub state: BlockState,
}

type LoadedBlocks = OnceLock<&'static [TemplateBlock]>;

static TEMPLATE_BLOCKS: OnceLock<Box<[LoadedBlocks]>> = OnceLock::new();

pub(crate) fn template(id: &str) -> Option<usize> {
    let content = CONTENT.get();
    content
        .slice(content.templates)
        .binary_search_by(|entry| content.str(entry.name).cmp(id))
        .ok()
}

fn template_entry(index: usize) -> View<TemplateRecord> {
    let content = CONTENT.get();
    content
        .image()
        .view(&content.slice(content.templates)[index])
}

pub(crate) fn template_size(index: usize) -> [u8; 3] {
    template_entry(index).size
}

pub(crate) fn template_blocks(index: usize) -> &'static [TemplateBlock] {
    let loaded = TEMPLATE_BLOCKS.get_or_init(|| {
        (0..CONTENT.get().templates.len())
            .map(|_| LoadedBlocks::new())
            .collect()
    });
    loaded[index].get_or_init(|| {
        let entry = template_entry(index);
        let section = entry.image().section(entry.blocks);
        section.slice(*section)
    })
}

fn bake_templates(source: &dyn Source, out: &mut Writer) -> Result<Span<TemplateRecord>, Error> {
    let mut records = Vec::new();
    for (resource, ()) in templates::resources(
        source,
        [("fossil", ()), ("spring", ()), ("desert_well", ())],
    )? {
        let root = templates::read(source, &resource)?;
        let palette: Vec<_> = root
            .compound_list("palette")
            .expect("a template palette")
            .map(templates::state)
            .collect();
        let blocks: Vec<_> = root
            .compound_list("blocks")
            .expect("a block list")
            .map(|block| {
                if let Some(nbt) = block.compound("nbt") {
                    // The brushable block starts empty. Its processor supplies the loot.
                    assert_eq!(nbt.str("id"), Some("minecraft:brushable_block"));
                    assert!(nbt.iter().all(|(key, _)| key == "id"
                        || key == "components"
                            && nbt.compound("components").is_some_and(|c| c.is_empty())));
                }
                TemplateBlock {
                    position: templates::position(block, "pos"),
                    padding: 0,
                    state: palette[block.int("state").expect("a palette index") as usize],
                }
            })
            .collect();
        let blocks = out.section(|out| out.slice(&blocks));
        records.push((resource.id, templates::position(&root, "size"), blocks));
    }
    out.begin_index();
    let records: Vec<_> = records
        .into_iter()
        .map(|(name, size, blocks)| TemplateRecord {
            blocks,
            name: out.str(&name),
            size,
            padding: [0; 5],
        })
        .collect();
    Ok(out.slice(&records))
}

/// The features image, for the server to open at startup. Its key folds in
/// the terrain crate's fingerprint (which covers the biome order) and
/// through it the data crate's.
pub const IMAGE: Spec = Spec {
    name: "features",
    fingerprint: glowberry_bake::fold(
        glowberry_bake::fingerprint(env!("GLOWBERRY_BAKE_FINGERPRINT")),
        glowberry_terrain::IMAGE.fingerprint,
    ),
    bake,
};

static CONTENT: Content<FeaturesRoot> = Content::new(IMAGE);

/// The definitions, parsed from their deferred section and dropped once the
/// generators have been built.
pub(crate) fn worldgen_json() -> Value {
    let section = CONTENT.section_data(|root| root.worldgen);
    let text = section.slice(section.root().bytes());
    serde_json::from_slice(text).expect("the features image's JSON")
}

pub(crate) fn feature_ids() -> impl Iterator<Item = &'static str> {
    let content = CONTENT.get();
    content
        .slice(content.features)
        .iter()
        .map(move |&id| content.str(id))
}

fn bake(source: &dyn Source, out: &mut Writer) -> Result<(), Error> {
    let mut root = Map::new();
    for registry in [
        "carver",
        "feature",
        "placed_feature",
        "block_state_provider",
    ] {
        let entries = collect(source, &format!("worldgen/{registry}"))?;
        root.insert(registry.into(), Value::Object(entries));
    }
    root.insert("bone_meal_flowers".into(), bone_meal_flowers(source)?);
    // Only the processor lists features name: the rest belong to structures.
    let mut processors = collect(source, "worldgen/processor_list")?;
    let named: HashSet<&str> = root["feature"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|feature| ["fossil_processors", "overlay_processors"].map(|key| &feature[key]))
        .filter_map(Value::as_str)
        .collect();
    processors.retain(|id, _| named.contains(id.as_str()));
    root.insert("processor_list".into(), Value::Object(processors));
    let biomes = collect(source, "worldgen/biome")?
        .into_iter()
        .map(|(name, biome)| {
            let kept: Map<String, Value> =
                ["carvers", "features", "temperature", "temperature_modifier"]
                    .into_iter()
                    .filter_map(|key| Some((key.to_owned(), biome.get(key)?.clone())))
                    .collect();
            (name, Value::Object(kept))
        })
        .collect();
    root.insert("biome".into(), Value::Object(biomes));
    // The biome order is Mojang's code's, so it comes from the terrain
    // crate's parameter tables rather than from a file.
    for (dimension, names) in [
        ("overworld", climate::NAMES),
        ("nether", climate::nether::NAMES),
        ("end", glowberry_terrain::end::BIOMES),
    ] {
        let order = names.iter().map(|&name| Value::from(name)).collect();
        root.insert(format!("{dimension}_biomes"), Value::Array(order));
    }
    let feature_names: Vec<String> = root["feature"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let worldgen = out.section(|out| out.str(&Value::Object(root).to_string()));
    let templates = bake_templates(source, out)?;
    let ids: Vec<Str> = feature_names.iter().map(|id| out.str(id)).collect();
    let features = out.slice(&ids);
    out.root(&FeaturesRoot {
        worldgen,
        templates,
        features,
    });
    Ok(())
}

// These tags belong to world generation and are never sent to the client.
fn bone_meal_flowers(source: &dyn Source) -> Result<Value, Error> {
    let mut flowers = Vec::new();
    for tag in source.resources("tags/worldgen/feature")? {
        if !tag.id.ends_with(":can_spawn_from_bone_meal") {
            continue;
        }
        let data = source.json(&tag.path)?;
        let ids = data["values"]
            .as_array()
            .ok_or_else(|| Error::new(format!("{} needs a values array", tag.path)))?;
        for id in ids {
            if !flowers.contains(id) {
                flowers.push(id.clone());
            }
        }
    }
    Ok(Value::Array(flowers))
}

/// Every resource of `kind` in every namespace, keyed by its id.
fn collect(source: &dyn Source, kind: &str) -> Result<Map<String, Value>, Error> {
    let mut out = Map::new();
    for resource in source.resources(kind)? {
        out.insert(resource.id, source.json(&resource.path)?);
    }
    Ok(out)
}

#[test]
fn bone_meal_tags_keep_distinct_feature_ids_across_namespaces() {
    let source = glowberry_bake::MemorySource::new([
        (
            "data/minecraft/tags/worldgen/feature/can_spawn_from_bone_meal.json".into(),
            br#"{"values":["minecraft:flower_plain"]}"#.to_vec(),
        ),
        (
            "data/test/tags/worldgen/feature/can_spawn_from_bone_meal.json".into(),
            br#"{"values":["minecraft:flower_plain","test:flower_plain"]}"#.to_vec(),
        ),
        (
            "data/test/tags/worldgen/feature/unrelated.json".into(),
            br#"{"values":["test:tree"]}"#.to_vec(),
        ),
    ]);
    assert_eq!(
        bone_meal_flowers(&source).unwrap(),
        serde_json::json!(["minecraft:flower_plain", "test:flower_plain"])
    );
}
