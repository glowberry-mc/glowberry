//! A 16 block wide column of sections, plus its heightmaps and light.

use bytes::{BufMut, BytesMut};
use glowberry_data::{BlockState, block, packets::play::clientbound};
use glowberry_light::{ChunkLight, Height, LitChunk};
use glowberry_protocol::{
    Clientbound, WriteExt, codec::varint_len, packets::block::BlockPos, packets::play::LightData,
};

use crate::block_entity::{self, BlockEntity, BlockEntityData, LocalPos, TickerKind};

use super::{
    palette::{Biomes, Blocks, section_index},
    scheduled::ChunkTicks,
    storage::Retained,
};

/// Overworld height. A chunk of another dimension carries its own extent
/// in its light (see [`Chunk::min_y`]).
pub use glowberry_block_updates::scheduled::{HEIGHT, MIN_Y};
pub const SECTIONS: usize = (HEIGHT / 16) as usize;
pub const LIGHT_HEIGHT: Height = Height::new(MIN_Y, SECTIONS);

pub use glowberry_block_updates::scheduled::ChunkPos;
#[derive(Clone)]
pub struct Section {
    pub blocks: Blocks,
    pub biomes: Biomes,
    non_air: u16,
    fluids: u16,
    random_blocks: u16,
    portals: u16,
}

fn is_portal(state: BlockState) -> bool {
    state == block::END_PORTAL
        || state == block::END_GATEWAY
        || state.block() == block::NETHER_PORTAL.block()
}

// These states only contribute to the non-air count.
fn ordinary_block(state: BlockState) -> bool {
    let data = state.data();
    !data.is_air() && data.fluid.is_empty() && !data.takes_random_ticks() && !is_portal(state)
}

impl Section {
    pub fn new(blocks: Blocks, biomes: Biomes) -> Self {
        let mut section = Self {
            blocks,
            biomes,
            non_air: 0,
            fluids: 0,
            random_blocks: 0,
            portals: 0,
        };
        section
            .blocks
            .count_grouped(ordinary_block, |state, count| {
                let data = state.data();
                if is_portal(state) {
                    section.portals += count;
                }
                if data.takes_random_ticks() {
                    section.random_blocks += count;
                }
                if !data.is_air() {
                    section.non_air += count;
                    if !data.fluid.is_empty() {
                        section.fluids += count;
                    }
                }
            });
        section
            .blocks
            .index_random_ticks(section.random_blocks != 0 || section.portals != 0);
        section
    }

