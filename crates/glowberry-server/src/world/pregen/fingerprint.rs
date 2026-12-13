//! Read every requested full chunk after shutdown. Decoration and shape
//! updates see their neighbours in arrival order. Also generate the same
//! coordinates in fixed, independent tiles to get a comparable reference.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

use glowberry_anvil::ChunkData;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{ChunkPos, Square, World, bench, generate_in_order, storage};
use crate::world::{
    chunk::{HEIGHTMAP_WORDS, HEIGHTMAPS, MIN_Y, SECTIONS},
    generation::Overworld,
};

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
            return Ok(Self::Record(path));
        }
        let bytes = fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        let expected: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        Ok(Self::Check(expected))
    }

    pub(super) fn compare(&self, result: &Value) -> Result<(), String> {
        let actual = &result["ordered"];
        match self {
            Self::Report => Ok(()),
            Self::Record(path) => {
                let file = fs::File::create_new(path)
                    .map_err(|e| format!("creating {}: {e}", path.display()))?;
                serde_json::to_writer_pretty(
                    file,
                    &json!({
                        "commit": option_env!("GLOWBERRY_REVISION"),
                        "ordered": actual,
                    }),
                )
                .map_err(|e| e.to_string())
            }
            Self::Check(reference) if reference["ordered"] != *actual => Err(format!(
                "pregeneration fingerprint mismatch against {}: expected {}, got {actual}",
                reference["commit"], reference["ordered"]
            )),
            Self::Check(_) => Ok(()),
        }
    }
}

impl Square {
    fn positions(self, margin: i32) -> impl Iterator<Item = ChunkPos> + Clone {
        (self.min_z - margin..self.max_z + margin).flat_map(move |z| {
            (self.min_x - margin..self.max_x + margin).map(move |x| ChunkPos { x, z })
        })
    }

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

    fn fingerprint(
        self,
        path: &Path,
        seed: i64,
        generator: &Arc<Overworld>,
    ) -> Result<(Hashes, Hashes), String> {
        let mut saved = Hashes::default();
        self.verify(path, |data| saved.chunk(data))?;

        let mut world = World::in_memory_overworld(generator.clone(), seed, true);
        generate_in_order(&mut world, self.positions(0), self.positions(1).collect())?;
        let mut ordered = Hashes::default();
        for pos in self.positions(0) {
            let chunk = world.chunks.get_mut(&pos).unwrap();
            storage::finish_generating(chunk);
            let bytes = storage::save(pos, chunk, 0)
                .to_bytes()
                .map_err(|e| e.to_string())?;
            ordered.chunk(storage::read_data(&bytes)?)?;
        }
        Ok((saved, ordered))
    }
}

pub(super) fn verify(
    path: &Path,
    seed: i64,
    threads: usize,
    squares: impl Iterator<Item = Square>,
) -> Result<Value, String> {
    let tiles: Vec<_> = squares.flat_map(Square::tiles).collect();
    let generator = Arc::new(Overworld::new(seed, true));
    // Fold tiles in coordinate order regardless of when a worker finishes.
    let mut saved = Hashes::default();
    let mut ordered = Hashes::default();
    thread::scope(|scope| {
        let jobs: Vec<_> = tiles
            .chunks(tiles.len().div_ceil(threads))
            .map(|batch| {
                let generator = &generator;
                scope.spawn(move || {
                    batch
                        .iter()
                        .map(|tile| tile.fingerprint(path, seed, generator))
                        .collect::<Result<Vec<_>, _>>()
                })
            })
            .collect();
        for job in jobs {
            for (disk, replay) in job.join().map_err(|_| "fingerprint worker panicked")?? {
                saved.extend(disk);
                ordered.extend(replay);
            }
        }
        Ok::<_, String>(())
    })?;
    let saved = saved.finish();
    let ordered = ordered.finish();
    if saved["biomes"] != ordered["biomes"] {
        return Err("saved biomes differ from fixed-order generation".into());
    }
    Ok(json!({"saved": saved, "ordered": ordered}))
}

#[derive(Default)]
struct Hashes {
    blocks: Sha256,
    biomes: Sha256,
    block_entities: Sha256,
    heightmaps: Sha256,
    light: Sha256,
}

impl Hashes {
    fn chunk(&mut self, mut data: ChunkData) -> Result<(), String> {
        for hash in [
            &mut self.blocks,
            &mut self.biomes,
            &mut self.block_entities,
            &mut self.heightmaps,
            &mut self.light,
        ] {
            hash.update(data.x.to_le_bytes());
            hash.update(data.z.to_le_bytes());
        }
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
        let mut entities = Vec::new();
        for tag in data
            .extra
            .list("block_entities")
            .ok_or("missing block entities")?
        {
            let mut hash = Sha256::new();
            bench::hash_compound(&mut hash, tag.as_compound().ok_or("invalid block entity")?);
            entities.push(hash.finalize());
        }
        entities.sort_unstable();
        self.block_entities
            .update((entities.len() as u32).to_le_bytes());
        for entity in entities {
            self.block_entities.update(entity);
        }
        Ok(())
    }

    fn extend(&mut self, part: Self) {
        self.blocks.update(part.blocks.finalize());
        self.biomes.update(part.biomes.finalize());
        self.block_entities.update(part.block_entities.finalize());
        self.heightmaps.update(part.heightmaps.finalize());
        self.light.update(part.light.finalize());
    }

    fn finish(self) -> Value {
        json!({
            "blocks": bench::hex(&self.blocks.finalize()),
            "biomes": bench::hex(&self.biomes.finalize()),
            "block_entities": bench::hex(&self.block_entities.finalize()),
            "heightmaps": bench::hex(&self.heightmaps.finalize()),
            "light": bench::hex(&self.light.finalize()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Chunk;
    use glowberry_data::block;
    use glowberry_nbt::{Compound, Tag};

    #[test]
    fn reference_ignores_save_time_and_order_but_detects_content_changes() {
        let pos = ChunkPos { x: 2, z: -1 };
        let mut chunk = Chunk::empty();
        chunk.set_block(1, 64, 0, block::CHEST);
        let mut data = storage::save(pos, &chunk, 17);
        let entities = |seed| {
            Tag::list(vec![
                Tag::compound(
                    Compound::new()
                        .with("x", 33)
                        .with("LootTableSeed", Tag::Long(seed)),
                ),
                Tag::compound(Compound::new().with("x", 34)),
            ])
        };
        data.extra.insert("block_entities", entities(123));
        let hash = |data| {
            let mut hashes = Hashes::default();
            hashes.chunk(data).unwrap();
            hashes.finish()
        };
        let expected = hash(data.clone());
        let reference = Gate::Check(json!({"ordered": expected}));
        data.last_update += 42;
        data.sections.reverse();
        data.heightmaps.reverse();
        if let Some(Tag::List(list)) = data.extra.get_mut("block_entities") {
            list.reverse();
        }
        reference
            .compare(&json!({"ordered": hash(data.clone())}))
            .unwrap();
        data.extra.insert("block_entities", entities(124));
        assert_ne!(
            hash(data.clone())["block_entities"],
            expected["block_entities"]
        );
        data.heightmaps[0].1[0] ^= 1;
        assert_ne!(hash(data)["heightmaps"], expected["heightmaps"]);
        chunk.set_block(2, 64, 0, block::STONE);
        chunk.fill_biome(1);
        let changed = hash(storage::save(pos, &chunk, 17));
        assert_ne!(changed["blocks"], expected["blocks"]);
        assert_ne!(changed["biomes"], expected["biomes"]);
        assert!(reference.compare(&json!({"ordered": changed})).is_err());
    }
}
