//! A 16 block wide column of sections, plus its heightmaps and light.

use bytes::{BufMut, BytesMut};
use patinamc_data::{
    BlockState, block,
    packets::play::clientbound,
};
use patinamc_protocol::{
    Clientbound, WriteExt, packets::block::BlockPos, packets::play::LightData,
};

use crate::block_entity::{self, BlockEntity, BlockEntityData, LocalPos};

use super::{
    palette::{Biomes, Blocks, section_index},
    scheduled::ChunkTicks,
    storage::Retained,
};

/// Overworld height. Other dimensions come with the dimension type registry.
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;
/// Light also covers one section below and one above the world.
pub const LIGHT_SECTIONS: usize = SECTIONS + 2;
pub const LIGHT_HEIGHT: Height = Height::new(MIN_Y, SECTIONS);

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

    pub fn of_block(pos: BlockPos) -> Self {
        Self {
            x: pos.x >> 4,
            z: pos.z >> 4,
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

/// The heightmaps a full chunk keeps, in this order, with their vanilla
/// names and type ids.
pub const HEIGHTMAPS: [(&str, i32); 4] = [
    ("WORLD_SURFACE", 1),
    ("OCEAN_FLOOR", 3),
    ("MOTION_BLOCKING", 4),
    ("MOTION_BLOCKING_NO_LEAVES", 5),
];
/// The heightmaps a chunk still generating keeps as terrain left them:
/// [`HEIGHTMAPS`]' first two, frozen.
pub const WORLDGEN_HEIGHTMAPS: [&str; 2] = ["WORLD_SURFACE_WG", "OCEAN_FLOOR_WG"];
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
pub(super) struct GenerationData {
    /// The surface and ocean floor heightmaps as terrain left them.
    pub heightmaps: [Heightmap; 2],
    pub post_processing: Vec<LocalPos>,
}

#[derive(Clone)]
pub struct Chunk {
    pub(super) sections: Box<[Section]>,
    pub(super) heightmaps: [Heightmap; 4],
    /// Block and sky light, worked out by the light engine.
    pub(super) light: ChunkLight,
    pub(super) inhabited_time: i64,
    /// Block entities in this chunk, sorted by packed chunk-local position.
    pub(super) block_entities: Vec<BlockEntity>,
    pub(super) ticks: Option<Box<ChunkTicks>>,
    /// What a loaded chunk carries that PatinaMC doesn't model yet.
    pub(super) retained: Option<Box<Retained>>,
    /// Only chunks still generating keep frozen heightmaps and shape updates.
    pub(super) generation: Option<Box<GenerationData>>,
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
            light: ChunkLight::new(LIGHT_HEIGHT),
            inhabited_time: 0,
            block_entities: Vec::new(),
            ticks: None,
            retained: None,
            generation: None,
            dirty: false,
        }
    }

    /// Whether blocks or light changed since the last save, clearing both.
    pub fn needs_saving(&mut self) -> bool {
        let light = self.light.take_unsaved();
        std::mem::take(&mut self.dirty) | light
    }

    /// Sets the biome of every section.
    pub fn fill_biome(&mut self, biome: u16) {
        self.sections
            .iter_mut()
            .for_each(|s| s.biomes = Biomes::Uniform(biome));
    }

    /// Refresh marked blocks after all neighbouring features have run.
    pub(super) fn finish_generated_shapes(&mut self, rules: &crate::block::Rules) {
        if let Some(proto) = &mut self.generation {
            let mut positions = std::mem::take(&mut proto.post_processing);
            // Vanilla visits sections from the bottom, preserving each list's order.
            positions.sort_by_key(|pos| pos.y().div_euclid(16));
            for pos in positions {
                let [x, z] = [pos.x(), pos.z()];
                let y = pos.y();
                let state = self.block(x, y, z);
                let below = self.block(x, y - 1, z);
                let unsupported = match state.block() {
                    kind if kind == block::SNOW.block() => {
                        !crate::block::snow_rests_on(rules, below)
                    }
                    kind if kind == block::SHORT_GRASS.block() => {
                        !crate::block::has(rules.vanilla.supports_vegetation, below)
                    }
                    kind if kind == block::TALL_GRASS.block() => {
                            below.block() != kind
                        } else {
                            let above = self.block(x, y + 1, z);
                            !crate::block::has(rules.vanilla.supports_vegetation, below)
                                || above.block() != kind
                        }
                    }
                    _ => false,
                };
                if unsupported {
                    self.set_block(x, y, z, block::AIR);
                }
            }
        }
        self.finish_bubble_columns(rules);
    }

    fn finish_bubble_columns(&mut self, rules: &crate::block::Rules) {
        for section in 0..self.sections.len() {
            if !self.sections[section]
                .blocks
                .any_state(|state| rules.bubble_base(state).is_some())
            {
                continue;
            }
            let bottom = MIN_Y + (section as i32) * 16;
            for y in bottom..bottom + 16 {
                for z in 0..16 {
                    for x in 0..16 {
                        let Some(drag) = rules.bubble_base(self.block(x, y, z)) else {
                            continue;
                        };
                        let column = crate::block::bubble::column(drag);
                        let mut above = y + 1;
                        while self.block(x, above, z) == patinamc_data::block::WATER {
                            self.set_block(x, above, z, column);
                            above += 1;
                        }
                    }
                }
            }
        }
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
        if old != state {
            self.update_heightmaps(x, y, z, state);
        }
        old
    }

    /// Keeps each heightmap right for one column after a block there changed.
    fn update_heightmaps(&mut self, x: usize, y: i32, z: usize, state: BlockState) {
        let matches = heightmap_matches(state);
        let height = (y + 1 - MIN_Y) as u16;
        for kind in 0..4 {
            let current = self.heightmaps[kind].get(x, z);
            if matches[kind] {
                if height > current {
                    self.heightmaps[kind].set(x, z, height);
                }
            } else if height == current {
                // The top block stopped counting: find the next one down.
                let below = (MIN_Y..y)
                    .rev()
                    .find(|&below| heightmap_matches(self.block(x, below, z))[kind])
                    .map_or(0, |below| (below + 1 - MIN_Y) as u16);
                self.heightmaps[kind].set(x, z, below);
            }
        }
    }

    /// One above the highest block in column `x`, `z` that counts for
    /// `HEIGHTMAPS[kind]`, as a world y.
    pub fn height(&self, kind: usize, x: usize, z: usize) -> i32 {
        MIN_Y + i32::from(self.heightmaps[kind].get(x, z))
    }

    /// Keeps the surface and ocean floor heightmaps as they are now, for
    /// decoration to read.
    pub fn freeze_worldgen_heightmaps(&mut self) {
        let [surface, floor, ..] = &self.heightmaps;
        self.generation = Some(Box::new(GenerationData {
            heightmaps: [surface.clone(), floor.clone()],
            post_processing: Vec::new(),
        }));
    }

    /// As [`Self::height`] for the surface (0) or ocean floor (1), from the
    /// frozen worldgen heightmaps where the chunk has them.
    pub fn worldgen_height(&self, kind: usize, x: usize, z: usize) -> i32 {
        match &self.generation {
            Some(proto) => MIN_Y + i32::from(proto.heightmaps[kind].get(x, z)),
            None => self.height(kind, x, z),
        }
    }

    /// The biome of the 4 by 4 by 4 cell at chunk-local quart `x` and `z`
    /// and quart `y` counted from the bottom of the world.
    pub fn biome(&self, x: usize, y: usize, z: usize) -> u16 {
        self.sections[y >> 2].biomes.get((y & 3) << 4 | z << 2 | x)
    }

    pub fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        let local_y = (y - MIN_Y) as usize;
        self.sections[local_y >> 4]
            .blocks
            .get(section_index(x, local_y & 15, z))
    }

    pub fn block_entity(&self, pos: LocalPos) -> Option<&BlockEntity> {
        block_entity::find(&self.block_entities, pos)
    }

    pub fn block_entity_mut(&mut self, pos: LocalPos) -> Option<&mut BlockEntity> {
        self.dirty = true;
        block_entity::find_mut(&mut self.block_entities, pos)
    }

    pub(super) fn tick_furnace(&mut self, pos: LocalPos) -> Option<block_entity::furnace::Tick> {
        let furnace = block_entity::find_mut(&mut self.block_entities, pos)?.as_furnace_mut()?;
        let change = furnace.tick();
        self.dirty |= change.changed;
        Some(change)
    }

    pub fn set_block_entity(&mut self, pos: LocalPos, data: BlockEntityData) {
        block_entity::insert_sorted(&mut self.block_entities, BlockEntity { pos, data });
        self.dirty = true;
    }

    pub fn remove_block_entity(&mut self, pos: LocalPos) -> Option<BlockEntityData> {
        let removed = block_entity::remove(&mut self.block_entities, pos);
        if removed.is_some() {
            self.dirty = true;
        }
        removed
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
}

    fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        Chunk::block(self, x, y, z)
    }

    fn is_section_empty(&self, section: usize) -> bool {
        self.sections[section].non_air == 0
    }

    fn may_emit_light(&self, section: usize) -> bool {
        self.sections[section]
            .blocks
            .any_state(|state| state.data().light_emission > 0)
    }

    fn light(&self) -> &ChunkLight {
        &self.light
    }

    fn light_mut(&mut self) -> &mut ChunkLight {
        &mut self.light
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

        block_entity::write_chunk_block_entities(&chunk.block_entities, out);

        chunk
            .light
            .packet_data([LIGHT_HEIGHT.light_mask(); 2])
            .write_light(out);
    }
}

