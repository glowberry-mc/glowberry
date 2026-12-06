//! A 16 block wide column of sections, plus its heightmaps and light.

use bytes::{BufMut, BytesMut};
use patinamc_data::{BlockState, packets::play::clientbound};
use patinamc_protocol::{Clientbound, WriteExt};

use super::{
    palette::{Biomes, Blocks, section_index},
    storage::Retained,
};

/// Overworld height. Other dimensions come with the dimension type registry.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;
/// Light also covers one section below and one above the world.
pub const LIGHT_SECTIONS: usize = SECTIONS + 2;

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

#[derive(Clone)]
pub struct Section {
    pub blocks: Blocks,
    pub biomes: Biomes,
    non_air: u16,
    fluids: u16,
}

impl Section {
    pub fn new(blocks: Blocks, biomes: Biomes) -> Self {
        let mut section = Self {
            blocks,
            biomes,
            non_air: 0,
            fluids: 0,
        };
        section.blocks.count(|state, count| {
            let data = state.data();
            if !data.is_air() {
                section.non_air += count;
                if !data.fluid.is_empty() {
                    section.fluids += count;
                }
            }
        });
        section
    }
}

#[derive(Clone)]
    Uniform(u8),
    /// Two 4 bit values per byte, low nibble first, in section index order.
    Nibbles(Box<[u8; 2048]>),
}

    /// Collapses a stored layer to `Uniform` when every value is the same.
    pub fn from_nibbles(nibbles: Box<[u8; 2048]>) -> Self {
        let first = nibbles[0];
        if first >> 4 == first & 0xF && nibbles.iter().all(|&b| b == first) {
        } else {
        }
    }

    pub fn to_nibbles(&self) -> Box<[u8; 2048]> {
        match self {
        }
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

/// The heightmaps a full chunk keeps, in this order, with their vanilla
/// names and type ids.
pub const HEIGHTMAPS: [(&str, i32); 4] = [
    ("WORLD_SURFACE", 1),
    ("OCEAN_FLOOR", 3),
    ("MOTION_BLOCKING", 4),
    ("MOTION_BLOCKING_NO_LEAVES", 5),
];
/// Indices into [`HEIGHTMAPS`] of the ones the client needs.
const CLIENT_HEIGHTMAPS: [usize; 3] = [0, 2, 3];
const HEIGHT_BITS: u32 = (HEIGHT + 1).ilog2() + 1;
const HEIGHTS_PER_WORD: usize = 64 / HEIGHT_BITS as usize;
pub const HEIGHTMAP_WORDS: usize = 256usize.div_ceil(HEIGHTS_PER_WORD);

fn heightmap_matches(state: BlockState) -> [bool; 4] {
    let data = state.data();
    [
        data.is_world_surface(),
        data.is_ocean_floor(),
        data.is_motion_blocking(),
        data.is_motion_blocking_no_leaves(),
    ]
}

/// For each column, one above the highest matching block, counted from
/// `MIN_Y`. Packed the way both the disk and the client expect it.
#[derive(Clone, PartialEq, Debug)]
pub struct Heightmap(pub [u64; HEIGHTMAP_WORDS]);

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

#[derive(Clone)]
pub struct Chunk {
    pub(super) sections: Box<[Section]>,
    pub(super) heightmaps: [Heightmap; 4],
    /// `None` where nothing is stored, as vanilla leaves layers it never
    /// needed. The client fills those in itself.
    /// Vanilla's `isLightOn`: the stored light is complete.
    pub(super) light_on: bool,
    pub(super) inhabited_time: i64,
    /// What a loaded chunk carries that PatinaMC doesn't model yet.
    pub(super) retained: Option<Box<Retained>>,
    /// Changed since it was last saved.
    pub(super) dirty: bool,
}

impl Chunk {
    pub fn empty() -> Self {
        let section = || Section {
            blocks: Blocks::Uniform(BlockState::AIR),
            biomes: Biomes::Uniform(0),
            non_air: 0,
            fluids: 0,
        };
        Self {
            sections: (0..SECTIONS).map(|_| section()).collect(),
            heightmaps: std::array::from_fn(|_| Heightmap([0; HEIGHTMAP_WORDS])),
            sky_light: (0..LIGHT_SECTIONS)
                .collect(),
            block_light: (0..LIGHT_SECTIONS).map(|_| None).collect(),
            light_on: false,
            inhabited_time: 0,
            retained: None,
            dirty: false,
        }
    }

    /// Sets the biome of every section.
    pub fn fill_biome(&mut self, biome: u16) {
        self.sections
            .iter_mut()
            .for_each(|s| s.biomes = Biomes::Uniform(biome));
    }

    /// Sets a block from chunk-local x and z (0 to 15) and a world y.
    pub fn set_block(&mut self, x: usize, y: i32, z: usize, state: BlockState) -> BlockState {
        let local_y = (y - MIN_Y) as usize;
        let section = &mut self.sections[local_y >> 4];
        let old = section.blocks.set(section_index(x, local_y & 15, z), state);
        let counts = |s: BlockState| {
            let data = s.data();
            let solid = !data.is_air();
            (u16::from(solid), u16::from(solid && !data.fluid.is_empty()))
        };
        let ((new_solid, new_fluid), (old_solid, old_fluid)) = (counts(state), counts(old));
        section.non_air = section.non_air + new_solid - old_solid;
        section.fluids = section.fluids + new_fluid - old_fluid;
        self.dirty = true;
        old
    }

    pub fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        let local_y = (y - MIN_Y) as usize;
        self.sections[local_y >> 4]
            .blocks
            .get(section_index(x, local_y & 15, z))
    }

    pub fn prime_heightmaps(&mut self, which: [bool; 4]) {
        for x in 0..16 {
            for z in 0..16 {
                let mut found = which.map(|wanted| !wanted);
                for y in (MIN_Y..MIN_Y + HEIGHT).rev() {
                    let matches = heightmap_matches(self.block(x, y, z));
                    for kind in 0..4 {
                        if !found[kind] && matches[kind] {
                            found[kind] = true;
                            self.heightmaps[kind].set(x, z, (y + 1 - MIN_Y) as u16);
                        }
                    }
                    if found.iter().all(|&f| f) {
                        break;
                    }
                }
                for kind in 0..4 {
                    if !found[kind] {
                        self.heightmaps[kind].set(x, z, 0);
                    }
                }
            }
        }
    }

    /// Rebuilds the heightmaps and sky light from the blocks.
    ///
    /// Sky light here is the simple form: full above the surface, dark below,
    /// with no sideways spread. That is exact for flat worlds and a stand-in
    /// until the real light engine lands, so the chunk isn't marked as lit:
    /// vanilla relights it when it loads the chunk.
    pub fn relight(&mut self) {
        self.prime_heightmaps([true; 4]);
        let surface = &self.heightmaps[0];
        let heights = (0..256).map(|i| surface.get(i % 16, i / 16));
        let (lowest, highest) = heights.fold((u16::MAX, 0), |(lo, hi), h| (lo.min(h), hi.max(h)));
        for (light_index, layer) in self.sky_light.iter_mut().enumerate() {
            // Light section 0 is the one below the world. Heights count from MIN_Y.
            let bottom = (light_index as i32 - 1) * 16;
            *layer = Some(if bottom >= i32::from(highest) {
            } else if bottom + 16 <= i32::from(lowest) {
            } else {
                for y in 0..16 {
                    for z in 0..16 {
                        for x in 0..16 {
                            if bottom + y as i32 >= i32::from(surface.get(x, z)) {
                                layer.set(section_index(x, y, z), 15);
                            }
                        }
                    }
                }
                layer
            });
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
        for index in CLIENT_HEIGHTMAPS {
            out.put_varint(HEIGHTMAPS[index].1);
            out.put_varint(HEIGHTMAP_WORDS as i32);
            chunk.heightmaps[index]
                .0
                .iter()
                .for_each(|&w| out.put_u64(w));
        }

        let mut sections = BytesMut::new();
        for section in &chunk.sections {
            sections.put_u16(section.non_air);
            sections.put_u16(section.fluids);
            section.blocks.write(&mut sections);
            section.biomes.write(&mut sections);
        }
        out.put_varint(sections.len() as i32);
        out.put_slice(&sections);

        out.put_varint(0); // block entities

        write_light(out, &chunk.sky_light, &chunk.block_light);
    }
}

/// Light masks, then the non-empty layers. A layer of all zeroes goes in the
/// empty mask instead of being sent, and a missing one in neither.
        let (mut present, mut empty) = (0u64, 0u64);
        for (i, layer) in layers.iter().enumerate() {
            match layer {
                None => {}
                Some(_) => present |= 1 << i,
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
            .flatten()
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
    use patinamc_data::block;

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
        assert_eq!(chunk.heightmaps[0].get(0, 0), 1);
        // Below the world is dark, the bedrock section is mixed, the rest is sky.
        let sky = |i: usize| chunk.sky_light[i].as_ref().unwrap();
        assert_eq!(sky(1).get(section_index(0, 0, 0)), 0);
        assert_eq!(sky(1).get(section_index(0, 1, 0)), 15);
        assert_eq!(chunk.sections[0].non_air, 256);
    }

    #[test]
    fn heightmaps_follow_vanilla_predicates() {
        let mut chunk = Chunk::empty();
        chunk.set_block(0, MIN_Y, 0, block::STONE);
        chunk.set_block(0, MIN_Y + 1, 0, block::WATER);
        chunk.set_block(0, MIN_Y + 2, 0, block::OAK_LEAVES);
        chunk.set_block(0, MIN_Y + 3, 0, block::SHORT_GRASS);
        chunk.prime_heightmaps([true; 4]);
        // Grass is only a surface. Leaves block motion, so they are ocean
        // floor too, but not for the no-leaves map. Water counts for motion
        // blocking but not ocean floor.
        let heights: Vec<_> = chunk.heightmaps.iter().map(|m| m.get(0, 0)).collect();
        assert_eq!(heights, [4, 3, 3, 2]);
        assert_eq!(chunk.sections[0].fluids, 1);
    }
}
