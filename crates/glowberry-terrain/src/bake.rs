//! The terrain image: the overworld's and the Nether's worldgen definitions
//! (noises, density functions, material rules, noise settings and what the
//! surface rules ask of a biome) as one minified JSON document, which the
//! generators parse when they're built. The biome parameter lists stay in
//! the binary: only Mojang's code can produce them.
//!
//! Record layouts live here, because this file is what the image's
//! fingerprint covers.

use glowberry_bake::{Content, Error, Pod, Source, Spec, Str, Writer, Zeroable};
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
    let worldgen = "data/minecraft/worldgen";
    let mut blob = Map::new();
    for kind in [
        "noise",
        "density_function",
        "material_rule",
        "material_condition",
    ] {
        let entries = registry(source, &format!("{worldgen}/{kind}"))?;
        blob.insert(kind.into(), Value::Object(entries));
    }
    blob.insert(
        "noise_settings".into(),
        source.json(&format!("{worldgen}/noise_settings/overworld.json"))?,
    );
    blob.insert(
        "nether_noise_settings".into(),
        source.json(&format!("{worldgen}/noise_settings/nether.json"))?,
    );
    // Only what the surface rules ask of a biome.
    let biomes = registry(source, &format!("{worldgen}/biome"))?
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

/// Every JSON file under `dir`, keyed by its id. End definitions are left
/// out; nothing here generates them yet.
fn registry(source: &dyn Source, dir: &str) -> Result<Map<String, Value>, Error> {
    let files = source
        .list(dir)
        .map_err(|e| Error::new(format!("listing {dir} in {}: {e}", source.describe())))?;
    let mut out = Map::new();
    for file in files {
        let Some(stem) = file.strip_suffix(".json") else {
            continue;
        };
        let mut folders = stem.split('/').rev().skip(1);
        if folders.any(|folder| folder == "end") {
            continue;
        }
        out.insert(
            format!("minecraft:{stem}"),
            source.json(&format!("{dir}/{file}"))?,
        );
    }
    Ok(out)
}
