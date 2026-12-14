//! Fingerprint the requested full chunks in the benchmark's own region files.
//! Both schedules read the same fields, but only the ordered pass can
//! compare digests that depend on overlapping decoration writes.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    thread,
};

use glowberry_anvil::{ChunkData, Compression, EntityChunk, RegionStorage};
use glowberry_nbt::{Compound, Tag};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Dimension, Square, bench, storage};
use crate::world::chunk::{HEIGHTMAP_WORDS, HEIGHTMAPS};

// Decoration settles some starts (an ocean ruin's height, a pyramid's
// roll), and whichever touching chunk decorates first wins, so the
// measured world only checks what scheduling can't change.
const INVARIANTS: [&str; 2] = ["biomes", "references"];

pub(super) enum Gate {
    Report,
    Record(PathBuf),
    Check(Value),
}

impl Gate {
    pub(super) fn parse(
        flag: &str,
        args: &mut impl Iterator<Item = String>,
    ) -> Result<Self, String> {
        if flag == "--fingerprint" {
            return Ok(Self::Report);
        }
        let path = PathBuf::from(args.next().ok_or_else(|| format!("{flag} needs a file"))?);
        if flag == "--record-reference" {
            if path.symlink_metadata().is_ok() {
                return Err(format!("reference {} already exists", path.display()));
            }
            return Ok(Self::Record(path));
        }
        let bytes = fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        let expected: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        Ok(Self::Check(expected))
    }

    pub(super) fn validate(&self, workload: &Value) -> Result<(), String> {
        if let Self::Check(reference) = self
            && reference["workload"] != *workload
        {
            return Err(format!(
                "reference workload mismatch: expected {}, got {workload}",
                reference["workload"]
            ));
        }
        Ok(())
    }

    pub(super) fn compare(
        &self,
        workload: &Value,
        saved: Result<Value, String>,
        ordered: Result<Value, String>,
    ) -> (Value, Result<(), String>) {
        let mut result = json!({});
        let mut errors = Vec::new();
        for (pass, hashes) in [("saved", saved), ("ordered", ordered)] {
            let mut hashes = match hashes {
                Ok(hashes) => hashes,
                Err(error) => {
                    errors.push(format!("{pass}: {error}"));
                    continue;
                }
            };
            if pass == "saved" {
                hashes
                    .as_object_mut()
                    .expect("digest map")
                    .retain(|key, _| INVARIANTS.contains(&key.as_str()));
            }
            if let Self::Check(reference) = self
                && reference[pass] != hashes
            {
                let changed = changed_fields(&hashes, &reference[pass]);
                errors.push(format!(
                    "{pass}: pregeneration fingerprint mismatch against {} in {changed}",
                    reference["commit"]
                ));
            }
            result[pass] = hashes;
        }
        // Do not record a disagreement between the two worlds as a baseline.
        if errors.is_empty() {
            for name in INVARIANTS {
                if result["saved"][name] != result["ordered"][name] {
                    errors.push(format!("saved and ordered disagree on {name}"));
                }
            }
        }
        let check = if !errors.is_empty() {
            Err(errors.join("; "))
        } else if let Self::Record(path) = self {
            Self::record(path, workload, &result)
        } else {
            Ok(())
        };
        (result, check)
    }

    fn record(path: &Path, workload: &Value, result: &Value) -> Result<(), String> {
        let file =
            fs::File::create_new(path).map_err(|e| format!("creating {}: {e}", path.display()))?;
        serde_json::to_writer_pretty(
            file,
            &json!({
                "commit": option_env!("GLOWBERRY_REVISION"),
                "workload": workload,
                "saved": result["saved"],
                "ordered": result["ordered"],
            }),
        )
        .map_err(|e| e.to_string())
    }
}

fn changed_fields(actual: &Value, expected: &Value) -> String {
    let keys: BTreeSet<_> = [actual, expected]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|obj| obj.keys().map(String::as_str))
        .collect();
    keys.into_iter()
        .filter(|name| actual.get(*name) != expected.get(*name))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Square {
    fn tiles(self) -> impl Iterator<Item = Self> {
        const SIDE: i32 = 16;
        (self.min_z..self.max_z)
            .step_by(SIDE as usize)
            .flat_map(move |z| {
                (self.min_x..self.max_x)
                    .step_by(SIDE as usize)
                    .map(move |x| Self {
                        dimension: self.dimension,
                        min_x: x,
                        min_z: z,
                        max_x: self.max_x.min(x + SIDE),
                        max_z: self.max_z.min(z + SIDE),
                    })
            })
    }

    fn fingerprint(self, path: &Path) -> Result<Hashes, String> {
        let folder = self.dimension.folder(path);
        let mut entities = RegionStorage::new(folder.join("entities"), Compression::default(), 4);
        let mut saved = Hashes::default();
        self.verify(path, |data| {
            let bytes = entities
                .read(data.x, data.z)
                .map_err(|e| format!("reading entities at ({}, {}): {e}", data.x, data.z))?;
            let mobs = bytes
                .as_deref()
                .map(EntityChunk::from_bytes)
                .transpose()
                .map_err(|e| e.to_string())?;
            saved.chunk(data, mobs, self.dimension)
        })?;
        Ok(saved)
    }
}

