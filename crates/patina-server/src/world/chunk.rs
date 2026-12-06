//! A 16 block wide column of sections, plus its heightmaps and light.

use bytes::{BufMut, BytesMut};
use patina_data::{BlockState, block, packets::play::clientbound};
use patina_protocol::{Clientbound, WriteExt};

use super::palette::{Blocks, section_index};

/// Overworld height. Other dimensions come with the dimension type registry.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;
/// Light also covers one section below and one above the world.
const LIGHT_SECTIONS: usize = SECTIONS + 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub fn containing(x: f64, z: f64) -> Self {
        Self {
            x: (x.floor() as i32) >> 4,
            z: (z.floor() as i32) >> 4,
        }
    }
}

pub struct Section {
    pub blocks: Blocks,
    /// One biome per section for now; mixed biomes arrive with real worldgen.
    pub biome: u16,
    non_air: u16,
}

    Uniform(u8),
    /// Two 4 bit values per byte, low nibble first, in section index order.
    Nibbles(Box<[u8; 2048]>),
}

    #[cfg(test)]
    fn get(&self, index: usize) -> u8 {
        match self {
        }
    }

    fn set(&mut self, index: usize, level: u8) {
            if *current == level {
                return;
            }
        }
            unreachable!()
        };
        let shift = (index & 1) * 4;
        let byte = &mut nibbles[index >> 1];
        *byte = (*byte & !(0xF << shift)) | (level << shift);
    }
}

/// Heightmaps the client needs, in the order of their vanilla type ids.
const CLIENT_HEIGHTMAPS: [i32; 3] = [
    1, // WORLD_SURFACE
    4, // MOTION_BLOCKING
    5, // MOTION_BLOCKING_NO_LEAVES
];
const HEIGHT_BITS: u32 = (HEIGHT + 1).ilog2() + 1;
const HEIGHTS_PER_WORD: usize = 64 / HEIGHT_BITS as usize;
const HEIGHTMAP_WORDS: usize = 256usize.div_ceil(HEIGHTS_PER_WORD);

/// For each column, one above the highest matching block, counted from
/// `MIN_Y`. Packed the way the client expects it.
#[derive(Clone)]
struct Heightmap([u64; HEIGHTMAP_WORDS]);

impl Heightmap {
    fn set(&mut self, x: usize, z: usize, height: u16) {
        let i = z * 16 + x;
        let shift = (i % HEIGHTS_PER_WORD) as u32 * HEIGHT_BITS;
        let word = &mut self.0[i / HEIGHTS_PER_WORD];
        *word = (*word & !(((1 << HEIGHT_BITS) - 1) << shift)) | (u64::from(height) << shift);
    }

    fn get(&self, x: usize, z: usize) -> u16 {
        let i = z * 16 + x;
        let shift = (i % HEIGHTS_PER_WORD) as u32 * HEIGHT_BITS;
        ((self.0[i / HEIGHTS_PER_WORD] >> shift) & ((1 << HEIGHT_BITS) - 1)) as u16
    }
}

pub struct Chunk {
    sections: Box<[Section]>,
    /// All three client heightmaps agree until there are leaves and fluids,
    /// so one is kept for now and sent under each id.
    surface: Heightmap,
}

fn is_air(state: BlockState) -> bool {
    state == block::AIR || state == block::CAVE_AIR || state == block::VOID_AIR
}

impl Chunk {
    pub fn empty() -> Self {
        let section = || Section {
            blocks: Blocks::Uniform(BlockState::AIR),
            biome: 0,
            non_air: 0,
        };
        Self {
            sections: (0..SECTIONS).map(|_| section()).collect(),
            surface: Heightmap([0; HEIGHTMAP_WORDS]),
            sky_light: (0..LIGHT_SECTIONS)
                .collect(),
            block_light: (0..LIGHT_SECTIONS)
                .collect(),
        }
    }

    /// Sets the biome of every section.
    pub fn fill_biome(&mut self, biome: u16) {
        self.sections.iter_mut().for_each(|s| s.biome = biome);
    }

    /// Sets a block from chunk-local x and z (0 to 15) and a world y.
    pub fn set_block(&mut self, x: usize, y: i32, z: usize, state: BlockState) -> BlockState {
        let local_y = (y - MIN_Y) as usize;
        let section = &mut self.sections[local_y >> 4];
        let old = section.blocks.set(section_index(x, local_y & 15, z), state);
        section.non_air = section.non_air + u16::from(!is_air(state)) - u16::from(!is_air(old));
        old
    }