    /// A generated section, from its block states and its block biomes.
    pub fn from_terrain(states: &[u16; 4096], biomes: &glowberry_terrain::BlockBiomes) -> Self {
        let (mut blocks, non_air, fluids, random_blocks) = Blocks::from_states_counted(states);
        let biomes = match biomes {
            glowberry_terrain::BlockBiomes::Uniform(biome) => Biomes::Uniform(*biome),
            glowberry_terrain::BlockBiomes::Mixed(biomes) => Biomes::from_entries_compact(biomes),
        };
        let portals = if blocks.any_state(is_portal) {
            states.iter().filter(|&&s| is_portal(BlockState(s))).count() as u16
        } else {
            0
        };
        blocks.index_random_ticks(random_blocks != 0 || portals != 0);
        Self {
            blocks,
            biomes,
            non_air,
            fluids,
            random_blocks,
            portals,
        }
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn write_job(&self, out: &mut Vec<u8>, biomes: bool) {
        out.put_u16(self.non_air);
        self.blocks.write_job(out);
        if biomes {
            out.put_u16(self.fluids);
            out.put_u16(self.random_blocks);
            self.biomes.write_job(out);
        }
    }

    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn read_job(input: &mut &[u8], biomes: bool, validate: bool) -> Option<Self> {
        use bytes::Buf;
        // `non_air`, `fluids` and `random_blocks` are not checked against the
        // block states, which would need a per-block scan. Bounding them by the
        // section's 4096 blocks still stops a forged count overflowing on the
        // next placement.
        const BLOCKS: u16 = 4096;
        let non_air = input.try_get_u16().ok().filter(|&n| n <= BLOCKS)?;
        let blocks = Blocks::read_job(input, validate)?;
        let (fluids, random_blocks, biomes) = if biomes {
            let fluids = input.try_get_u16().ok().filter(|&n| n <= BLOCKS)?;
            let random_blocks = input.try_get_u16().ok().filter(|&n| n <= BLOCKS)?;
            (fluids, random_blocks, Biomes::read_job(input, validate)?)
        } else {
            (0, 0, Biomes::Uniform(0))
        };
        // The job format leaves the portal count out, so recount it from the palette.
        let mut portals = 0;
        if blocks.any_state(is_portal) {
            blocks.count(|state, count| {
                if is_portal(state) {
                    portals += count;
                }
            });
        }
        Some(Self {
            non_air,
            blocks,
            fluids,
            random_blocks,
            biomes,
            portals,
        })
    }

    fn has_random_blocks(&self) -> bool {
        self.random_blocks != 0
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

/// Bitmask of [`HEIGHTMAPS`] that `state` counts for.
#[inline]
fn heightmap_mask(state: BlockState) -> u8 {
    let data = state.data();
    u8::from(data.is_world_surface())
        | (u8::from(data.is_ocean_floor()) << 1)
        | (u8::from(data.is_motion_blocking()) << 2)
        | (u8::from(data.is_motion_blocking_no_leaves()) << 3)
}

/// Whether the state contributes to each of [`HEIGHTMAPS`].
#[inline]
fn heightmap_flags(data: &glowberry_data::BlockStateData) -> [bool; 4] {
    [
        data.is_world_surface(),
        data.is_ocean_floor(),
        data.is_motion_blocking(),
        data.is_motion_blocking_no_leaves(),
    ]
}

fn heightmap_matches(state: BlockState) -> [bool; 4] {
    heightmap_flags(state.data())
}

/// For each column, one above the highest matching block, counted from
/// the bottom of the dimension. Nine bits cover every built-in dimension.
/// Only shorter pack dimensions need repacking for disk and network.
#[derive(Clone, PartialEq, Debug)]
pub struct Heightmap(pub [u64; HEIGHTMAP_WORDS]);

impl Heightmap {
    /// The ordinary dimensions can send the resident words unchanged.
    pub(super) fn packed<T>(&self, sections: usize, write: impl FnOnce(&[u64]) -> T) -> T {
        if sections >= 16 {
            return write(&self.0);
        }
        let bits = (sections * 16).ilog2() as usize + 1;
        let per = 64 / bits;
        let mut words = [0; 32];
        for i in 0..256 {
            words[i / per] |= u64::from(self.get(i % 16, i / 16)) << (bits * (i % per));
        }
        write(&words[..256_usize.div_ceil(per)])
    }

    pub(super) fn unpack(sections: usize, words: &[i64]) -> Option<Self> {
        if sections >= 16 {
            return (words.len() == HEIGHTMAP_WORDS)
                .then(|| Self(std::array::from_fn(|i| words[i] as u64)));
        }
        let bits = (sections * 16).ilog2() as usize + 1;
        let per = 64 / bits;
        if words.len() != 256_usize.div_ceil(per) {
            return None;
        }
        let mut map = Self([0; HEIGHTMAP_WORDS]);
        for i in 0..256 {
            let value = (words[i / per] as u64 >> (bits * (i % per))) & ((1 << bits) - 1);
            if value > (sections * 16) as u64 {
                return None;
            }
            map.set(i % 16, i / 16, value as u16);
        }
        Some(map)
    }

    /// Unpacks a heightmap directly from big-endian long bytes in raw disk NBT.
    pub(super) fn unpack_be(sections: usize, raw_be: &[u8]) -> Option<Self> {
        let (chunks, rem) = raw_be.as_chunks::<8>();
        if !rem.is_empty() {
            return None;
        }
        if sections >= 16 {
            return (chunks.len() == HEIGHTMAP_WORDS)
                .then(|| Self(std::array::from_fn(|i| u64::from_be_bytes(chunks[i]))));
        }
        let bits = (sections * 16).ilog2() as usize + 1;
        let per = 64 / bits;
        if chunks.len() != 256_usize.div_ceil(per) {
            return None;
        }
        let mut map = Self([0; HEIGHTMAP_WORDS]);
        for i in 0..256 {
            let word = u64::from_be_bytes(chunks[i / per]);
            let value = (word >> (bits * (i % per))) & ((1 << bits) - 1);
            if value > (sections * 16) as u64 {
                return None;
            }
            map.set(i % 16, i / 16, value as u16);
        }
        Some(map)
    }

    #[inline]
    fn set(&mut self, x: usize, z: usize, height: u16) {
        let i = z * 16 + x;
        let shift = (i % HEIGHTS_PER_WORD) as u32 * HEIGHT_BITS;
        let word = &mut self.0[i / HEIGHTS_PER_WORD];
        *word = (*word & !(((1 << HEIGHT_BITS) - 1) << shift)) | (u64::from(height) << shift);
    }

    #[inline]
    fn get(&self, x: usize, z: usize) -> u16 {
        let i = z * 16 + x;
        let shift = (i % HEIGHTS_PER_WORD) as u32 * HEIGHT_BITS;
        ((self.0[i / HEIGHTS_PER_WORD] >> shift) & ((1 << HEIGHT_BITS) - 1)) as u16
    }

    #[inline]
    fn get_at(&self, word: usize, shift: u32) -> u16 {
        ((self.0[word] >> shift) & ((1 << HEIGHT_BITS) - 1)) as u16
    }

    #[inline]
    fn set_at(&mut self, word: usize, shift: u32, height: u16) {
        let slot = &mut self.0[word];
        *slot = (*slot & !(((1 << HEIGHT_BITS) - 1) << shift)) | (u64::from(height) << shift);
    }

    pub(super) fn max_height(&self) -> u16 {
        let mask = (1u64 << HEIGHT_BITS) - 1;
        let mut max = 0u16;
        for (wi, &word) in self.0.iter().enumerate() {
            let count = if wi + 1 == HEIGHTMAP_WORDS {
                256 - wi * HEIGHTS_PER_WORD
            } else {
                HEIGHTS_PER_WORD
            };
            let mut w = word;
            for _ in 0..count {
                max = max.max((w & mask) as u16);
                w >>= HEIGHT_BITS;
            }
        }
        max
    }
}

#[derive(Clone)]
pub(super) struct GenerationData {
    /// The surface and ocean floor heightmaps as terrain left them.
    pub heightmaps: [Heightmap; 2],
    /// Maximum stored value across `heightmaps[1]` (`OCEAN_FLOOR_WG`).
    pub max_ocean_floor: u16,
    pub post_processing: Vec<LocalPos>,
    /// Answers from neighbours until the shape pass. No entry means the
    /// wall was unavailable, distinct from a known missing support.
    pub edge_support: Vec<(BlockPos, bool)>,
    /// Each section's biome per 4 by 4 by 4 cell, in YZX order, for a save
    /// before the chunk is finished: vanilla zooms a neighbour's edge from
    /// them. `None` for a chunk read back without them.
    pub noise_biomes: Option<Box<[[u16; 64]]>>,
    /// Neighbour-supplied surface animal-light (`max(sky, block) > 8`), sampled
    /// during `prelight_region` and dropped once `finish_generating` runs.
    pub population_light: Option<super::population::PopulationLight>,
}

/// A pending snapshot already needs writing, so its inhabited time can
/// occupy the slot otherwise used to detect a running block clock.
#[derive(Clone, Copy)]
pub(super) enum SaveState {
    Clean,
    BlockClocks(i64),
    Pending { inhabited: i64 },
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
    /// What a loaded chunk carries that Glowberry doesn't model yet.
    pub(super) retained: Option<Box<Retained>>,
    /// Only chunks still generating keep frozen heightmaps and shape updates.
    pub(super) generation: Option<Box<GenerationData>>,
    /// Changed since it was last saved.
    pub(super) dirty: bool,
    pub(super) save_state: SaveState,
}

impl Chunk {
    pub fn is_bare(&self) -> bool {
        self.sections.iter().all(|section| section.non_air == 0)
    }

    pub fn has_portals(&self, low: i32, high: i32) -> bool {
        let bottom = self.min_y() >> 4;
        (low..=high).any(|y| {
            self.sections
                .get((y - bottom) as usize)
                .is_some_and(|s| s.portals != 0)
        })
    }

    /// An empty overworld chunk.
    #[cfg(test)]
    pub fn empty() -> Self {
        Self::empty_in(LIGHT_HEIGHT)
    }

    /// An empty chunk of a dimension with this extent.
    pub fn empty_in(height: Height) -> Self {
        let section = || Section {
            blocks: Blocks::Uniform(BlockState::AIR),
            biomes: Biomes::Uniform(0),
            non_air: 0,
            fluids: 0,
            random_blocks: 0,
            portals: 0,
        };
        Self {
            sections: (0..height.sections).map(|_| section()).collect(),
            heightmaps: std::array::from_fn(|_| Heightmap([0; HEIGHTMAP_WORDS])),
            light: ChunkLight::new(height),
            inhabited_time: 0,
            block_entities: Vec::new(),
            ticks: None,
            retained: None,
            generation: None,
            dirty: false,
            save_state: SaveState::Clean,
        }
    }

    /// Packs freshly generated terrain sections and primes all four heightmaps
    /// directly from the flat block arrays without unpacking palettes.
    pub fn from_terrain(generated: &glowberry_terrain::Chunk, height: Height) -> Self {
        let sections: Box<[Section]> = generated
            .sections
            .iter()
            .map(|s| Section::from_terrain(&s.blocks, &s.block_biomes))
            .collect();
        let mut heightmaps: [Heightmap; 4] =
            std::array::from_fn(|_| Heightmap([0; HEIGHTMAP_WORDS]));
        let matters = |section: &Section| {
            section.non_air > 0 || section.blocks.any_state(|s| heightmap_mask(s) != 0)
        };
        let scan_to = sections.iter().rposition(matters).map_or(0, |top| top + 1);
        let mut max_ocean_floor = 0u16;
        for z in 0..16 {
            for x in 0..16 {
                let mut found = 0u8;
                let col_xz = (z << 4) | x;
                'sections: for section_idx in (0..scan_to).rev() {
                    let section = &sections[section_idx];
                    if !matters(section) {
                        continue;
                    }
                    let base_y = (section_idx * 16) as u16;
                    match &section.blocks {
                        Blocks::Uniform(state) => {
                            let mask = heightmap_mask(*state) & !found;
                            if mask != 0 {
                                let h = base_y + 16;
                                if mask & 0b0010 != 0 {
                                    max_ocean_floor = max_ocean_floor.max(h);
                                }
                                for (kind, map) in heightmaps.iter_mut().enumerate() {
                                    if mask & (1 << kind) != 0 {
                                        map.set(x, z, h);
                                    }
                                }
                                found |= mask;
                                if found == 0b1111 {
                                    break 'sections;
                                }
                            }
                        }
                        Blocks::Packed(_) | Blocks::Sparse(_) => {
                            let blocks = &generated.sections[section_idx].blocks;
                            for ly in (0..16).rev() {
                                let raw = blocks[(ly << 8) | col_xz];
                                if raw == 0 {
                                    continue;
                                }
                                let mask = heightmap_mask(BlockState(raw)) & !found;
                                if mask != 0 {
                                    let h = base_y + ly as u16 + 1;
                                    if mask & 0b0010 != 0 {
                                        max_ocean_floor = max_ocean_floor.max(h);
                                    }
                                    for (kind, map) in heightmaps.iter_mut().enumerate() {
                                        if mask & (1 << kind) != 0 {
                                            map.set(x, z, h);
                                        }
                                    }
                                    found |= mask;
                                    if found == 0b1111 {
                                        break 'sections;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let [surface, floor, ..] = &heightmaps;
        let generation = Some(Box::new(GenerationData {
            heightmaps: [surface.clone(), floor.clone()],
            max_ocean_floor,
            post_processing: Vec::new(),
            edge_support: Vec::new(),
            noise_biomes: Some(generated.sections.iter().map(|s| s.biomes).collect()),
            population_light: None,
        }));
        Self {
            sections,
            heightmaps,
            light: ChunkLight::new(height),
            inhabited_time: 0,
            block_entities: Vec::new(),
            ticks: None,
            retained: None,
            generation,
            dirty: true,
            save_state: SaveState::Clean,
        }
    }

    /// The lowest block y of the chunk's dimension.
    pub fn min_y(&self) -> i32 {
        self.light.height().min_y
    }

    /// One above the highest block y of the chunk's dimension.
    pub fn max_y(&self) -> i32 {
        self.light.height().max_y()
    }

    /// Compacts settled block and biome sections into their smallest in-memory
    /// form (`Uniform` or `Sparse` when smaller than `Packed`).
    pub fn compact_sections(&mut self) {
        for section in &mut self.sections {
            section.blocks.compact();
            section.biomes.compact();
        }
    }

    /// Roughly the heap a boxed copy of this chunk takes: the chunk, its
    /// sections, its light and its lists. What block entities and unmodelled
    /// NBT keep on the heap themselves isn't counted, and is small beside
    /// the rest.
    pub fn heap_bytes(&self) -> usize {
        let sections = self
            .sections
            .iter()
            .map(|section| section.blocks.heap_bytes() + section.biomes.heap_bytes());
        size_of::<Self>()
            + size_of_val(&self.sections[..])
            + sections.sum::<usize>()
            + self.light.heap_bytes()
            + size_of_val(&self.block_entities[..])
            + self.ticks.as_ref().map_or(0, |ticks| ticks.heap_bytes())
    }

    /// Whether blocks, light, pending tick delays or running block entity clocks
    /// changed since the last save.
    pub fn is_unsaved(&self, time: i64) -> bool {
        self.dirty
            || self.light.is_unsaved()
            || self
                .ticks
                .as_deref()
                .is_some_and(|ticks| ticks.has_elapsed(time))
            || self.save_due(time)
    }

    /// Whether blocks, light, pending tick delays or running block entity clocks
    /// changed since the last save, clearing them against `time`.
    pub fn needs_saving(&mut self, time: i64) -> bool {
        let light = self.light.take_unsaved();
        let ticks = self
            .ticks
            .as_deref_mut()
            .is_some_and(|ticks| ticks.take_elapsed(time));
        let changed = std::mem::take(&mut self.dirty) | light | ticks | self.save_due(time);
        if changed {
            // A deadline stays fixed as the clock advances. Only chunks whose
            // last write included a running clock need saving again for it.
            self.save_state = if self.block_entities.iter().any(|entry| match &entry.data {
                BlockEntityData::Storage(store) => {
                    store.kind == block_entity::StorageKind::Hopper && store.cooldown_running(time)
                }
                BlockEntityData::Display(d) => d.contents.playing(),
                BlockEntityData::Hive(hive) => !hive.occupants().is_empty(),
                BlockEntityData::Spring(spring) => spring.running(),
                _ => false,
            }) {
                SaveState::BlockClocks(time)
            } else {
                SaveState::Clean
            };
        }
        changed
    }

    fn save_due(&self, time: i64) -> bool {
        match self.save_state {
            SaveState::Clean => false,
            SaveState::BlockClocks(saved) => saved != time,
            SaveState::Pending { .. } => true,
        }
    }

    pub(super) fn awaits_save(&self) -> bool {
        matches!(self.save_state, SaveState::Pending { .. })
    }

    /// Sets the biome of every section.
    pub fn fill_biome(&mut self, biome: u16) {
        self.sections
            .iter_mut()
            .for_each(|s| s.biomes = Biomes::Uniform(biome));
    }

    pub(super) fn take_generation_updates(&mut self) -> Vec<LocalPos> {
        let mut positions = self
            .generation
            .as_mut()
            .map_or_else(Vec::new, |proto| std::mem::take(&mut proto.post_processing));
        // Vanilla visits sections from the bottom, preserving each list's order.
        positions.sort_by_key(|pos| pos.y().div_euclid(16));
        positions
    }

    /// Calls `visit` with the local x, world y and local z of every block
    /// `wanted` accepts in `y_range`, in YZX order. A section whose
    /// palette holds no such state is skipped unread, which is how villagers
    /// find beds and job sites without a store of points of interest.
    pub fn find_blocks(
        &self,
        y_range: std::ops::RangeInclusive<i32>,
        wanted: impl Fn(BlockState) -> bool,
        mut visit: impl FnMut(usize, i32, usize),
    ) {
        let min_y = self.min_y();
        for (index, section) in self.sections.iter().enumerate() {
            let bottom = min_y + index as i32 * 16;
            let start = bottom.max(*y_range.start());
            let end = (bottom + 15).min(*y_range.end());
            if start > end {
                continue;
            }
            if start == bottom && end == bottom + 15 {
                section.blocks.for_each_nonzero(
                    |state| u8::from(wanted(state)),
                    |i, _| visit(i & 15, bottom + (i >> 8) as i32, (i >> 4) & 15),
                );
                continue;
            }
            if !section.blocks.any_state(&wanted) {
                continue;
            }
            for y in start..=end {
                for z in 0..16 {
                    for x in 0..16 {
                        if wanted(self.block(x, y, z)) {
                            visit(x, y, z);
                        }
                    }
                }
            }
        }
    }

    pub fn random_block_sections(&self) -> u32 {
        self.sections
            .iter()
            .enumerate()
            .fold(0, |mask, (index, section)| {
                mask | (u32::from(section.has_random_blocks()) << index)
            })
    }

    #[inline]
    pub(crate) fn random_tick_at(&self, section: usize, index: usize) -> Option<BlockState> {
        self.sections[section].blocks.random_tick_at(index)
    }

    /// Sets a block from chunk-local x and z (0 to 15) and a world y.
    pub fn set_block(&mut self, x: usize, y: i32, z: usize, state: BlockState) -> BlockState {
        let local_y = (y - self.min_y()) as usize;
        let section = &mut self.sections[local_y >> 4];
        let old = section.blocks.set(section_index(x, local_y & 15, z), state);
        if old == state {
            return old;
        }
        let new_data = state.data();
        let old_data = old.data();
        let new_solid = !new_data.is_air();
        let old_solid = !old_data.is_air();
        section.non_air = section.non_air + u16::from(new_solid) - u16::from(old_solid);
        section.fluids = section.fluids + u16::from(new_solid && !new_data.fluid.is_empty())
            - u16::from(old_solid && !old_data.fluid.is_empty());
        section.portals = section.portals + u16::from(is_portal(state)) - u16::from(is_portal(old));
        section.random_blocks = section.random_blocks + u16::from(new_data.takes_random_ticks())
            - u16::from(old_data.takes_random_ticks());
        self.dirty = true;
        let old_flags = heightmap_flags(old_data);
        let new_flags = heightmap_flags(new_data);
        if old_flags != new_flags {
            self.update_heightmaps(x, y, z, old_flags, new_flags);
        }
        old
    }

    /// Keeps each heightmap right for one column after a block there changed.
    fn update_heightmaps(
        &mut self,
        x: usize,
        y: i32,
        z: usize,
        old_matches: [bool; 4],
        matches: [bool; 4],
    ) {
        let min_y = self.min_y();
        let height = (y + 1 - min_y) as u16;
        let col = z * 16 + x;
        let word = col / HEIGHTS_PER_WORD;
        let shift = (col % HEIGHTS_PER_WORD) as u32 * HEIGHT_BITS;
        for kind in 0..4 {
            if old_matches[kind] == matches[kind] {
                continue;
            }
            let current = self.heightmaps[kind].get_at(word, shift);
            if matches[kind] {
                if height > current {
                    self.heightmaps[kind].set_at(word, shift, height);
                }
            } else if height == current {
                // The top block stopped counting: find the next one down.
                let below = (min_y..y)
                    .rev()
                    .find(|&below| heightmap_matches(self.block(x, below, z))[kind])
                    .map_or(0, |below| (below + 1 - min_y) as u16);
                self.heightmaps[kind].set_at(word, shift, below);
            }
        }
    }

    /// One above the highest block in column `x`, `z` that counts for
    /// `HEIGHTMAPS[kind]`, as a world y.
    pub fn height(&self, kind: usize, x: usize, z: usize) -> i32 {
        self.min_y() + i32::from(self.heightmaps[kind].get(x, z))
    }

    /// Keeps the surface and ocean floor heightmaps as they are now, for
    /// decoration to read.
    pub fn freeze_worldgen_heightmaps(&mut self) {
        let [surface, floor, ..] = &self.heightmaps;
        let max_ocean_floor = floor.max_height();
        self.generation = Some(Box::new(GenerationData {
            heightmaps: [surface.clone(), floor.clone()],
            max_ocean_floor,
            post_processing: Vec::new(),
            edge_support: Vec::new(),
            noise_biomes: None,
            population_light: None,
        }));
    }

    pub(super) fn population_light_allows(
        &self,
        map: usize,
        x: usize,
        z: usize,
        cx: usize,
        cz: usize,
    ) -> bool {
        self.generation
            .as_ref()
            .and_then(|g| g.population_light.as_ref())
            .is_some_and(|lit| lit.allows(map, x, z, cx, cz))
    }

    pub(super) fn set_population_light(&mut self, lit: Option<super::population::PopulationLight>) {
        if let Some(proto) = &mut self.generation {
            proto.population_light = lit;
        }
    }

    /// Whether any column in `x0..x1` by `z0..z1` (chunk-local) has
    /// `OCEAN_FLOOR_WG >= min_y`.
    #[inline]
    pub fn any_worldgen_ocean_floor_at_least(
        &self,
        x0: usize,
        x1: usize,
        z0: usize,
        z1: usize,
        min_y: i32,
    ) -> bool {
        let chunk_min_y = self.min_y();
        if min_y <= chunk_min_y {
            return true;
        }
        let threshold = (min_y - chunk_min_y) as u16;
        let map = match &self.generation {
            Some(proto) => {
                if threshold > proto.max_ocean_floor {
                    return false;
                }
                &proto.heightmaps[1]
            }
            None => &self.heightmaps[1],
        };
        for z in z0..z1 {
            for x in x0..x1 {
                if map.get(x, z) >= threshold {
                    return true;
                }
            }
        }
        false
    }

    /// Reads the block states in column `(x, z)` at `base_y + bit` for each
    /// set bit in `mask` into `out[bit]`.
    pub fn read_column(
        &self,
        x: usize,
        z: usize,
        base_y: i32,
        mask: u16,
        out: &mut [BlockState; 16],
    ) {
        let min_y = self.min_y();
        let max_y = self.max_y();
        if mask == 0 {
            return;
        }
        let mut valid_mask = mask;
        let mut valid_base = base_y;
        let mut bit_shift = 0usize;
        if valid_base < min_y {
            let skip = (min_y - valid_base) as usize;
            if skip >= 16 {
                let mut m = mask;
                while m != 0 {
                    let k = m.trailing_zeros() as usize;
                    m &= m - 1;
                    out[k] = BlockState::AIR;
                }
                return;
            }
            let mut low_m = mask & ((1u16 << skip) - 1);
            while low_m != 0 {
                let k = low_m.trailing_zeros() as usize;
                low_m &= low_m - 1;
                out[k] = BlockState::AIR;
            }
            valid_mask >>= skip;
            valid_base = min_y;
            bit_shift = skip;
        }
        if valid_base >= max_y {
            let mut m = valid_mask;
            while m != 0 {
                let k = m.trailing_zeros() as usize;
                m &= m - 1;
                out[bit_shift + k] = BlockState::AIR;
            }
            return;
        }
        let max_bits = (max_y - valid_base) as usize;
        if max_bits < 16 {
            let mut hi_m = valid_mask >> max_bits;
            while hi_m != 0 {
                let k = hi_m.trailing_zeros() as usize;
                hi_m &= hi_m - 1;
                out[bit_shift + max_bits + k] = BlockState::AIR;
            }
            valid_mask &= (1u16 << max_bits) - 1;
        }
        if valid_mask == 0 {
            return;
        }
        let col_xz = (z << 4) | x;
        let rel0 = (valid_base - min_y) as usize;
        let sec0 = rel0 >> 4;
        let in_sec0 = rel0 & 15;
        let sec0_mask = valid_mask << in_sec0;
        if sec0_mask != 0 {
            self.sections[sec0]
                .blocks
                .read_column_bits(col_xz, sec0_mask, |ly, state| {
                    out[bit_shift + ly - in_sec0] = state;
                });
        }
        if in_sec0 != 0 {
            let split = 16 - in_sec0;
            let sec1_mask = valid_mask >> split;
            if sec1_mask != 0 {
                self.sections[sec0 + 1]
                    .blocks
                    .read_column_bits(col_xz, sec1_mask, |ly, state| {
                        out[bit_shift + split + ly] = state;
                    });
            }
        }
    }

    /// Replaces matching blocks in column `(x, z)` at `base_y + bit` for each
    /// set bit in `mask`, calling `on_block_change(y, old, new)` whenever a
    /// block's `BlockId` changes. Returns `(matched_any, changed_any)`.
    #[allow(clippy::too_many_arguments)]
    pub fn replace_column(
        &mut self,
        x: usize,
        z: usize,
        base_y: i32,
        mask: u16,
        height_independent: bool,
        mut pick: impl FnMut(BlockState, i32) -> Option<BlockState>,
        mut on_block_change: impl FnMut(&mut Self, i32, BlockState, BlockState),
    ) -> (bool, bool) {
        let min_y = self.min_y();
        let max_y = self.max_y();
        let mut valid_mask = mask;
        let mut valid_base = base_y;
        if valid_base < min_y {
            let skip = (min_y - valid_base) as usize;
            if skip >= 16 {
                return (false, false);
            }
            valid_mask >>= skip;
            valid_base = min_y;
        }
        if valid_base >= max_y {
            return (false, false);
        }
        let max_bits = (max_y - valid_base) as usize;
        if max_bits < 16 {
            valid_mask &= (1u16 << max_bits) - 1;
        }
        if valid_mask == 0 {
            return (false, false);
        }
        let col_xz = (z << 4) | x;
        let rel0 = (valid_base - min_y) as usize;
        let sec0 = rel0 >> 4;
        let in_sec0 = rel0 & 15;
        let sec0_mask = valid_mask << in_sec0;
        let sec1_mask = if in_sec0 != 0 {
            valid_mask >> (16 - in_sec0)
        } else {
            0
        };

        let mut matched = false;
        let mut changed = false;
        let mut height_updates = [(0i32, [false; 4], [false; 4]); 16];
        let mut height_update_len = 0usize;
        let mut id_changes = [(0i32, BlockState::AIR, BlockState::AIR); 16];
        let mut id_change_len = 0usize;

        for (sec_idx, sec_mask) in [(sec0, sec0_mask), (sec0 + 1, sec1_mask)] {
            if sec_mask == 0 {
                continue;
            }
            let sec_base_y = min_y + (sec_idx as i32) * 16;
            let section = &mut self.sections[sec_idx];
            let mut non_air = section.non_air;
            let mut fluids = section.fluids;
            let mut random_blocks = section.random_blocks;
            let sec_matched = section.blocks.replace_column_bits(
                col_xz,
                sec_base_y,
                sec_mask,
                height_independent,
                &mut pick,
                |ly, old, new| {
                    changed = true;
                    let old_data = old.data();
                    let new_data = new.data();
                    let old_solid = !old_data.is_air();
                    let new_solid = !new_data.is_air();
                    non_air = non_air + u16::from(new_solid) - u16::from(old_solid);
                    fluids = fluids + u16::from(new_solid && !new_data.fluid.is_empty())
                        - u16::from(old_solid && !old_data.fluid.is_empty());
                    random_blocks = random_blocks + u16::from(new_data.takes_random_ticks())
                        - u16::from(old_data.takes_random_ticks());
                    section.portals =
                        section.portals + u16::from(is_portal(new)) - u16::from(is_portal(old));
                    let wy = sec_base_y + ly as i32;
                    let old_flags = heightmap_flags(old_data);
                    let new_flags = heightmap_flags(new_data);
                    if old_flags != new_flags {
                        height_updates[height_update_len] = (wy, old_flags, new_flags);
                        height_update_len += 1;
                    }
                    if old.block() != new.block() {
                        id_changes[id_change_len] = (wy, old, new);
                        id_change_len += 1;
                    }
                },
            );
            section.non_air = non_air;
            section.fluids = fluids;
            section.random_blocks = random_blocks;
            matched |= sec_matched;
        }
        if changed {
            self.dirty = true;
            for &(wy, old_flags, new_flags) in &height_updates[..height_update_len] {
                self.update_heightmaps(x, wy, z, old_flags, new_flags);
            }
            for &(wy, old, new) in &id_changes[..id_change_len] {
                on_block_change(self, wy, old, new);
            }
        }
        (matched, changed)
    }

    /// As [`Self::height`] for the surface (0) or ocean floor (1), from the
    /// frozen worldgen heightmaps where the chunk has them.
    pub fn worldgen_height(&self, kind: usize, x: usize, z: usize) -> i32 {
        match &self.generation {
            Some(proto) => self.min_y() + i32::from(proto.heightmaps[kind].get(x, z)),
            None => self.height(kind, x, z),
        }
    }

    /// The biome of the block at chunk-local `x` and `z` and world `y`. A
    /// `y` past either end of the dimension reads the nearest block.
    pub fn biome(&self, x: usize, y: i32, z: usize) -> u16 {
        let local_y = (y.clamp(self.min_y(), self.max_y() - 1) - self.min_y()) as usize;
        self.sections[local_y >> 4]
            .biomes
            .get(section_index(x, local_y & 15, z))
    }

    /// Every section's biomes, as clients read them.
    pub fn encode_biomes(&self) -> bytes::Bytes {
        let mut out = BytesMut::new();
        for section in &self.sections {
            section.biomes.write(&mut out);
        }
        out.freeze()
    }

    /// Checks every section palette once for any of `blocks`, returning whether
    /// each block appears anywhere in the chunk.
    pub(super) fn has_any_blocks<const N: usize>(
        &self,
        blocks: [glowberry_data::BlockId; N],
    ) -> [bool; N] {
        let mut found = [false; N];
        for held in &self.sections {
            held.blocks.any_state(|state| {
                let id = state.block();
                let mut all = true;
                for i in 0..N {
                    if !found[i] {
                        if id == blocks[i] {
                            found[i] = true;
                        } else {
                            all = false;
                        }
                    }
                }
                all
            });
            if found.iter().all(|&f| f) {
                break;
            }
        }
        found
    }

    /// Only sections whose palette lists the block are searched.
    pub(super) fn block_positions(
        &self,
        pos: ChunkPos,
        block: glowberry_data::BlockId,
        mut found: impl FnMut(BlockPos),
    ) {
        let matches = |state: BlockState| state.block() == block;
        for (section, held) in self.sections.iter().enumerate() {
            if !held.blocks.any_state(matches) {
                continue;
            }
            let bottom = self.min_y() + (section as i32) * 16;
            for index in 0..4096 {
                let (x, y, z) = (index & 15, bottom + (index >> 8) as i32, (index >> 4) & 15);
                if matches(self.block(x, y, z)) {
                    found(BlockPos::new(
                        pos.x * 16 + x as i32,
                        y,
                        pos.z * 16 + z as i32,
                    ));
                }
            }
        }
    }

    #[inline]
    pub fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        let local_y = (y - self.min_y()) as usize;
        self.sections[local_y >> 4]
            .blocks
            .get(section_index(x, local_y & 15, z))
    }

    /// Whether a section overlapping these inclusive heights might contain a match.
    pub fn may_have_block(&self, low: i32, high: i32, wanted: impl Fn(BlockState) -> bool) -> bool {
        let section = |y: i32| (y >> 4) - (self.min_y() >> 4);
        let last = section(high).min(self.sections.len() as i32 - 1);
        (section(low).max(0)..=last)
            .any(|i| self.sections[i as usize].blocks.may_have_state(&wanted))
    }

    /// Whether a section between two heights has any fluid, from its count alone.
    pub fn holds_fluid(&self, low: i32, high: i32) -> bool {
        let section = |y: i32| ((y - self.min_y()) >> 4).max(0) as usize;
        let last = section(high).min(self.sections.len() - 1);
        (section(low)..=last).any(|i| self.sections[i].fluids != 0)
    }

    pub fn block_entities(&self) -> &[BlockEntity] {
        &self.block_entities
    }

    pub fn block_entity(&self, pos: LocalPos) -> Option<&BlockEntity> {
        block_entity::find(&self.block_entities, pos)
    }

    pub fn block_entity_mut(&mut self, pos: LocalPos) -> Option<&mut BlockEntity> {
        let entity = block_entity::find_mut(&mut self.block_entities, pos)?;
        self.dirty = true;
        Some(entity)
    }

    /// The NBT of a spawner of this kind, to read.
    pub(super) fn ticker_nbt(
        &self,
        pos: LocalPos,
        kind: TickerKind,
    ) -> Option<&glowberry_nbt::Compound> {
        match &self.block_entity(pos)?.data {
            BlockEntityData::Unmodelled(nbt) if TickerKind::of(nbt) == Some(kind) => Some(nbt),
            _ => None,
        }
    }

    /// The NBT of a spawner of this kind, to change, marking the chunk for saving.
    pub(super) fn ticker_nbt_mut(
        &mut self,
        pos: LocalPos,
        kind: TickerKind,
    ) -> Option<&mut glowberry_nbt::Compound> {
        self.dirty |= self.ticker_nbt(pos, kind).is_some();
        self.ticker_nbt_quietly(pos, kind)
    }

    /// The same, without marking the chunk.
    pub(super) fn ticker_nbt_quietly(
        &mut self,
        pos: LocalPos,
        kind: TickerKind,
    ) -> Option<&mut glowberry_nbt::Compound> {
        match &mut block_entity::find_mut(&mut self.block_entities, pos)?.data {
            BlockEntityData::Unmodelled(nbt) if TickerKind::of(nbt) == Some(kind) => Some(nbt),
            _ => None,
        }
    }

    pub(super) fn tick_furnace(&mut self, pos: LocalPos) -> Option<block_entity::furnace::Tick> {
        let furnace = block_entity::find_mut(&mut self.block_entities, pos)?.as_furnace_mut()?;
        let change = furnace.tick();
        self.dirty |= change.changed;
        Some(change)
    }

    /// Points the furnaces at the recipes in use now. None of that is saved,
    /// so the chunk isn't marked changed.
    pub(super) fn refresh_recipes(&mut self) {
        for entity in &mut self.block_entities {
            if let BlockEntityData::Furnace(furnace) = &mut entity.data {
                furnace.refresh_recipe();
            }
        }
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

    /// Rebuilds the selected heightmaps from the blocks.
    pub fn prime_heightmaps(&mut self, which: [bool; 4]) {
        self.prime_heightmaps_with(which, heightmap_mask);
    }

    /// [`Self::prime_heightmaps`] with the per-state predicates supplied, so
    /// a test can give an air state heightmap flags. Sections that are all
    /// air are only skipped when none of their states count for a heightmap.
    fn prime_heightmaps_with(&mut self, which: [bool; 4], mask_of: impl Fn(BlockState) -> u8) {
        let mut init_found = 0u8;
        for (kind, &wanted) in which.iter().enumerate() {
            if !wanted {
                init_found |= 1 << kind;
            }
        }
        if init_found == 0b1111 {
            return;
        }
        let matters = |section: &Section| {
            section.non_air > 0 || section.blocks.any_state(|s| mask_of(s) != 0)
        };
        // No section to scan still falls through to zeroing each column, so
        // the unused bits of the saved words stay as they were.
        let scan_to = self
            .sections
            .iter()
            .rposition(matters)
            .map_or(0, |top| top + 1);
        for z in 0..16 {
            for x in 0..16 {
                let mut found = init_found;
                let col_xz = (z << 4) | x;
                'sections: for section_idx in (0..scan_to).rev() {
                    let section = &self.sections[section_idx];
                    if !matters(section) {
                        continue;
                    }
                    let base_y = (section_idx * 16) as u16;
                    match &section.blocks {
                        Blocks::Uniform(state) => {
                            let mask = mask_of(*state) & !found;
                            if mask != 0 {
                                let h = base_y + 16;
                                for (kind, map) in self.heightmaps.iter_mut().enumerate() {
                                    if mask & (1 << kind) != 0 {
                                        map.set(x, z, h);
                                    }
                                }
                                found |= mask;
                                if found == 0b1111 {
                                    break 'sections;
                                }
                            }
                        }
                        Blocks::Packed(_) | Blocks::Sparse(_) => {
                            for ly in (0..16).rev() {
                                let state = section.blocks.get((ly << 8) | col_xz);
                                let mask = mask_of(state) & !found;
                                if mask != 0 {
                                    let h = base_y + ly as u16 + 1;
                                    for (kind, map) in self.heightmaps.iter_mut().enumerate() {
                                        if mask & (1 << kind) != 0 {
                                            map.set(x, z, h);
                                        }
                                    }
                                    found |= mask;
                                    if found == 0b1111 {
                                        break 'sections;
                                    }
                                }
                            }
                        }
                    }
                }
                let missing = !found & 0b1111;
                if missing != 0 {
                    for (kind, map) in self.heightmaps.iter_mut().enumerate() {
                        if missing & (1 << kind) != 0 {
                            map.set(x, z, 0);
                        }
                    }
                }
            }
        }
    }
}

impl LitChunk for Chunk {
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

    fn uniform_block(&self, section: usize) -> Option<BlockState> {
        match self.sections[section].blocks {
            Blocks::Uniform(state) => Some(state),
            Blocks::Packed(_) | Blocks::Sparse(_) => None,
        }
    }

    fn for_each_emitter(&self, section: usize, _bottom: i32, visit: impl FnMut(usize, u8)) {
        self.sections[section]
            .blocks
            .for_each_nonzero(|state| state.data().light_emission, visit);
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
            chunk.heightmaps[index].packed(chunk.sections.len(), |words| {
                out.put_varint(words.len() as i32);
                words.iter().for_each(|&w| out.put_u64(w));
            });
        }

        let light = chunk
            .light
            .packet_data([chunk.light.height().light_mask(); 2]);
        let sections_len: usize = chunk
            .sections
            .iter()
            .map(|section| 4 + section.blocks.wire_len() + section.biomes.wire_len())
            .sum();

        // Without block entities the rest of the packet has a known size.
        // Otherwise let the buffer grow for their variable NBT as usual.
        let tail = if chunk.block_entities.is_empty() {
            1 + light.wire_len()
        } else {
            0
        };
        out.reserve(varint_len(sections_len as i32) + sections_len + tail);
        out.put_varint(sections_len as i32);
        let start = out.len();
        for section in &chunk.sections {
            out.put_u16(section.non_air);
            out.put_u16(section.fluids);
            section.blocks.write(out);
            // 26.4: Finished sections send one biome per block.
            section.biomes.write(out);
        }
        debug_assert_eq!(out.len() - start, sections_len);
        block_entity::write_chunk_block_entities(&chunk.block_entities, out);
        light.write_light(out);
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::block;

    use super::*;

    #[test]
    fn chunk_packet_matches_buffered_sections() {
        // One, two and three byte section lengths, including a global palette.
        for sizes in [&[1usize][..], &[17], &[1, 2, 128, 256, 257]] {
            let mut chunk = Chunk::empty_in(Height::new(0, sizes.len()));
            if sizes.len() > 1 {
                let pos = LocalPos::from_block(BlockPos::new(0, 0, 0)).unwrap();
                chunk.set_block_entity(pos, BlockEntityData::EndPortal);
            }
            let mut sections = BytesMut::new();
            for (section, &size) in chunk.sections.iter_mut().zip(sizes) {
                let blocks = std::array::from_fn(|i| BlockState(16384 - (i % size) as u16));
                let biomes = std::array::from_fn(|i| (i % size.min(5)) as u16);
                *section =
                    Section::new(Blocks::from_entries(&blocks), Biomes::from_entries(&biomes));
                sections.put_u16(section.non_air);
                sections.put_u16(section.fluids);
                section.blocks.write(&mut sections);
                section.biomes.write(&mut sections);
            }
            let mut expected = BytesMut::new();
            expected.put_varint(sections.len() as i32);
            expected.put_slice(&sections);
            block_entity::write_chunk_block_entities(&chunk.block_entities, &mut expected);
            expected.put_bytes(0, 6);

            let packet = ChunkPacket {
                pos: ChunkPos { x: 0, z: 0 },
                chunk: &chunk,
            };
            let mut actual = BytesMut::new();
            packet.write(&mut actual);
            let map_bytes = chunk.heightmaps[0].packed(sizes.len(), size_of_val);
            let header = 9 + CLIENT_HEIGHTMAPS.len() * (2 + map_bytes);
            assert_eq!(&actual[header..], &expected[..]);
        }
    }

    #[test]
    fn find_blocks_matches_an_ordered_scan() {
        let mut chunk = Chunk::empty_in(Height::new(-32, 4));
        // Leave a stale match below the local palette and force global ids above it.
        chunk.set_block(1, -32, 2, block::BARREL);
        chunk.set_block(1, -32, 2, block::AIR);
        for i in 0..256 {
            chunk.set_block(i & 15, 0, i >> 4, BlockState(i as u16 + 1));
        }
        chunk.set_block(15, -1, 15, block::BARREL);
        chunk.set_block(0, 0, 0, block::BARREL);

        crate::checks::compare(
            0..8,
            |rng| {
                (0..24)
                    .map(|_| {
                        (
                            rng.below(16) as usize,
                            rng.below(32) as i32 - 16,
                            rng.below(16) as usize,
                        )
                    })
                    .collect()
            },
            |_| vec![],
            |positions| {
                let mut chunk = chunk.clone();
                for &(x, y, z) in positions {
                    chunk.set_block(x, y, z, block::BARREL);
                }
                let wanted = |state| state == block::BARREL;
                for range in [-33..=32, -17..=0, -16..=-1, -1..=-1, -1..=0, 0..=15, -7..=3] {
                    let mut expected = Vec::new();
                    for y in (chunk.min_y()..chunk.max_y()).filter(|y| range.contains(y)) {
                        for z in 0..16 {
                            for x in 0..16 {
                                if wanted(chunk.block(x, y, z)) {
                                    expected.push((x, y, z));
                                }
                            }
                        }
                    }
                    let mut found = Vec::new();
                    chunk.find_blocks(range.clone(), wanted, |x, y, z| found.push((x, y, z)));
                    assert_eq!(found, expected, "{range:?}");
                }
                Ok(())
            },
        );
    }

    #[test]
    fn column_writes_match_single_blocks_across_section_and_palette_boundaries() {
        use glowberry_terrain::random::{Rng, Xoroshiro};

        let mut rng = Xoroshiro::from_seed(42);
        for palette_size in [1, 16, 256] {
            for base in [MIN_Y - 9, MIN_Y, -7, 15, 311, 320] {
                let mut start = Chunk::empty();
                // Leave the target column clear. The first replacement grows
                // a full local palette to five bits or to global state ids.
                let bottom = base.clamp(MIN_Y, 319) & !15;
                for i in 1..palette_size {
                    start.set_block(i & 15, bottom, i >> 4, BlockState(i as u16));
                }
                let chest_y = base + 12;
                if (MIN_Y..320).contains(&chest_y) && chest_y >= bottom + 16 {
                    start.set_block(0, chest_y, 0, block::CHEST);
                    let pos = LocalPos::from_block(BlockPos::new(0, chest_y, 0)).unwrap();
                    start.set_block_entity(pos, BlockEntityData::Unmodelled(Box::default()));
                }
                start.freeze_worldgen_heightmaps();
                start.dirty = false;
                for case in 0..12 {
                    let mask = match case {
                        0 => u16::MAX,
                        1 => 0,
                        _ => rng.next_int() as u16,
                    };
                    let mut expected = start.clone();
                    let mut actual = start.clone();
                    let mut reads = [block::STONE; 16];
                    actual.read_column(0, 0, base, mask, &mut reads);
                    let mut matched = false;
                    let mut changed = false;
                    let mut slow_rng = Xoroshiro::from_seed(case);
                    let mut fast_rng = Xoroshiro::from_seed(case);
                    let pick = |rng: &mut Xoroshiro, old, y: i32| {
                        if case == 0 {
                            return Some(block::GRASS_BLOCK);
                        }
                        match (rng.next_int_below(6) + y).rem_euclid(6) {
                            0 => None,
                            1 => Some(old),
                            2 => Some(block::WATER),
                            3 => Some(block::OAK_LEAVES),
                            4 => Some(block::AIR),
                            _ => Some(block::GRASS_BLOCK),
                        }
                    };
                    for (bit, read) in reads.into_iter().enumerate() {
                        let y = base + bit as i32;
                        if mask & (1 << bit) == 0 {
                            assert_eq!(read, block::STONE);
                        } else if !(MIN_Y..320).contains(&y) {
                            assert_eq!(read, block::AIR);
                        } else {
                            let old = expected.block(0, y, 0);
                            assert_eq!(read, old);
                            if let Some(next) = pick(&mut slow_rng, old, y) {
                                matched = true;
                                changed |= expected.set_block(0, y, 0, next) != next;
                                if old.block() != next.block() {
                                    expected.remove_block_entity(
                                        LocalPos::from_block(BlockPos::new(0, y, 0)).unwrap(),
                                    );
                                }
                            }
                        }
                    }
                    let result = actual.replace_column(
                        0,
                        0,
                        base,
                        mask,
                        case == 0,
                        |old, y| pick(&mut fast_rng, old, y),
                        |chunk, y, _, _| {
                            chunk.remove_block_entity(
                                LocalPos::from_block(BlockPos::new(0, y, 0)).unwrap(),
                            );
                        },
                    );
                    assert_eq!(result, (matched, changed));
                    assert_eq!(fast_rng.next_long(), slow_rng.next_long());
                    assert_eq!(actual.dirty, expected.dirty);
                    assert_eq!(actual.block_entities.len(), expected.block_entities.len());
                    expected.prime_heightmaps([true; 4]);
                    assert_eq!(actual.heightmaps, expected.heightmaps);
                    for (a, b) in actual.sections.iter().zip(&expected.sections) {
                        let counts =
                            |s: &Section| (s.non_air, s.fluids, s.random_blocks, s.portals);
                        assert_eq!(counts(a), counts(b));
                        let disk = b.blocks.to_disk();
                        a.blocks.for_disk(|palette, words| {
                            assert_eq!(palette, disk.palette);
                            assert_eq!(words, disk.data.as_deref());
                        });
                    }
                    let floor = expected.worldgen_height(1, 0, 0);
                    for y in [floor - 1, floor, floor + 1] {
                        assert_eq!(
                            actual.any_worldgen_ocean_floor_at_least(0, 1, 0, 1, y),
                            floor >= y
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn short_heightmaps_on_the_wire() {
        for (sections, bits, length) in [(1, 5, 22), (15, 8, 32)] {
            let mut chunk = Chunk::empty_in(Height::new(0, sections));
            let height = (sections * 16) as i32;
            chunk.set_block(15, height - 1, 15, block::STONE);
            let mut bytes = BytesMut::new();
            ChunkPacket {
                pos: ChunkPos { x: 0, z: 0 },
                chunk: &chunk,
            }
            .write(&mut bytes);
            let mut reader = glowberry_protocol::Reader::new(&bytes[8..]);
            assert_eq!(reader.varint().unwrap(), CLIENT_HEIGHTMAPS.len() as i32);
            for index in CLIENT_HEIGHTMAPS {
                assert_eq!(reader.varint().unwrap(), HEIGHTMAPS[index].1);
                assert_eq!(reader.varint().unwrap(), length);
                for _ in 1..length {
                    assert_eq!(reader.i64().unwrap(), 0);
                }
                assert_eq!(
                    reader.i64().unwrap() as u64,
                    (height as u64) << ((255 % (64 / bits)) * bits)
                );
            }
        }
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

    #[test]
    fn air_like_state_that_blocks_motion_counts() {
        // State 0 stands in for a mod's air-like state with heightmap flags.
        let mut chunk = Chunk::empty();
        chunk.prime_heightmaps_with([true; 4], |s| if s == BlockState(0) { 0b0100 } else { 0 });
        let top = (chunk.sections.len() * 16) as u16;
        assert_eq!(chunk.heightmaps[2].get(0, 0), top);
        assert_eq!(chunk.heightmaps[0].get(0, 0), 0);
    }

    #[test]
    fn empty_chunk_keeps_unused_heightmap_bits() {
        let mut chunk = Chunk::empty();
        chunk.heightmaps[0].0[0] |= 1 << 63;
        chunk.prime_heightmaps([true; 4]);
        assert_eq!(chunk.heightmaps[0].0[0] >> 63, 1);
        assert_eq!(chunk.heightmaps[0].get(0, 0), 0);
    }
}

#[cfg(test)]
mod counts;
