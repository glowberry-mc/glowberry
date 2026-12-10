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

use glowberry_bake::{Content, Error, Pod, Source, Spec, Str, Writer, Zeroable};
use glowberry_terrain::climate;
use serde_json::{Map, Value};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FeaturesRoot {
    pub worldgen: Str,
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
    let worldgen = "data/minecraft/worldgen";
    let mut root = Map::new();
    for registry in [
        "carver",
        "feature",
        "placed_feature",
        "block_state_provider",
    ] {
        let entries = collect(source, &format!("{worldgen}/{registry}"))?;
        root.insert(registry.into(), Value::Object(entries));
    }
    // Only the processor lists features name: the rest belong to structures.
    let mut processors = collect(source, &format!("{worldgen}/processor_list"))?;
    let named: HashSet<&str> = root["feature"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|feature| ["fossil_processors", "overlay_processors"].map(|key| &feature[key]))
        .filter_map(Value::as_str)
        .collect();
    processors.retain(|id, _| named.contains(id.as_str()));
    root.insert("processor_list".into(), Value::Object(processors));
    let biomes = collect(source, &format!("{worldgen}/biome"))?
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
    out.root(&FeaturesRoot { worldgen });
    Ok(())
}

/// Every JSON file under `dir`, keyed by namespaced id.
fn collect(source: &dyn Source, dir: &str) -> Result<Map<String, Value>, Error> {
    let files = source
        .list(dir)
        .map_err(|e| Error::new(format!("listing {dir} in {}: {e}", source.describe())))?;
    let mut out = Map::new();
    for file in files {
        if let Some(stem) = file.strip_suffix(".json") {
            let json = source.json(&format!("{dir}/{file}"))?;
            out.insert(format!("minecraft:{stem}"), json);
        }
    }
    Ok(out)
}
