//! The terrain image: all three dimensions' worldgen definitions
//! (noises, density functions, material rules, noise settings and what the
//! surface rules ask of a biome) as one minified JSON document, which the
//! generators parse when they're built. The biome parameter lists stay in
//! the binary: only Mojang's code can produce them.
//!
//! Amplified and large biomes worlds each have a section of their own with
//! the noise settings and density functions no other world reads.
//!
//! Record layouts live here, because this file is what the image's
//! fingerprint covers.

use glowberry_bake::{
    Content, Error, Pod, Section, Source, Spec, Str, Writer, Zeroable, resource_path,
};
use serde_json::{Map, Value};

use crate::Shape;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TerrainRoot {
    pub worldgen: Section<Str>,
    amplified: Section<Str>,
    large_biomes: Section<Str>,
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

/// The worldgen definitions, parsed from their deferred section and dropped
/// once the generator has compiled its rules.
pub(crate) fn worldgen_json() -> Value {
    let section = CONTENT.section_data(|root| root.worldgen);
    let text = section.slice(section.root().bytes());
    serde_json::from_slice(text).expect("the terrain image's worldgen data")
}

/// What `shape` adds to [`worldgen_json`] and replaces in it: its
/// `noise_settings` and the density functions only it uses.
pub(crate) fn shape_json(shape: Shape) -> Option<Value> {
    let section = match shape {
        Shape::Normal => return None,
        Shape::Amplified => CONTENT.section_data(|root| root.amplified),
        Shape::LargeBiomes => CONTENT.section_data(|root| root.large_biomes),
    };
    let text = section.slice(section.root().bytes());
    Some(serde_json::from_slice(text).expect("the terrain image's preset data"))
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
        ("end_noise_settings", "minecraft:end"),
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
    let mut shape = |name: &str| {
        let id = format!("minecraft:{name}");
        let settings = source.json(&resource_path("worldgen/noise_settings", &id))?;
        let prefix = format!("minecraft:overworld_{name}/");
        let functions = blob["density_function"].as_object_mut().unwrap();
        let mut own = Map::new();
        functions.retain(|id, function| {
            let shared = !id.starts_with(&prefix);
            if !shared {
                own.insert(id.clone(), function.take());
            }
            shared
        });
        Ok::<_, Error>(serde_json::json!({ "noise_settings": settings, "density_function": own }))
    };
    let (amplified, large_biomes) = (shape("amplified")?, shape("large_biomes")?);
    let amplified = out.section(|out| out.str(&amplified.to_string()));
    let large_biomes = out.section(|out| out.str(&large_biomes.to_string()));
    let worldgen = out.section(|out| out.str(&Value::Object(blob).to_string()));
    out.begin_index();
    out.root(&TerrainRoot {
        worldgen,
        amplified,
        large_biomes,
    });
    Ok(())
}

/// Every resource of `kind` in every namespace, keyed by its id.
fn registry(source: &dyn Source, kind: &str) -> Result<Map<String, Value>, Error> {
    let mut out = Map::new();
    for resource in source.resources(kind)? {
        out.insert(resource.id, source.json(&resource.path)?);
    }
    Ok(out)
}
