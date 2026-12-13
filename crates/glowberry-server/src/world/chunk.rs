//! A 16 block wide column of sections, plus its heightmaps and light.

use bytes::{BufMut, BytesMut};
use glowberry_data::{BlockState, block, packets::play::clientbound};
use glowberry_light::{ChunkLight, Height, LitChunk};
use glowberry_protocol::{
    Clientbound, WriteExt, packets::block::BlockPos, packets::play::LightData,
};

use crate::block_entity::{self, BlockEntity, BlockEntityData, LocalPos};

use super::{
    palette::{Biomes, Blocks, section_index},
    scheduled::ChunkTicks,
    storage::Retained,
};

/// Overworld height. A chunk of another dimension carries its own extent
/// in its light (see [`Chunk::min_y`]).
pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const SECTIONS: usize = (HEIGHT / 16) as usize;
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
    random_blocks: u16,
}

impl Section {
    pub fn new(blocks: Blocks, biomes: Biomes) -> Self {
        let mut section = Self {
            blocks,
            biomes,
            non_air: 0,
            fluids: 0,
            random_blocks: 0,
        };
        section.blocks.count(|state, count| {
            let data = state.data();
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
    }

    /// A generated section, from its block states and its block biomes.
    pub fn from_terrain(states: &[u16; 4096], biomes: &glowberry_terrain::BlockBiomes) -> Self {
        let (blocks, non_air, fluids, random_blocks) = Blocks::from_states_counted(states);
        let biomes = match biomes {
            glowberry_terrain::BlockBiomes::Uniform(biome) => Biomes::Uniform(*biome),
            glowberry_terrain::BlockBiomes::Mixed(biomes) => Biomes::from_entries(biomes),
        };
        Self {
            blocks,
            biomes,
            non_air,
            fluids,
            random_blocks,
        }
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
/// the bottom of the dimension. Nine bits cover every vanilla dimension. Packed the way both the disk and the client expect it.
#[derive(Clone, PartialEq, Debug)]
pub struct Heightmap(pub [u64; HEIGHTMAP_WORDS]);

impl Heightmap {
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
}

#[derive(Clone)]
pub(super) struct GenerationData {
    /// The surface and ocean floor heightmaps as terrain left them.
    pub heightmaps: [Heightmap; 2],
    pub post_processing: Vec<LocalPos>,
    /// Each section's biome per 4 by 4 by 4 cell, in YZX order, for a save
    /// before the chunk is finished: vanilla zooms a neighbour's edge from
    /// them. `None` for a chunk read back without them.
    pub noise_biomes: Option<Box<[[u16; 64]]>>,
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
    /// The save under way has yet to copy this chunk, which is still as the
    /// save's tick left it (see `chunks.rs`).
    pub(super) awaits_save: bool,
    /// The last save needs another write if it stored a running hopper cooldown.
    pub(super) saved_hopper_cooldowns_at: Option<i64>,
}

impl Chunk {
    /// An empty overworld chunk.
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
            awaits_save: false,
            saved_hopper_cooldowns_at: None,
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
                        Blocks::Packed(_) => {
                            let blocks = &generated.sections[section_idx].blocks;
                            for ly in (0..16).rev() {
                                let raw = blocks[(ly << 8) | col_xz];
                                if raw == 0 {
                                    continue;
                                }
                                let mask = heightmap_mask(BlockState(raw)) & !found;
                                if mask != 0 {
                                    let h = base_y + ly as u16 + 1;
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
            post_processing: Vec::new(),
            noise_biomes: Some(generated.sections.iter().map(|s| s.biomes).collect()),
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
            awaits_save: false,
            saved_hopper_cooldowns_at: None,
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

    /// Whether blocks, light, pending tick delays or running hopper cooldowns
    /// changed since the last save.
    pub fn is_unsaved(&self, time: i64) -> bool {
        self.dirty
            || self.light.is_unsaved()
            || self
                .ticks
                .as_deref()
                .is_some_and(|ticks| ticks.has_elapsed(time))
            || self.hopper_cooldowns_changed(time)
    }

    /// Whether blocks, light, pending tick delays or running hopper cooldowns
    /// changed since the last save, clearing them against `time`.
    pub fn needs_saving(&mut self, time: i64) -> bool {
        let light = self.light.take_unsaved();
        let ticks = self
            .ticks
            .as_deref_mut()
            .is_some_and(|ticks| ticks.take_elapsed(time));
        let changed =
            std::mem::take(&mut self.dirty) | light | ticks | self.hopper_cooldowns_changed(time);
        if changed {
            // A deadline stays fixed as the clock advances. Only chunks whose
            // last write included a running cooldown need saving again for it.
            self.saved_hopper_cooldowns_at = self
                .block_entities
                .iter()
                .filter_map(BlockEntity::as_storage)
                .any(|store| {
                    store.kind == block_entity::StorageKind::Hopper && store.cooldown_running(time)
                })
                .then_some(time);
        }
        changed
    }

    fn hopper_cooldowns_changed(&self, time: i64) -> bool {
        self.saved_hopper_cooldowns_at
            .is_some_and(|saved| saved != time)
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
    /// `wanted` accepts in the sections spanning `y_range`. A section whose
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
            if bottom + 15 < *y_range.start()
                || bottom > *y_range.end()
                || !section.blocks.any_state(&wanted)
            {
                continue;
            }
            for y in bottom.max(*y_range.start())..=(bottom + 15).min(*y_range.end()) {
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

    pub(super) fn bubble_bases<'a>(
        &'a self,
        rules: &'a crate::block::Rules,
    ) -> impl Iterator<Item = (usize, i32, usize)> + 'a {
        self.sections
            .iter()
            .enumerate()
            .filter(|(_, section)| {
                section
                    .blocks
                    .any_state(|state| rules.bubble_base(state).is_some())
            })
            .flat_map(move |(section, _)| {
                let bottom = self.min_y() + (section as i32) * 16;
                (0..4096).filter_map(move |index| {
                    let (x, y, z) = (index & 15, bottom + (index >> 8) as i32, (index >> 4) & 15);
                    (rules.bubble_base(self.block(x, y, z)).is_some()
                        && self.block(x, y + 1, z) == block::WATER)
                        .then_some((x, y, z))
                })
            })
    }

    pub fn random_block_sections(&self) -> u32 {
        self.sections
            .iter()
            .enumerate()
            .fold(0, |mask, (index, section)| {
                mask | (u32::from(section.has_random_blocks()) << index)
            })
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
        self.generation = Some(Box::new(GenerationData {
            heightmaps: [surface.clone(), floor.clone()],
            post_processing: Vec::new(),
            noise_biomes: None,
        }));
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

    pub fn block_entity(&self, pos: LocalPos) -> Option<&BlockEntity> {
        block_entity::find(&self.block_entities, pos)
    }

    pub fn block_entity_mut(&mut self, pos: LocalPos) -> Option<&mut BlockEntity> {
        let entity = block_entity::find_mut(&mut self.block_entities, pos)?;
        self.dirty = true;
        Some(entity)
    }

    /// A spawner's NBT, to read.
    pub(super) fn spawner_nbt(&self, pos: LocalPos) -> Option<&glowberry_nbt::Compound> {
        match &self.block_entity(pos)?.data {
            BlockEntityData::Unmodelled(nbt) if block_entity::is_spawner(nbt) => Some(nbt),
            _ => None,
        }
    }

    /// A spawner's NBT, to change, marking the chunk for saving.
    pub(super) fn spawner_nbt_mut(
        &mut self,
        pos: LocalPos,
    ) -> Option<&mut glowberry_nbt::Compound> {
        match &mut block_entity::find_mut(&mut self.block_entities, pos)?.data {
            BlockEntityData::Unmodelled(nbt) if block_entity::is_spawner(nbt) => {
                self.dirty = true;
                Some(nbt)
            }
            _ => None,
        }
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
                        Blocks::Packed(packed) => {
                            for ly in (0..16).rev() {
                                let state = packed.get((ly << 8) | col_xz);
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
            Blocks::Packed(_) => None,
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
            // 26.4: Finished sections send one biome per block.
            section.biomes.write(&mut sections);
        }
        out.put_varint(sections.len() as i32);
        out.put_slice(&sections);

        block_entity::write_chunk_block_entities(&chunk.block_entities, out);

        chunk
            .light
            .packet_data([chunk.light.height().light_mask(); 2])
            .write_light(out);
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::block;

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
