//! Extra levels may choose a small biome list instead of a shipped preset.
use std::sync::OnceLock;

use glowberry_bake::{MemorySource, Source, resource_path};
use glowberry_terrain::climate::{BiomeSearch, quantise};
use serde_json::Value;

use super::pack::keys;

pub(crate) struct List {
    names: Vec<String>,
    rows: Vec<[i16; 14]>,
    scale: Option<u8>,
    search: OnceLock<BiomeSearch>,
}

impl List {
    pub(crate) fn parse(generator: &Value, files: &MemorySource) -> Result<Option<Self>, String> {
        let v = &generator["biome_source"];
        let tile = match v["type"].as_str() {
            Some("minecraft:checkerboard" | "checkerboard") => true,
            Some("minecraft:multi_noise" | "multi_noise") if v.get("biomes").is_some() => false,
            _ => return Ok(None),
        };
        if matches!(
            generator["settings"].as_str(),
            Some("minecraft:nether" | "minecraft:end" | "nether" | "end")
        ) {
            return Err("biomes require overworld terrain".into());
        }
        let scale = if tile {
            keys(v, &["type", "biomes", "scale"])?;
            Some(
                v.get("scale")
                    .map_or(Some(2), Value::as_u64)
                    .filter(|s| *s <= 16)
                    .ok_or("scale: expected 0 to 16")? as u8,
            )
        } else {
            keys(v, &["type", "biomes"])?;
            None
        };
        let entries = v["biomes"]
            .as_array()
            .filter(|l| (1..=64).contains(&l.len()))
            .ok_or("biomes: expected 1 to 64 entries")?;
        let mut rows: Vec<[i16; 14]> = Vec::new();
        let mut names = Vec::new();
        let base = crate::content::generation_source()?;
        let mut carvers = None;
        for (i, entry) in entries.iter().enumerate() {
            let (name, mut row) = if tile {
                (entry, [0; 14])
            } else {
                keys(entry, &["biome", "parameters"])?;
                (
                    &entry["biome"],
                    parameters(&entry["parameters"])
                        .map_err(|e| format!("biomes[{i}].parameters: {e}"))?,
                )
            };
            let name = name
                .as_str()
                .filter(|n| {
                    n.len() <= 255 && n.split_once(':').is_some_and(|(ns, _)| !ns.contains('/'))
                })
                .ok_or_else(|| format!("biomes[{i}]: expected full biome id"))?;
            let path = resource_path("worldgen/biome", name);
            let stock = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
                .unwrap()
                .id_of(name)
                .is_some();
            let value = match files.read(&path) {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
                Err(_) if stock => base.json(&path).map_err(|e| e.to_string())?,
                Err(_) => return Err(format!("biomes[{i}]: unknown biome {name}")),
            };
            if carvers.get_or_insert_with(|| value["carvers"].clone()) != &value["carvers"] {
                return Err(format!("biomes[{i}]: {name} has a different carver list"));
            }
            if !tile
                && let Some(j) = rows.iter().position(|other| {
                    (0..6).all(|axis| {
                        let k = axis * 2;
                        (row[k] == other[k] && row[k + 1] == other[k + 1])
                            || (row[k] < other[k + 1] && other[k] < row[k + 1])
                    })
                })
            {
                return Err(format!("biomes[{i}].parameters: overlap with biomes[{j}]"));
            }
            row[13] = i as i16;
            rows.push(row);
            names.push(name.to_owned());
        }
        Ok(Some(Self {
            names,
            rows,
            scale,
            search: OnceLock::new(),
        }))
    }

    pub(super) fn only(&self) -> Option<&str> {
        (self.names.len() == 1).then(|| self.names[0].as_str())
    }

    pub(in crate::world) fn apply(&'static self, g: &mut glowberry_terrain::Generator) {
        let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let ids = self
            .names
            .iter()
            .map(|name| registry.id_of(name).unwrap() as u16)
            .collect::<Vec<_>>();
        let search = self.search.get_or_init(|| BiomeSearch::pack(&self.rows));
        g.use_biomes(&ids, search, self.scale);
    }
}