pub(super) fn verify(
    path: &Path,
    threads: usize,
    squares: impl Iterator<Item = Square>,
) -> Result<Value, String> {
    let tiles: Vec<_> = squares.flat_map(Square::tiles).collect();
    let mut totals = BTreeMap::<_, Sha256>::new();
    thread::scope(|scope| {
        let jobs: Vec<_> = tiles
            .chunks(tiles.len().div_ceil(threads))
            .map(|batch| {
                scope.spawn(move || {
                    batch
                        .iter()
                        .map(|tile| tile.fingerprint(path))
                        .collect::<Result<Vec<_>, _>>()
                })
            })
            .collect();
        // Preserve coordinate order even when a later tile finishes first.
        for job in jobs {
            for tile in job.join().map_err(|_| "fingerprint worker panicked")?? {
                for (name, hash) in tile.fields() {
                    totals.entry(name).or_default().update(hash.finalize());
                }
            }
        }
        Ok::<_, String>(())
    })?;
    let mut saved = json!({});
    for (name, hash) in totals {
        saved[name] = bench::hex(&hash.finalize()).into();
    }
    Ok(saved)
}

#[derive(Default)]
struct Hashes {
    blocks: Sha256,
    biomes: Sha256,
    block_entities: Sha256,
    heightmaps: Sha256,
    light: Sha256,
    entities: Sha256,
    starts: Sha256,
    references: Sha256,
    block_ticks: Sha256,
    fluid_ticks: Sha256,
}

