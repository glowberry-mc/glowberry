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

use std::collections::HashSet;

use glowberry_bake::{Content, Error, Pod, Source, Span, Spec, Str, View, Writer, Zeroable};
use glowberry_data::BlockState;
use glowberry_terrain::climate;
use serde_json::{Map, Value};

pub mod templates;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FeaturesRoot {
    pub worldgen: Str,
    templates: Span<TemplateRecord>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct TemplateRecord {
    name: Str,
    blocks: Span<TemplateBlock>,
    pub size: [u8; 3],
    padding: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct TemplateBlock {
    pub position: [u8; 3],
    padding: u8,
    pub state: BlockState,
}

pub(crate) fn template(id: &str) -> Option<View<TemplateRecord>> {
    let content = CONTENT.get();
    let records = content.slice(content.templates);
    let index = records
        .binary_search_by(|entry| content.str(entry.name).cmp(id))
        .ok()?;
    Some(content.image().view(&records[index]))
}

impl TemplateRecord {
    pub(crate) fn blocks(image: View<Self>) -> &'static [TemplateBlock] {
        image.slice(image.blocks)
    }
}

fn bake_templates(source: &dyn Source, out: &mut Writer) -> Result<Span<TemplateRecord>, Error> {
    let mut records = Vec::new();
    for (resource, ()) in templates::resources(source, [("fossil", ()), ("spring", ())])? {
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
                assert!(!block.contains("nbt"), "{} has block entities", resource.id);
                TemplateBlock {
                    position: templates::position(block, "pos"),
                    padding: 0,
                    state: palette[block.int("state").expect("a palette index") as usize],
                }
            })
            .collect();
        records.push(TemplateRecord {
            name: out.str(&resource.id),
            blocks: out.slice(&blocks),
            size: templates::position(&root, "size"),
            padding: 0,
        });
    }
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

/// The definitions, as one JSON object.
pub(crate) fn worldgen_json() -> &'static str {
    let content = CONTENT.get();
    content.str(content.worldgen)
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
    ] {
        let order = names.iter().map(|&name| Value::from(name)).collect();
        root.insert(format!("{dimension}_biomes"), Value::Array(order));
    }
    let worldgen = out.str(&Value::Object(root).to_string());
    let templates = bake_templates(source, out)?;
    out.root(&FeaturesRoot {
        worldgen,
        templates,
    });
    Ok(())
}

/// Every resource of `kind` in every namespace, keyed by its id.
fn collect(source: &dyn Source, kind: &str) -> Result<Map<String, Value>, Error> {
    let mut out = Map::new();
    for resource in source.resources(kind)? {
        out.insert(resource.id, source.json(&resource.path)?);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) fn template_count() -> usize {
    CONTENT.get().templates.len()
}