fn parameters(v: &Value) -> Result<[i16; 14], String> {
    let fields = [
        "temperature",
        "humidity",
        "continentalness",
        "erosion",
        "depth",
        "weirdness",
        "offset",
    ];
    keys(v, &fields)?;
    let mut row = [0; 14];
    for (i, field) in fields.into_iter().enumerate() {
        let number = |value: &Value| {
            value
                .as_f64()
                .filter(|n| {
                    if field == "offset" {
                        (0.0..=1.).contains(n)
                    } else {
                        (-2.0..=2.).contains(n)
                    }
                })
                .ok_or_else(|| format!("{field}: invalid parameter"))
        };
        let (lo, hi) = match v[field].as_array().map(Vec::as_slice) {
            Some([a, b]) if i < 6 => (number(a)?, number(b)?),
            _ => {
                let n = number(&v[field])?;
                (n, n)
            }
        };
        if lo > hi {
            return Err(format!("{field}: reversed range"));
        }
        row[2 * i] = quantise(lo as f32) as i16;
        if i < 6 {
            row[2 * i + 1] = quantise(hi as f32) as i16
        }
    }
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // WorldDiffProbe with PROBE_PACK_BIOMES, seed 42.
    #[test]
    fn negative_tiles_and_climate_ties() {
        let files = MemorySource::new([]);
        let names = ["minecraft:plains", "minecraft:desert", "minecraft:forest"];
        let mut g = glowberry_terrain::Generator::new(42);
        for (scale, expected) in [
            (0, [1, 2, 1, 2, 2, 0, 1, 1]),
            (16, [1, 2, 2, 2, 2, 0, 0, 1]),
        ] {
            let spec = json!({"biome_source":{"type":"minecraft:checkerboard","biomes":names,"scale":scale}});
            let list = Box::leak(Box::new(List::parse(&spec, &files).unwrap().unwrap()));
            list.apply(&mut g);
            let ids = g.possible_biomes();
            for (x, index) in [-262145, -262144, -5, -4, -1, 0, 4, 262144]
                .into_iter()
                .zip(expected)
            {
                assert_eq!(g.biome_at_quart(x, 0, 0), ids[index]);
            }
        }
        let entries=names.into_iter().zip([-0.5,0.,0.5]).map(|(biome,depth)| json!({"biome":biome,"parameters":{"temperature":0,"humidity":0,"continentalness":0,"erosion":0,"depth":depth,"weirdness":0,"offset":0}})).collect::<Vec<_>>();
        let mut spec = json!({"biome_source":{"type":"minecraft:multi_noise","biomes":entries}});
        let list = Box::leak(Box::new(List::parse(&spec, &files).unwrap().unwrap()));
        let search = BiomeSearch::pack(&list.rows);
        let mut last = None;
        for (depth, expected) in [(-2500, 1), (5000, 2), (2500, 2), (0, 1), (-2500, 1)] {
            assert_eq!(
                search.biome_index(&[0, 0, 0, 0, depth, 0], &mut last),
                expected
            )
        }
        spec["biome_source"]["biomes"][0]["parameters"]["depth"] = json!(0);
        assert!(
            List::parse(&spec, &files)
                .err()
                .unwrap()
                .contains("overlap")
        );
    }

    #[test]
    fn climate_intervals_and_source_limits() {
        let mut p = json!({"temperature":[-1.0,0.25],"humidity":0,"continentalness":0,"erosion":0,"depth":0,"weirdness":0,"offset":0.5});
        let row = parameters(&p).unwrap();
        assert_eq!((row[0], row[1], row[12]), (-10000, 2500, 5000));
        for bad in [json!([1, 0]), json!(-3.3), json!([0, 0, 0])] {
            p["temperature"] = bad;
            assert!(parameters(&p).unwrap_err().contains("temperature"));
        }
        let files = MemorySource::new([]);
        for (biomes, field) in [
            (json!([]), "biomes"),
            (json!(vec!["minecraft:plains"; 65]), "biomes"),
            (json!(["bad:unknown"]), "unknown biome"),
            (
                json!(["minecraft:plains", "minecraft:nether_wastes"]),
                "carver list",
            ),
        ] {
            let spec = json!({"biome_source":{"type":"minecraft:checkerboard","biomes":biomes}});
            let error = List::parse(&spec, &files).err().unwrap();
            assert!(error.contains(field), "{error}");
        }
    }
}
