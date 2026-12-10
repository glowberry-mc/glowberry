//! The terrain image: the overworld's and the Nether's worldgen definitions
//! (noises, density functions, material rules, noise settings and what the
//! surface rules ask of a biome) as one minified JSON document, which the
//! generators parse when they're built. The biome parameter lists stay in
//! the binary: only Mojang's code can produce them.
//!
//! Record layouts live here, because this file is what the image's
//! fingerprint covers.

use glowberry_bake::{Content, Error, Pod, Source, Spec, Str, Writer, Zeroable, resource_path};
use serde_json::{Map, Value};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TerrainRoot {
    pub worldgen: Str,
}

/// The terrain image, for the server to open at startup. Its key folds in
/// the data crate's fingerprint.
pub const IMAGE: Spec = Spec {
    name: "terrain",
    fingerprint: glowberry_bake::fold(
        glowberry_bake::fingerprint(env!("GLOWBERRY_BAKE_FINGERPRINT")),
        glowberry_data::IMAGE.fingerprint,
    ),
    bake,
};

static CONTENT: Content<TerrainRoot> = Content::new(IMAGE);

/// The worldgen definitions, as one JSON object.
pub(crate) fn worldgen_json() -> &'static str {
    let content = CONTENT.get();
    content.str(content.worldgen)
}

fn bake(source: &dyn Source, out: &mut Writer) -> Result<(), Error> {
    let mut blob = Map::new();
    for kind in [
        "noise",
        "density_function",
        "material_rule",
        "material_condition",
    ] {
        let entries = registry(source, &format!("worldgen/{kind}"))?;
        blob.insert(kind.into(), Value::Object(entries));
    }
    for (key, id) in [
        ("noise_settings", "minecraft:overworld"),
        ("nether_noise_settings", "minecraft:nether"),
    ] {
        let settings = source.json(&resource_path("worldgen/noise_settings", id))?;
        blob.insert(key.into(), settings);
    }
    // Only what the surface rules ask of a biome.
    let biomes = registry(source, "worldgen/biome")?
        .into_iter()
        .map(|(id, biome)| {
            let keep: Map<String, Value> = ["temperature", "temperature_modifier"]
                .into_iter()
                .filter_map(|k| Some((k.to_owned(), biome.get(k)?.clone())))
                .collect();
            (id, Value::Object(keep))
        })
        .collect();
    blob.insert("biome".into(), Value::Object(biomes));
    let worldgen = out.str(&Value::Object(blob).to_string());
    out.root(&TerrainRoot { worldgen });
    Ok(())
}

/// Every resource of `kind` in every namespace, keyed by its id. End
/// definitions are left out; nothing here generates them yet.
fn registry(source: &dyn Source, kind: &str) -> Result<Map<String, Value>, Error> {
    let mut out = Map::new();
    for resource in source.resources(kind)? {
        let (_, path) = resource.id.split_once(':').unwrap();
        let mut folders = path.split('/').rev().skip(1);
        if folders.any(|folder| folder == "end") {
            continue;
        }
        out.insert(resource.id, source.json(&resource.path)?);
    }
    Ok(out)
}