impl Hashes {
    fn chunk(
        &mut self,
        mut data: ChunkData,
        mobs: Option<EntityChunk>,
        dimension: Dimension,
    ) -> Result<(), String> {
        for hash in [
            &mut self.blocks,
            &mut self.biomes,
            &mut self.block_entities,
            &mut self.heightmaps,
            &mut self.light,
            &mut self.entities,
            &mut self.starts,
            &mut self.references,
            &mut self.block_ticks,
            &mut self.fluid_ticks,
        ] {
            hash.update(data.x.to_le_bytes());
            hash.update(data.z.to_le_bytes());
        }
        self.light.update([u8::from(data.light_on)]);
        data.sections.sort_by_key(|s| s.y);
        let mut sections = 0;
        for section in data.sections {
            self.light.update(section.y.to_le_bytes());
            for layer in [section.sky_light, section.block_light] {
                self.light.update([u8::from(layer.is_some())]);
                if let Some(layer) = layer {
                    self.light.update(&layer[..]);
                }
            }
            if section.block_states.is_none() && section.biomes.is_none() {
                continue;
            }
            if i32::from(section.y) != (dimension.height().min_y >> 4) + sections
                || section.block_states.is_none()
                || section.biomes.is_none()
            {
                return Err(format!(
                    "missing section data at ({}, {}, {})",
                    data.x, section.y, data.z
                ));
            }
            sections += 1;
            let section = storage::load_section(section.block_states, section.biomes)?;
            // Hash values, independent of palette order, width and padding.
            let mut buffer = [0; 8192];
            for (index, bytes) in buffer.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                *bytes = section.blocks.get(index).0.to_le_bytes();
            }
            self.blocks.update(&buffer[..]);
            for (index, bytes) in buffer.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                *bytes = section.biomes.get(index).to_le_bytes();
            }
            self.biomes.update(&buffer[..]);
        }
        if sections as usize != dimension.height().sections {
            return Err(format!("incomplete sections at ({}, {})", data.x, data.z));
        }
        for (name, _) in HEIGHTMAPS {
            let (_, words) = data
                .heightmaps
                .iter()
                .find(|(key, words)| &**key == name && words.len() == HEIGHTMAP_WORDS)
                .ok_or_else(|| format!("missing {name} at ({}, {})", data.x, data.z))?;
            for word in words {
                self.heightmaps.update(word.to_le_bytes());
            }
        }
        let structures = data
            .extra
            .compound_mut("structures")
            .ok_or("missing structures")?;
        bench::hash_compound(
            &mut self.starts,
            structures.compound("starts").ok_or("missing starts")?,
        );
        let references = structures
            .compound_mut("References")
            .ok_or("missing References")?;
        for (_, tag) in references.iter_mut() {
            let Tag::LongArray(positions) = tag else {
                return Err("invalid structure references".into());
            };
            positions.sort_unstable();
        }
        bench::hash_compound(&mut self.references, references);

        for (name, hash) in [
            ("block_ticks", &mut self.block_ticks),
            ("fluid_ticks", &mut self.fluid_ticks),
        ] {
            let ticks = data
                .extra
                .list(name)
                .ok_or_else(|| format!("missing {name}"))?;
            hash.update((ticks.len() as u32).to_le_bytes());
            for tick in ticks {
                // List position breaks ties between ticks with equal delay and priority.
                bench::hash_compound(hash, tick.as_compound().ok_or("invalid scheduled tick")?);
            }
        }

        let mut blocks = Vec::new();
        for tag in data
            .extra
            .list("block_entities")
            .ok_or("missing block entities")?
        {
            blocks.push(digest(tag.as_compound().ok_or("invalid block entity")?));
        }
        sorted(&mut self.block_entities, blocks);

        let mut entities = Vec::new();
        if let Some(chunk) = mobs {
            if chunk.position != [data.x, data.z] || chunk.data_version != data.data_version {
                return Err(format!("invalid entity chunk at ({}, {})", data.x, data.z));
            }
            for mut entity in chunk.entities {
                normalise_entity(&mut entity)?;
                entities.push(digest(&entity));
            }
        }
        sorted(&mut self.entities, entities);
        Ok(())
    }

    fn fields(self) -> [(&'static str, Sha256); 10] {
        [
            ("blocks", self.blocks),
            ("biomes", self.biomes),
            ("block_entities", self.block_entities),
            ("heightmaps", self.heightmaps),
            ("light", self.light),
            ("entities", self.entities),
            ("starts", self.starts),
            ("references", self.references),
            ("block_ticks", self.block_ticks),
            ("fluid_ticks", self.fluid_ticks),
        ]
    }
}

/// Keep structure and passenger data intact. Only animals populated during
/// generation get a follow bonus and traits seeded from a fresh UUID.
/// Template animals are persistent and carry fixed traits, so they count.
fn normalise_entity(entity: &mut Compound) -> Result<(), String> {
    let id = entity.str("id").ok_or("missing entity id")?;
    if !matches!(
        entity.list("Pos"),
        Some([Tag::Double(_), Tag::Double(_), Tag::Double(_)])
    ) {
        return Err(format!("invalid entity position for {id}"));
    }
    let populated = matches!(
        id,
        "minecraft:pig" | "minecraft:cow" | "minecraft:sheep" | "minecraft:chicken"
    ) && entity.bool("PersistenceRequired") != Some(true);
    entity.remove("UUID");
    if populated && remove_spawn_bonus(entity) {
        entity.remove("Age");
        entity.remove("sound_variant");
        match entity.str("id") {
            Some("minecraft:sheep") => {
                entity.remove("Color");
            }
            Some("minecraft:chicken") => {
                entity.remove("EggLayTime");
            }
            _ => {}
        }
    }
    if let Some(passengers) = entity.get_mut("Passengers") {
        let Tag::List(passengers) = passengers else {
            return Err("invalid Passengers".into());
        };
        for passenger in passengers.iter_mut() {
            normalise_entity(passenger.as_compound_mut().ok_or("invalid passenger")?)?;
        }
    }
    Ok(())
}

// The base, modifier identity and operation still have to match.
fn remove_spawn_bonus(entity: &mut Compound) -> bool {
    let Some(Tag::List(attributes)) = entity.get_mut("attributes") else {
        return false;
    };
    for attribute in attributes.iter_mut().filter_map(Tag::as_compound_mut) {
        if attribute.str("id") != Some("minecraft:follow_range") {
            continue;
        }
        let Some(Tag::List(modifiers)) = attribute.get_mut("modifiers") else {
            continue;
        };
        for modifier in modifiers.iter_mut().filter_map(Tag::as_compound_mut) {
            if modifier.str("id") == Some("minecraft:random_spawn_bonus") {
                modifier.remove("amount");
                return true;
            }
        }
    }
    false
}

