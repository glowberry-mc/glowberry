//! Fingerprint the requested full chunks in the benchmark's own region files.
//! Tiles partition the reads only. Nothing is generated during verification.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    thread,
};

use glowberry_anvil::{ChunkData, Compression, EntityChunk, RegionStorage};
use glowberry_nbt::{Compound, Tag};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Dimension, Square, bench, storage};
use crate::world::chunk::{HEIGHTMAP_WORDS, HEIGHTMAPS, MIN_Y, SECTIONS};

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

    pub(super) fn compare(&self, workload: &Value, result: &Value) -> Result<(), String> {
        let actual = &result["saved"];
        match self {
            Self::Report => Ok(()),
            Self::Record(path) => {
                let file = fs::File::create_new(path)
                    .map_err(|e| format!("creating {}: {e}", path.display()))?;
                serde_json::to_writer_pretty(
                    file,
                    &json!({
                        "commit": option_env!("GLOWBERRY_REVISION"),
                        "workload": workload,
                        "saved": actual,
                    }),
                )
                .map_err(|e| e.to_string())
            }
            Self::Check(reference) if reference["saved"] != *actual => {
                let fields = actual
                    .as_object()
                    .expect("saved digests")
                    .keys()
                    .filter(|name| actual[*name] != reference["saved"][*name])
                    .cloned()
                    .collect::<Vec<_>>();
                Err(format!(
                    "pregeneration fingerprint mismatch against {} in {}",
                    reference["commit"],
                    fields.join(", ")
                ))
            }
            Self::Check(_) => Ok(()),
        }
    }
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
                        min_x: x,
                        min_z: z,
                        max_x: self.max_x.min(x + SIDE),
                        max_z: self.max_z.min(z + SIDE),
                    })
            })
    }

    fn fingerprint(self, path: &Path) -> Result<Hashes, String> {
        let folder = Dimension::Overworld.folder(path);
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
            saved.chunk(data, mobs)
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
    Ok(json!({"saved": saved}))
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
    fn chunk(&mut self, mut data: ChunkData, mobs: Option<EntityChunk>) -> Result<(), String> {
        if !data.light_on || data.sections.iter().any(|s| s.noise_biomes.is_some()) {
            return Err(format!(
                "unfinished lighting or leftover noise_biomes at ({}, {})",
                data.x, data.z
            ));
        }
        if data.extra.contains("entities") {
            return Err(format!(
                "leftover protochunk entities at ({}, {})",
                data.x, data.z
            ));
        }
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
            if i32::from(section.y) != (MIN_Y >> 4) + sections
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
        if sections as usize != SECTIONS {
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
            for entity in chunk.entities {
                // UUIDs and the traits seeded from them are fresh on every run.
                let id = entity.str("id").ok_or("missing entity id")?;
                let Some([Tag::Double(x), Tag::Double(y), Tag::Double(z)]) = entity.list("Pos")
                else {
                    return Err(format!("invalid entity position for {id}"));
                };
                let mut hash = Sha256::new();
                hash.update(id.as_bytes());
                for axis in [x, y, z] {
                    hash.update(axis.to_le_bytes());
                }
                entities.push(hash.finalize().into());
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
    fn check_the_saved_regions_and_fail_each_field_independently() {
        let root = std::env::temp_dir().join(format!("glowberry-gate-{}", uuid::Uuid::new_v4()));
        let folder = Dimension::Overworld.folder(&root);
        let square = Square {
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
        let reference = Gate::Check(expected.clone());
        let check = |name: &str| {
            let result = read().unwrap();
            assert_ne!(result["saved"][name], expected["saved"][name], "{name}");
            assert!(reference.compare(&Value::Null, &result).is_err(), "{name}");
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
        reference.compare(&Value::Null, &read().unwrap()).unwrap();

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
