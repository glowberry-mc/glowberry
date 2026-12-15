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

pub(super) fn pos(input: &mut &[u8]) -> ChunkPos {
    ChunkPos {
        x: input.get_i32(),
        z: input.get_i32(),
    }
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

pub(super) fn read(input: &mut &[u8], at: ChunkPos, chunk: &mut Chunk, terrain: bool) {
    let height = chunk.light.height();
    if chunk.sections.is_empty() {
        chunk.sections = (0..height.sections)
            .map(|_| chunk::Section::read_job(input, true))
            .collect();
    } else {
        for section in &mut chunk.sections {
            *section = chunk::Section::read_job(input, true);
        }
    }
    let mut map = || Heightmap(std::array::from_fn(|_| input.get_u64()));
    chunk.heightmaps = std::array::from_fn(|_| map());
    let heightmaps = std::array::from_fn(|_| map());
    let post_processing = (0..input.get_u32())
        .map(|_| LocalPos::from_index(input.get_u32()))
        .collect();
    let noise_biomes = if terrain && input.get_u8() != 0 {
        Some(
            (0..height.sections)
                .map(|_| std::array::from_fn(|_| input.get_u16()))
                .collect(),
        )
    } else {
        chunk.generation.take().and_then(|g| g.noise_biomes)
    };
    chunk.generation = Some(Box::new(GenerationData {
        max_ocean_floor: heightmaps[1].max_height(),
        heightmaps,
        post_processing,
        noise_biomes,
    }));
    // A retry replaces the previous decode, including an empty payload.
    chunk.block_entities.clear();
    chunk.ticks = None;
    if let Some(retained) = &mut chunk.retained {
        retained.extra = Default::default();
    }
    if input.get_u8() != 0 {
        let mut extra =
            glowberry_nbt::read_disk_compound_slice(input, Limits::unlimited()).unwrap();
        block_entity::load_from_extra(&mut extra, &mut chunk.block_entities);
        chunk.ticks = ChunkTicks::load(at, &mut extra);
        if chunk.retained.is_some() || !extra.is_empty() {
            storage::retained_mut(chunk).extra = extra;
        }
    }
}
