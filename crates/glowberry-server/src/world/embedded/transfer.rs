//! Trusted messages between instances of the same build. Move the packed
//! palettes verbatim. Disk NBT would compact them and reorder shape updates.
//! The scheduler keeps the fields decoration cannot touch, including noise
//! biomes, unknown section data and the original saved status.

use super::super::{
    chunk::{GenerationData, Heightmap},
    scheduled::ChunkTicks,
};
use super::*;
use crate::block_entity::{self, LocalPos};
use bytes::{Buf, BufMut};

pub(super) fn put_pos(out: &mut Vec<u8>, pos: ChunkPos) {
    out.put_i32(pos.x);
    out.put_i32(pos.z);
}

pub(super) fn pos(input: &mut &[u8]) -> Option<ChunkPos> {
    Some(ChunkPos {
        x: input.try_get_i32().ok()?,
        z: input.try_get_i32().ok()?,
    })
}

pub(super) fn write(out: &mut Vec<u8>, at: ChunkPos, chunk: &mut Chunk, terrain: bool) {
    for section in std::mem::take(&mut chunk.sections) {
        section.write_job(out, true);
    }
    for map in &chunk.heightmaps {
        for &word in &map.0 {
            out.put_u64(word);
        }
    }
    let proto = chunk.generation.as_mut().expect("generating chunk");
    for map in &proto.heightmaps {
        for &word in &map.0 {
            out.put_u64(word);
        }
    }
    out.put_u32(proto.post_processing.len() as u32);
    for p in std::mem::take(&mut proto.post_processing) {
        out.put_u32(((p.y() - chunk::MIN_Y) as u32) << 8 | (p.z() as u32) << 4 | p.x() as u32);
    }
    if terrain {
        out.put_u8(proto.noise_biomes.is_some() as u8);
        if let Some(cells) = &proto.noise_biomes {
            for &id in cells.iter().flatten() {
                out.put_u16(id);
            }
        }
    }
    let mut extra = chunk
        .retained
        .as_mut()
        .map(|r| std::mem::take(&mut r.extra));
    if !chunk.block_entities.is_empty() {
        block_entity::save_into_extra(at, &chunk.block_entities, 0, extra.get_or_insert_default());
        chunk.block_entities = Vec::new();
    }
    if let Some(ticks) = chunk.ticks.take() {
        ChunkTicks::save(Some(&ticks), at, 0, extra.get_or_insert_default());
    }
    out.put_u8(extra.is_some() as u8);
    if let Some(extra) = extra {
        glowberry_nbt::write_disk_buf(out, "", &Tag::compound(extra)).unwrap();
    }
}

fn read_heightmaps<const N: usize>(input: &mut &[u8]) -> Option<[Heightmap; N]> {
    let mut maps = std::array::from_fn(|_| Heightmap([0; chunk::HEIGHTMAP_WORDS]));
    for map in &mut maps {
        for word in &mut map.0 {
            *word = input.try_get_u64().ok()?;
        }
    }
    Some(maps)
}

pub(super) struct DecodedChunk {
    sections: Box<[chunk::Section]>,
    chunk_heightmaps: [Heightmap; 4],
    heightmaps: [Heightmap; 2],
    post_processing: Vec<LocalPos>,
    noise_biomes: Option<Box<[[u16; 64]]>>,
    extra: Option<Compound>,
}

impl DecodedChunk {
    pub(super) fn commit(self, at: ChunkPos, chunk: &mut Chunk, terrain: bool) {
        chunk.sections = self.sections;
        chunk.heightmaps = self.chunk_heightmaps;
        let previous = chunk.generation.take();
        let (noise_biomes, edge_support) = match previous {
            Some(g) if !terrain => (g.noise_biomes, g.edge_support),
            _ => (self.noise_biomes, Vec::new()),
        };
        chunk.generation = Some(Box::new(GenerationData {
            max_ocean_floor: self.heightmaps[1].max_height(),
            heightmaps: self.heightmaps,
            post_processing: self.post_processing,
            edge_support,
            noise_biomes,
            population_light: None,
        }));
        // Replace any fields owned by the worker, including when the new payload is empty.
        chunk.block_entities.clear();
        chunk.ticks = None;
        if let Some(retained) = &mut chunk.retained {
            retained.extra = Default::default();
        }
        if let Some(mut extra) = self.extra {
            block_entity::load_from_extra(&mut extra, &mut chunk.block_entities);
            chunk.ticks = ChunkTicks::load(at, &mut extra);
            if chunk.retained.is_some() || !extra.is_empty() {
                storage::retained_mut(chunk).extra = extra;
            }
        }
    }
}

pub(super) fn decode(
    input: &mut &[u8],
    height: Height,
    terrain: bool,
    validate: bool,
) -> Option<DecodedChunk> {
    let mut sections = Vec::with_capacity(height.sections);
    for _ in 0..height.sections {
        sections.push(chunk::Section::read_job(input, true, validate)?);
    }
    let chunk_heightmaps = read_heightmaps::<4>(input)?;
    let heightmaps = read_heightmaps::<2>(input)?;
    let post_len = input.try_get_u32().ok()? as usize;
    if input.len() / 4 < post_len {
        return None;
    }
    let max_index = (chunk::HEIGHT as u32) << 8;
    let mut post_processing = Vec::with_capacity(post_len);
    for _ in 0..post_len {
        let index = input.try_get_u32().ok()?;
        if index >= max_index {
            return None;
        }
        post_processing.push(LocalPos::from_index(index));
    }
    let noise_biomes = if terrain {
        match input.try_get_u8().ok()? {
            0 => None,
            1 => {
                let biome_count = <u16 as palette::Entry>::id_count();
                if input.len() < height.sections * 64 * 2 {
                    return None;
                }
                let mut cells = Vec::with_capacity(height.sections);
                for _ in 0..height.sections {
                    let mut section = [0u16; 64];
                    for id in &mut section {
                        let raw = input.try_get_u16().ok()?;
                        if usize::from(raw) >= biome_count {
                            return None;
                        }
                        *id = raw;
                    }
                    cells.push(section);
                }
                Some(cells.into_boxed_slice())
            }
            _ => return None,
        }
    } else {
        None
    };
    let extra = match input.try_get_u8().ok()? {
        0 => None,
        1 => Some(glowberry_nbt::read_disk_compound_slice(input, Limits::unlimited()).ok()?),
        _ => return None,
    };
    Some(DecodedChunk {
        sections: sections.into_boxed_slice(),
        chunk_heightmaps,
        heightmaps,
        post_processing,
        noise_biomes,
        extra,
    })
}