    pub fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        let local_y = (y - MIN_Y) as usize;
        self.sections[local_y >> 4]
            .blocks
            .get(section_index(x, local_y & 15, z))
    }

    /// Rebuilds the heightmap and sky light from the blocks.
    ///
    /// Sky light here is the simple form: full above the surface, dark below,
    /// with no sideways spread. That is exact for flat worlds and a stand-in
    /// until the real light engine lands.
    pub fn relight(&mut self) {
        for x in 0..16 {
            for z in 0..16 {
                let top = (MIN_Y..MIN_Y + HEIGHT)
                    .rev()
                    .find(|&y| !is_air(self.block(x, y, z)));
                self.surface
                    .set(x, z, top.map_or(0, |y| (y + 1 - MIN_Y) as u16));
            }
        }
        let heights = (0..256).map(|i| self.surface.get(i % 16, i / 16));
        let (lowest, highest) = heights.fold((u16::MAX, 0), |(lo, hi), h| (lo.min(h), hi.max(h)));
        for (light_index, layer) in self.sky_light.iter_mut().enumerate() {
            // Light section 0 is the one below the world. Heights count from MIN_Y.
            let bottom = (light_index as i32 - 1) * 16;
            *layer = if bottom >= i32::from(highest) {
            } else if bottom + 16 <= i32::from(lowest) {
            } else {
                for y in 0..16 {
                    for z in 0..16 {
                        for x in 0..16 {
                            if bottom + y as i32 >= i32::from(self.surface.get(x, z)) {
                                layer.set(section_index(x, y, z), 15);
                            }
                        }
                    }
                }
                layer
            };
        }
    }
}

/// `level_chunk_with_light`, encoded straight from the chunk.
pub struct ChunkPacket<'a> {
    pub pos: ChunkPos,
    pub chunk: &'a Chunk,
}

impl Clientbound for ChunkPacket<'_> {
    const ID: i32 = clientbound::LEVEL_CHUNK_WITH_LIGHT;

    fn write(&self, out: &mut BytesMut) {
        let chunk = self.chunk;
        out.put_i32(self.pos.x);
        out.put_i32(self.pos.z);

        out.put_varint(CLIENT_HEIGHTMAPS.len() as i32);
        for kind in CLIENT_HEIGHTMAPS {
            out.put_varint(kind);
            out.put_varint(HEIGHTMAP_WORDS as i32);
            chunk.surface.0.iter().for_each(|&w| out.put_u64(w));
        }

        let mut sections = BytesMut::new();
        for section in &chunk.sections {
            sections.put_u16(section.non_air);
            sections.put_u16(0); // fluid count, tracked once fluids exist
            section.blocks.write(&mut sections);
            sections.put_u8(0); // biomes: a single value
            sections.put_varint(i32::from(section.biome));
        }
        out.put_varint(sections.len() as i32);
        out.put_slice(&sections);

        out.put_varint(0); // block entities

        write_light(out, &chunk.sky_light, &chunk.block_light);
    }
}

/// Light masks, then the non-empty layers. A layer of all zeroes goes in the
/// empty mask instead of being sent.
        let (mut present, mut empty) = (0u64, 0u64);
        for (i, layer) in layers.iter().enumerate() {
            match layer {
                _ => present |= 1 << i,
            }
        }
        (present, empty)
    };
    let (sky_present, sky_empty) = masks(sky);
    let (block_present, block_empty) = masks(block);
    out.put_bitset(&[sky_present]);
    out.put_bitset(&[block_present]);
    out.put_bitset(&[sky_empty]);
    out.put_bitset(&[block_empty]);
    for layers in [sky, block] {
        let present: Vec<_> = layers
            .iter()
            .collect();
        out.put_varint(present.len() as i32);
        for layer in present {
            out.put_varint(2048);
            match layer {
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heightmap_packing_matches_vanilla_width() {
        // 385 possible heights need 9 bits, 7 to a word, 37 words.
        assert_eq!((HEIGHT_BITS, HEIGHTS_PER_WORD, HEIGHTMAP_WORDS), (9, 7, 37));
        let mut map = Heightmap([0; HEIGHTMAP_WORDS]);
        map.set(15, 15, 384);
        map.set(3, 0, 4);
        assert_eq!((map.get(15, 15), map.get(3, 0), map.get(4, 0)), (384, 4, 0));
    }

    #[test]
    fn relight_splits_sky_at_the_surface() {
        let mut chunk = Chunk::empty();
        for x in 0..16 {
            for z in 0..16 {
                chunk.set_block(x, MIN_Y, z, block::BEDROCK);
            }
        }
        chunk.relight();
        assert_eq!(chunk.surface.get(0, 0), 1);
        // Below the world is dark, the bedrock section is mixed, the rest is sky.
        assert_eq!(chunk.sky_light[1].get(section_index(0, 0, 0)), 0);
        assert_eq!(chunk.sky_light[1].get(section_index(0, 1, 0)), 15);
        assert_eq!(chunk.sections[0].non_air, 256);
    }
}