#[cfg(test)]
mod tests {
    use patinamc_data::block;

    use super::*;

    #[test]
    fn disk_shape_refresh_removes_only_marked_snow_above_packed_ice() {
        let mut chunk = Chunk::empty();
        chunk.freeze_worldgen_heightmaps();
        for x in [0, 1] {
            chunk.set_block(x, 64, 0, block::PACKED_ICE);
            chunk.set_block(x, 65, 0, block::SNOW);
        }
        let marked = LocalPos::from_block(BlockPos::new(0, 65, 0)).unwrap();
        chunk
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(marked);
        chunk.finish_generated_shapes(&crate::block::Rules::vanilla());
        // Both cases occur in vanilla seed 4. Only the ice patch queues a refresh.
        assert_eq!(chunk.block(0, 65, 0), block::AIR);
        assert_eq!(chunk.block(1, 65, 0), block::SNOW);
    }

    #[test]
    fn disk_shape_refresh_removes_both_halves_of_grass_above_sand() {
        let mut chunk = Chunk::empty();
        chunk.freeze_worldgen_heightmaps();
        let upper = block::TALL_GRASS
            .unwrap();
        for (x, ground) in [(0, block::SAND), (1, block::GRASS_BLOCK)] {
            chunk.set_block(x, 62, 0, ground);
            chunk.set_block(x, 63, 0, block::TALL_GRASS);
            chunk.set_block(x, 64, 0, upper);
            for y in [63, 64] {
                let mark = LocalPos::from_block(BlockPos::new(x as i32, y, 0)).unwrap();
                chunk
                    .generation
                    .as_mut()
                    .unwrap()
                    .post_processing
                    .push(mark);
            }
        }
        chunk.finish_generated_shapes(&crate::block::Rules::vanilla());
        // Both marked halves above sand disappear in vanilla seed 7.
        assert_eq!(chunk.block(0, 63, 0), block::AIR);
        assert_eq!(chunk.block(0, 64, 0), block::AIR);
        assert_eq!(chunk.block(1, 63, 0), block::TALL_GRASS);
        assert_eq!(chunk.block(1, 64, 0), upper);
    }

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