fn digest(tag: &Compound) -> [u8; 32] {
    let mut hash = Sha256::new();
    bench::hash_compound(&mut hash, tag);
    hash.finalize().into()
}

fn sorted(hash: &mut Sha256, mut entries: Vec<[u8; 32]>) {
    entries.sort_unstable();
    hash.update((entries.len() as u32).to_le_bytes());
    for entry in entries {
        hash.update(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{Chunk, ChunkPos};
    use glowberry_data::block;

    #[test]
    fn mismatches_include_fields_only_in_the_reference() {
        let hashes = json!({"biomes":"a", "starts":"b", "references":"c"});
        let reference = Gate::Check(json!({
            "saved": {"biomes":"a", "unexpected":null},
            "ordered": hashes,
        }));
        let (_, check) = reference.compare(&Value::Null, Ok(hashes.clone()), Ok(hashes));
        let error = check.unwrap_err();
        assert!(
            error.contains("saved:") && error.ends_with("references, unexpected"),
            "{error}"
        );
    }

    #[test]
    fn passenger_and_loot_data_survive_uuid_normalisation() {
        let mob = |id: &str, uuid: i32| {
            Compound::new()
                .with("id", id)
                .with("UUID", Tag::int_array(vec![0, 0, 0, uuid]))
                .with("Pos", Tag::list(vec![Tag::Double(1.0); 3]))
        };
        let hash = |mut entity: Compound| {
            normalise_entity(&mut entity).unwrap();
            digest(&entity)
        };
        let mounted = |uuid: i32, gear: &str| {
            let rider = mob("minecraft:drowned", uuid + 1)
                .with("equipment", Compound::new().with("mainhand", gear));
            mob("minecraft:zombie_nautilus", uuid).with("Passengers", vec![Tag::compound(rider)])
        };
        let original = hash(mounted(1, "trident"));
        assert_eq!(original, hash(mounted(3, "trident")));
        assert_ne!(original, hash(mounted(1, "fishing_rod")));
        assert_ne!(original, hash(mob("minecraft:zombie_nautilus", 1)));
        let cart = mob("minecraft:chest_minecart", 1).with("LootTable", "mine");
        assert_ne!(hash(cart.clone()), hash(cart.with("LootTableSeed", 42_i64)));
    }

    #[test]
    fn individual_traits_vary_only_on_populated_animals() {
        let chicken = Compound::new()
            .with("id", "minecraft:chicken")
            .with("Pos", Tag::list(vec![Tag::Double(1.0); 3]))
            .with("variant", "minecraft:cold")
            .with("sound_variant", "minecraft:classic")
            .with("Age", 0)
            .with("EggLayTime", 6500);
        let mut other = chicken
            .clone()
            .with("sound_variant", "minecraft:picky")
            .with("Age", -24000)
            .with("EggLayTime", 11000);
        let mut chicken = chicken;
        normalise_entity(&mut chicken).unwrap();
        normalise_entity(&mut other).unwrap();
        assert_ne!(digest(&chicken), digest(&other));
        let populate = |mut entity: Compound, bonus| {
            entity.insert(
                "attributes",
                vec![crate::entity::saved::follow_entry(16.0, bonus)],
            );
            normalise_entity(&mut entity).unwrap();
            digest(&entity)
        };
        assert_eq!(populate(chicken.clone(), 0.1), populate(other.clone(), 0.2));
        assert_ne!(
            populate(chicken, 0.1),
            populate(other.with("variant", "minecraft:warm"), 0.1)
        );
    }

    #[test]
    fn check_the_saved_regions_and_fail_each_field_independently() {
        let root = std::env::temp_dir().join(format!("glowberry-gate-{}", uuid::Uuid::new_v4()));
        let folder = Dimension::Overworld.folder(&root);
        let square = Square {
            dimension: Dimension::Overworld,
            min_x: 0,
            min_z: 0,
            max_x: 1,
            max_z: 1,
        };
        let read = || verify(&root, 1, [square].into_iter());
        let write = |name: &str, bytes: &[u8]| {
            RegionStorage::new(folder.join(name), Compression::default(), 1)
                .write(0, 0, bytes)
                .unwrap();
        };
        let save = |data: &ChunkData| write("region", &data.clone().to_bytes().unwrap());
        let pos = ChunkPos { x: 0, z: 0 };
        let mut chunk = Chunk::empty();
        chunk.set_block(1, 64, 0, block::CHEST);
        let mut data = storage::save(pos, &chunk, 17);
        data.light_on = true;
        data.sections[0].block_light = Some(Box::new([1; 2048]));
        let list = |a, b| {
            Tag::list(vec![
                Tag::compound(Compound::new().with("x", a).with("t", 1)),
                Tag::compound(Compound::new().with("x", b).with("t", 2)),
            ])
        };
        for name in ["block_entities", "block_ticks", "fluid_ticks"] {
            data.extra.insert(name, list(1, 2));
        }
        let structures = data.extra.compound_mut("structures").unwrap();
        structures
            .compound_mut("starts")
            .unwrap()
            .insert("test", Compound::new().with("flag", true));
        structures
            .compound_mut("References")
            .unwrap()
            .insert("test", Tag::long_array(vec![1, 2]));
        save(&data);
        let entities = EntityChunk {
            data_version: data.data_version,
            position: [0, 0],
            entities: vec![
                Compound::new()
                    .with("id", "minecraft:pig")
                    .with("Pos", Tag::list(vec![Tag::Double(1.0); 3])),
            ],
            extra: Compound::new(),
        };
        write("entities", &entities.to_bytes().unwrap());
        let expected = read().unwrap();
        let reference = Gate::Record(root.join("reference.json"));
        reference
            .compare(&Value::Null, Ok(expected.clone()), Ok(expected.clone()))
            .1
            .unwrap();
        let path = root.join("reference.json").to_string_lossy().into_owned();
        let reference = Gate::parse("--check-reference", &mut [path].into_iter()).unwrap();
        let check = |name: &str| {
            let result = read().unwrap();
            let (_, checked) = reference.compare(&Value::Null, Ok(result.clone()), Ok(result));
            let error = checked.unwrap_err();
            assert!(
                error.contains("ordered:") && error.contains(name),
                "{error}"
            );
            assert_eq!(
                error.contains("saved:"),
                INVARIANTS.contains(&name),
                "{error}"
            );
        };

        // Equivalent encodings still match.
        data.last_update += 42;
        data.sections.reverse();
        data.heightmaps.reverse();
        if let Some(Tag::List(list)) = data.extra.get_mut("block_entities") {
            list.reverse();
        }
        data.extra
            .compound_mut("structures")
            .unwrap()
            .compound_mut("References")
            .unwrap()
            .insert("test", Tag::long_array(vec![2, 1]));
        save(&data);
        reference.compare(&Value::Null, read(), read()).1.unwrap();

        let change = |name: &str, mutate: fn(&mut ChunkData)| {
            let mut changed = data.clone();
            mutate(&mut changed);
            save(&changed);
            check(name);
        };
        change("blocks", |data| {
            let empty = storage::save(ChunkPos { x: 0, z: 0 }, &Chunk::empty(), 0);
            for (section, air) in data.sections.iter_mut().rev().zip(empty.sections) {
                section.block_states = air.block_states;
            }
        });
        change("biomes", |data| {
            let mut other = Chunk::empty();
            other.fill_biome(1);
            let other = storage::save(ChunkPos { x: 0, z: 0 }, &other, 0);
            data.sections[0].biomes = other.sections[0].biomes.clone();
        });
        change("light", |data| {
            data.sections.last_mut().unwrap().block_light = None
        });
        change("heightmaps", |data| data.heightmaps[0].1[0] ^= 1);
        change("block_entities", |data| {
            data.extra.insert("block_entities", Tag::list(vec![]));
        });
        change("starts", |data| {
            data.extra
                .compound_mut("structures")
                .unwrap()
                .insert("starts", Compound::new());
        });
        change("references", |data| {
            data.extra
                .compound_mut("structures")
                .unwrap()
                .insert("References", Compound::new());
        });
        change("fluid_ticks", |data| {
            data.extra.insert("fluid_ticks", Tag::list(vec![]));
        });
        change("block_ticks", |data| {
            if let Some(Tag::List(ticks)) = data.extra.get_mut("block_ticks") {
                ticks.reverse();
            }
        });
        save(&data);
        RegionStorage::new(folder.join("entities"), Compression::default(), 1)
            .clear(0, 0)
            .unwrap();
        check("entities");
        data.extra.insert("entities", Tag::list(vec![]));
        save(&data);
        assert!(read().unwrap_err().contains("protochunk"));
        data.extra.remove("entities");
        data.light_on = false;
        save(&data);
        assert!(read().is_err());
        data.light_on = true;
        data.sections[0].noise_biomes = data.sections[0].biomes.clone();
        save(&data);
        assert!(read().is_err());
        write("region", b"truncated");
        assert!(read().is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
