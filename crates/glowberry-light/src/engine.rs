//! Spreading and removing light across loaded chunks.
//!
//! Work is queued as chunks arrive and blocks change, then [`Relighter::drain`]
//! settles it all at once, normally once per tick:
//!
//! 1. Chunks around the work have any implied sky made concrete, so every
//!    level the passes read is real.
//! 2. Arriving chunks and changed blocks are seeded. A changed voxel drops to
//!    what it emits itself (or 15 if it sees the open sky) and queues its old
//!    level for removal; a column whose open-sky top moved does the same for
//!    each voxel between the old and new top.
//! 3. The removal pass clears every neighbour that may have been lit through
//!    a removed level: anything dimmer than it. Anything as bright or brighter
//!    lit itself independently and is queued to spread again.
//! 4. Unsettled faces between saved chunks seed light in both directions.
//!    Then the spreading pass runs from 15 down. Since every step costs at
//!    least one level, a voxel's level is final by the time its bucket is reached.
//! 5. Stored sections are trimmed, layers compacted, and the sections that
//!    changed are recorded for light update packets.

use glowberry_data::BlockState;

use crate::{
    BorderFaces, Channel, ChunkLight, Height, SectionLight,
    border::FaceSection,
    chunk::{bits, local_index, mask_range},
    occlusion,
};

/// A chunk the engine can light. The server implements this over its own chunks.
pub trait LitChunk {
    /// The block at chunk-local `x` and `z` and world `y`, inside the world.
    fn block(&self, x: usize, y: i32, z: usize) -> BlockState;
    /// Whether a section of blocks (0 is the lowest) is all air.
    fn is_section_empty(&self, section: usize) -> bool;
    /// Whether a section may hold a block that emits light. False positives
    /// only cost a scan.
    fn may_emit_light(&self, section: usize) -> bool;
    /// If a section holds a single block state everywhere, returns it.
    fn uniform_block(&self, _section: usize) -> Option<BlockState> {
        None
    }
    /// Calls `visit(local, emission)` for each light-emitting block in `section`.
    fn for_each_emitter(&self, _section: usize, bottom: i32, mut visit: impl FnMut(usize, u8)) {
        for local in 0..4096 {
            let (cx, cz, y) = (local & 15, (local >> 4) & 15, bottom + (local >> 8) as i32);
            let emission = self.block(cx, y, cz).data().light_emission;
            if emission > 0 {
                visit(local, emission);
            }
        }
    }
    fn light(&self) -> &ChunkLight;
    fn light_mut(&mut self) -> &mut ChunkLight;
}

/// The loaded chunks, by chunk coordinates. A chunk that isn't here blocks
/// light and has nothing stored for it.
pub trait LightWorld {
    type Chunk: LitChunk;
    fn chunk(&self, x: i32, z: i32) -> Option<&Self::Chunk>;
    /// A chunk whose light is about to change.
    fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Self::Chunk>;
    /// A chunk to change, if the world has nothing to do before it does.
    /// A world that copies a chunk before its first change answers `None`
    /// for one it has yet to copy. The engine then reads that chunk with
    /// [`Self::chunk`] and asks for it with [`Self::chunk_mut`] only once a
    /// level in it has to change.
    fn chunk_mut_ready(&mut self, x: i32, z: i32) -> Option<&mut Self::Chunk> {
        self.chunk_mut(x, z)
    }
    /// A chunk's light, for the engine's own bookkeeping: its work area,
    /// the blocks it last saw (which sections hold any, where each column
    /// opens to the sky), which layers are stored or concrete and which
    /// sections to report.
    /// That decides how the light is held and written out, never what a
    /// level is, so a world that copies a chunk before it changes can
    /// leave the copy out here.
    fn light_scratch(&mut self, x: i32, z: i32) -> Option<&mut ChunkLight> {
        self.chunk_mut(x, z).map(LitChunk::light_mut)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Direction {
    pub(crate) const ALL: [Direction; 6] = [
        Direction::Down,
        Direction::Up,
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
    ];

    const HORIZONTAL: [Direction; 4] = [
        Direction::West,
        Direction::East,
        Direction::North,
        Direction::South,
    ];
    const ALL_BITS: u8 = (1 << Self::ALL.len()) - 1;

    fn bit(self) -> u8 {
        1 << self as u8
    }

    fn face_bit(self) -> u8 {
        match self {
            Direction::North => 1,
            Direction::South => 2,
            Direction::West => 4,
            Direction::East => 8,
            _ => unreachable!(),
        }
    }

    /// 0 for x, 1 for y, 2 for z.
    pub(crate) fn axis(self) -> usize {
        match self {
            Direction::Down | Direction::Up => 1,
            Direction::North | Direction::South => 2,
            Direction::West | Direction::East => 0,
        }
    }

    pub(crate) fn is_positive(self) -> bool {
        matches!(self, Direction::Up | Direction::South | Direction::East)
    }

    pub(crate) fn opposite(self) -> Direction {
        match self {
            Direction::Down => Direction::Up,
            Direction::Up => Direction::Down,
            Direction::North => Direction::South,
            Direction::South => Direction::North,
            Direction::West => Direction::East,
            Direction::East => Direction::West,
        }
    }

    /// Local coordinates on a horizontal face.
    pub(crate) fn face_column(self, along: usize) -> (usize, usize) {
        match self {
            Direction::North => (along, 0),
            Direction::South => (along, 15),
            Direction::West => (0, along),
            Direction::East => (15, along),
            _ => unreachable!(),
        }
    }

    fn step(self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        match self {
            Direction::Down => [x, y - 1, z],
            Direction::Up => [x, y + 1, z],
            Direction::North => [x, y, z - 1],
            Direction::South => [x, y, z + 1],
            Direction::West => [x - 1, y, z],
            Direction::East => [x + 1, y, z],
        }
    }
}

/// A queued voxel and the level it had when queued.
#[derive(Clone, Copy, Debug)]
struct Entry {
    x: i32,
    z: i32,
    y: i16,
    level: u8,
    directions: u8,
}

impl Entry {
    fn new(pos: [i32; 3], level: u8) -> Self {
        Self::towards(pos, level, Direction::ALL_BITS)
    }

    fn towards([x, y, z]: [i32; 3], level: u8, directions: u8) -> Self {
        Self {
            x,
            z,
            y: y as i16,
            level,
            directions,
        }
    }

    fn pos(self) -> [i32; 3] {
        [self.x, i32::from(self.y), self.z]
    }
}

/// What removing a level does to a voxel beside it.
#[derive(Clone, Copy)]
enum Removal {
    /// It is lit independently, and spreads again over what was cleared.
    Respread(u8),
    /// It was lit through the removed level, and drops from `level` to the
    /// `base` it has on its own.
    Clear { index: usize, level: u8, base: u8 },
}

/// Queues and scratch space, reused so a steady state allocates nothing.
pub struct Relighter {
    height: Height,
    loads: Vec<[i32; 2]>,
    edits: Vec<[i32; 3]>,
    /// Levels to remove, per channel.
    removals: [Vec<Entry>; 2],
    /// Levels to spread, per channel, bucketed by level.
    spreads: [[Vec<Entry>; 16]; 2],
    /// Chunks touched by this drain.
    area: Vec<[i32; 2]>,
    /// Chunks lit from scratch this drain. Nobody has them yet, so nothing
    /// they report is sent.
    fresh: Vec<[i32; 2]>,
    /// Pre-lit chunks that also received block edits before their first drain,
    /// so layers cleared back to zero drop their `written` bit.
    edited_prelit: Vec<[i32; 2]>,
    /// Cross-chunk spread steps deferred until the end of the current level bucket.
    across_spread: Vec<(Direction, [i32; 3], BlockState, bool)>,
    /// Reusable buffer for collecting light-emitting blocks in one section.
    emitters: Vec<(usize, u8)>,
    /// Sections that may no longer need storing once the passes are done.
    trims: Vec<([i32; 2], u64)>,
    /// Changed sections reported for other chunks than the one written.
    reports: Vec<([i32; 2], Channel, u64)>,
    /// Undo log for temporary neighbour mutations during [`Self::prelight_region`].
    prelight_undo: Vec<(u8, u8, u8, u16, u8)>,
    recording_prelight_undo: bool,
    /// Chunks with changed sections waiting to be taken.
    /// Faces checked during the current drain, recorded after spreading so a
    /// chunk copied before its light changes keeps its old mask.
    settled: Vec<([i32; 2], u8)>,
    changed: Vec<[i32; 2]>,
}

impl Relighter {
    pub fn new(height: Height) -> Self {
        Self {
            height,
            loads: Vec::new(),
            edits: Vec::new(),
            removals: Default::default(),
            spreads: Default::default(),
            area: Vec::new(),
            fresh: Vec::new(),
            edited_prelit: Vec::new(),
            across_spread: Vec::new(),
            emitters: Vec::new(),
            trims: Vec::new(),
            reports: Vec::new(),
            prelight_undo: Vec::new(),
            recording_prelight_undo: false,
            settled: Vec::new(),
            changed: Vec::new(),
        }
    }

    pub fn height(&self) -> Height {
        self.height
    }

    /// Lights a single chunk's interior in isolation (suitable for a worker
    /// thread). When the chunk later joins a [`LightWorld`], [`Self::drain`]
    /// settles only its four horizontal faces and any intervening edits.
    pub fn prelight<C: LitChunk>(&mut self, chunk: &mut C) {
        let height = self.height;
        let min_light_y = height.min_light_y();
        let non_empty = non_empty_sections(chunk, height);
        let tops = column_tops(chunk, height);
        let light = chunk.light_mut();
        *light = ChunkLight::new(height);
        light.non_empty = non_empty;
        light.stored = (non_empty | non_empty << 1 | non_empty >> 1) & height.light_mask();
        for (i, &top) in tops.iter().enumerate() {
            light.set_top(i & 15, i >> 4, top);
        }

        // Open sky, a section at a time where whole sections are open or shut.
        let (lowest, highest) = tops
            .iter()
            .fold((i32::MAX, i32::MIN), |(lo, hi), &t| (lo.min(t), hi.max(t)));
        for index in 0..height.light_sections() {
            let bottom = min_light_y + index as i32 * 16;
            if highest <= bottom {
                light.fill(Channel::Sky, index, 15);
            } else if lowest < bottom + 16 {
                light.fill_sky_partial(index, bottom, &tops);
            }
        }

        // Spread sky light into lower neighbouring columns within this chunk.
        let sky_cap = height.max_y() + 16;
        for (column, &top) in tops.iter().enumerate() {
            let (cx, cz) = (column & 15, column >> 4);
            let mut highest_neighbour = top;
            let mut neighbour_tops = [top; 4];
            if cx > 0 {
                neighbour_tops[0] = tops[column - 1];
                highest_neighbour = highest_neighbour.max(neighbour_tops[0]);
            }
            if cx < 15 {
                neighbour_tops[1] = tops[column + 1];
                highest_neighbour = highest_neighbour.max(neighbour_tops[1]);
            }
            if cz > 0 {
                neighbour_tops[2] = tops[column - 16];
                highest_neighbour = highest_neighbour.max(neighbour_tops[2]);
            }
            if cz < 15 {
                neighbour_tops[3] = tops[column + 16];
                highest_neighbour = highest_neighbour.max(neighbour_tops[3]);
            }
            let end_y = (top + 1).max(highest_neighbour).min(sky_cap);
            for y in top..end_y {
                let mut directions = if y == top { Direction::Down.bit() } else { 0 };
                if cx > 0 && y < neighbour_tops[0] {
                    directions |= Direction::West.bit();
                }
                if cx < 15 && y < neighbour_tops[1] {
                    directions |= Direction::East.bit();
                }
                if cz > 0 && y < neighbour_tops[2] {
                    directions |= Direction::North.bit();
                }
                if cz < 15 && y < neighbour_tops[3] {
                    directions |= Direction::South.bit();
                }
                self.spreads[Channel::Sky as usize][15].push(Entry::towards(
                    [cx as i32, y, cz as i32],
                    15,
                    directions,
                ));
            }
        }

        // Emitters within this chunk.
        for section in 0..height.sections {
            if chunk.is_section_empty(section) || !chunk.may_emit_light(section) {
                continue;
            }
            let bottom = height.min_y + section as i32 * 16;
            self.emitters.clear();
            chunk.for_each_emitter(section, bottom, |local, emission| {
                self.emitters.push((local, emission));
            });
            for &(local, emission) in &self.emitters {
                let (cx, cz, y) = (local & 15, (local >> 4) & 15, bottom + (local >> 8) as i32);
                chunk
                    .light_mut()
                    .set(Channel::Block, section + 1, local, emission);
                self.spreads[Channel::Block as usize][usize::from(emission)]
                    .push(Entry::new([cx as i32, y, cz as i32], emission));
            }
        }

        for channel in Channel::BOTH {
            self.spread_single(chunk, channel);
        }

        let light = chunk.light_mut();
        light.collapse_touched();
        light.set_prelit();
    }

    /// Intra-chunk spreading pass for [`Self::prelight`], with no world lookups.
    fn spread_single<C: LitChunk>(&mut self, chunk: &mut C, channel: Channel) {
        let height = self.height;
        for level in (2..16u8).rev() {
            while let Some(entry) = self.spreads[channel as usize][usize::from(level)].pop() {
                let from = entry.pos();
                if level_in(chunk, height, channel, from) != Some(level) {
                    continue;
                }
                let source = block_in(chunk, height, from);
                let source_occludes = occlusion::has_geometry(source);
                for direction in Direction::ALL {
                    if entry.directions & direction.bit() == 0 {
                        continue;
                    }
                    let pos = direction.step(from);
                    if (pos[0] | pos[2]) & !15 != 0 {
                        continue;
                    }
                    if let Some((index, lit)) = self.lit_through_fast(
                        chunk,
                        channel,
                        source,
                        source_occludes,
                        level,
                        direction,
                        pos,
                    ) {
                        chunk.light_mut().set(channel, index, local_at(pos), lit);
                        if lit >= 2 {
                            let directions = Direction::ALL_BITS & !direction.opposite().bit();
                            self.spreads[channel as usize][usize::from(lit)]
                                .push(Entry::towards(pos, lit, directions));
                        }
                    }
                }
            }
        }
        self.spreads[channel as usize][0].clear();
        self.spreads[channel as usize][1].clear();
    }

    /// Pre-lights any unlit chunks in a 3x3 region (slot `(dz + 1) * 3 + (dx + 1)`,
    /// centre at slot 4) in isolation, temporarily spreads light >= `min_level`
    /// across shared faces inside the region (plus any finished neighbours
    /// supplied via `borders`) within `y_range`, runs `sample_centre` on the
    /// centre while neighbourhood seams are settled, and restores every chunk in
    /// the region (including the centre) back to its pure isolated pre-light.
    ///
    /// Because the centre leaves with its pure isolated pre-light unchanged,
    /// final chunk light on the game thread is independent of pre-lighting by
    /// construction and settles every seam identically to a fresh relight.
    ///
    /// Returns the centre chunk's isolated [`BorderFaces`] and whatever
    /// `sample_centre` extracted.
    pub fn prelight_region<C: LitChunk, R>(
        &mut self,
        region: &mut [Option<&mut C>; 9],
        borders: &[Option<&BorderFaces>; 9],
        min_level: u8,
        y_range: Option<(i32, i32)>,
        sample_centre: impl FnOnce(&C) -> R,
    ) -> (BorderFaces, R) {
        for chunk in region.iter_mut().flatten() {
            if !chunk.light().has_levels() {
                self.prelight(&mut **chunk);
            }
        }
        let centre_borders = BorderFaces::extract(
            region[4].as_deref().expect("prelight region holds centre"),
            self.height,
        );

        let sections = self.height.light_sections();
        let mut orig_meta = [([0u64; 2], [0u64; 2], false); 9];
        let mut was_uniform = [[0u64; 2]; 9];
        for (slot, chunk) in region.iter().enumerate() {
            if let Some(chunk) = chunk.as_deref() {
                let light = chunk.light();
                orig_meta[slot] = (light.written, light.touched, light.is_unsaved());
                for ch in Channel::BOTH {
                    let mut mask = 0u64;
                    for index in 0..sections {
                        if matches!(light.layer(ch, index), SectionLight::Uniform(_)) {
                            mask |= 1 << index;
                        }
                    }
                    was_uniform[slot][ch as usize] = mask;
                }
            }
        }

        let min_spread = min_level.saturating_add(1).max(2);
        let min_light_y = self.height.min_light_y();
        let max_light_y = min_light_y + sections as i32 * 16 - 1;
        let (y_lo, y_hi, sec_range) = if let Some((lo, hi)) = y_range {
            if lo > hi {
                let sampled =
                    sample_centre(region[4].as_deref().expect("prelight region holds centre"));
                return (centre_borders, sampled);
            }
            let reach = i32::from(15u8.saturating_sub(min_level));
            let y_lo = lo.saturating_sub(reach).max(min_light_y);
            let y_hi = hi.saturating_add(reach).min(max_light_y);
            if y_lo > y_hi {
                let sampled =
                    sample_centre(region[4].as_deref().expect("prelight region holds centre"));
                return (centre_borders, sampled);
            }
            let first = ((y_lo - min_light_y) >> 4).clamp(0, sections as i32) as usize;
            let last = (((y_hi - min_light_y) >> 4) + 1).clamp(0, sections as i32) as usize;
            (y_lo, y_hi, first..last)
        } else {
            (min_light_y, max_light_y, 0..sections)
        };

        struct RegionWorld<'a, 'b, C>(&'a mut [Option<&'b mut C>; 9]);
        #[inline]
        fn slot_of(x: i32, z: i32) -> Option<usize> {
            let ux = (x + 1) as u32;
            let uz = (z + 1) as u32;
            (ux < 3 && uz < 3).then(|| (uz * 3 + ux) as usize)
        }
        impl<C: LitChunk> LightWorld for RegionWorld<'_, '_, C> {
            type Chunk = C;
            fn chunk(&self, x: i32, z: i32) -> Option<&Self::Chunk> {
                self.0[slot_of(x, z)?].as_deref()
            }
            fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Self::Chunk> {
                self.0[slot_of(x, z)?].as_deref_mut()
            }
        }

        self.prelight_undo.clear();
        self.recording_prelight_undo = true;
        let mut world = RegionWorld(region);
        for z in -1..=1i32 {
            for x in -1..=0i32 {
                let a = ((z + 1) * 3 + (x + 1)) as usize;
                let b = a + 1;
                match (world.0[a].as_deref(), world.0[b].as_deref()) {
                    (Some(ca), Some(cb)) => {
                        self.seed_region_face(
                            [x, z],
                            Direction::East,
                            ca.light(),
                            cb.light(),
                            min_spread,
                            sec_range.clone(),
                            y_lo,
                            y_hi,
                        );
                    }
                    (None, Some(_)) => {
                        if let Some(ba) = borders[a] {
                            self.seed_border_face(
                                &mut world,
                                [x + 1, z],
                                Direction::East,
                                ba,
                                min_spread,
                                sec_range.clone(),
                                y_lo,
                                y_hi,
                            );
                        }
                    }
                    (Some(_), None) => {
                        if let Some(bb) = borders[b] {
                            self.seed_border_face(
                                &mut world,
                                [x, z],
                                Direction::West,
                                bb,
                                min_spread,
                                sec_range.clone(),
                                y_lo,
                                y_hi,
                            );
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        for z in -1..=0i32 {
            for x in -1..=1i32 {
                let a = ((z + 1) * 3 + (x + 1)) as usize;
                let b = a + 3;
                match (world.0[a].as_deref(), world.0[b].as_deref()) {
                    (Some(ca), Some(cb)) => {
                        self.seed_region_face(
                            [x, z],
                            Direction::South,
                            ca.light(),
                            cb.light(),
                            min_spread,
                            sec_range.clone(),
                            y_lo,
                            y_hi,
                        );
                    }
                    (None, Some(_)) => {
                        if let Some(ba) = borders[a] {
                            self.seed_border_face(
                                &mut world,
                                [x, z + 1],
                                Direction::South,
                                ba,
                                min_spread,
                                sec_range.clone(),
                                y_lo,
                                y_hi,
                            );
                        }
                    }
                    (Some(_), None) => {
                        if let Some(bb) = borders[b] {
                            self.seed_border_face(
                                &mut world,
                                [x, z],
                                Direction::North,
                                bb,
                                min_spread,
                                sec_range.clone(),
                                y_lo,
                                y_hi,
                            );
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        for channel in Channel::BOTH {
            self.spread_min(&mut world, channel, min_spread);
        }
        self.recording_prelight_undo = false;

        let sampled = sample_centre(region[4].as_deref().expect("prelight region holds centre"));

        let mut modified = 0u16;
        while let Some((slot, ch, index, local, old)) = self.prelight_undo.pop() {
            let slot_idx = usize::from(slot);
            modified |= 1 << slot_idx;
            let channel = if ch == 0 {
                Channel::Sky
            } else {
                Channel::Block
            };
            if let Some(chunk) = region[slot_idx].as_deref_mut() {
                chunk
                    .light_mut()
                    .set(channel, usize::from(index), usize::from(local), old);
            }
        }
        if self.prelight_undo.capacity() > 8192 {
            self.prelight_undo.shrink_to(8192);
        }
        for slot in 0..9 {
            if modified & (1 << slot) == 0 {
                continue;
            }
            if let Some(chunk) = region[slot].as_deref_mut() {
                let light = chunk.light_mut();
                let (written, touched, unsaved) = orig_meta[slot];
                light.written = written;
                light.touched = touched;
                light.set_unsaved(unsaved);
                for ch in Channel::BOTH {
                    for index in bits(was_uniform[slot][ch as usize]) {
                        light.layer_mut(ch, index).collapse();
                    }
                }
            }
        }
        (centre_borders, sampled)
    }

    #[allow(clippy::too_many_arguments)]
    fn seed_region_face(
        &mut self,
        [x, z]: [i32; 2],
        direction: Direction,
        light: &ChunkLight,
        other: &ChunkLight,
        min_spread: u8,
        sec_range: std::ops::Range<usize>,
        y_lo: i32,
        y_hi: i32,
    ) {
        for channel in Channel::BOTH {
            for index in sec_range.clone() {
                if let (SectionLight::Uniform(a), SectionLight::Uniform(b)) =
                    (light.layer(channel, index), other.layer(channel, index))
                    && ((*a).max(*b) < min_spread || a.abs_diff(*b) <= 1)
                {
                    continue;
                }
                let bottom = self.height.min_light_y() + index as i32 * 16;
                let y_start = bottom.max(y_lo);
                let y_end = (bottom + 16).min(y_hi + 1);
                for along in 0..16 {
                    let (lx, lz) = direction.face_column(along);
                    for y in y_start..y_end {
                        let pos = [x * 16 + lx as i32, y, z * 16 + lz as i32];
                        let across = direction.step(pos);
                        let a = light.get(channel, index, local_index(lx, y, lz));
                        let b = other.get(channel, index, local_at(across));
                        if a >= min_spread && a > b + 1 {
                            self.spreads[channel as usize][usize::from(a)].push(Entry::towards(
                                pos,
                                a,
                                direction.bit(),
                            ));
                        } else if b >= min_spread && b > a + 1 {
                            self.spreads[channel as usize][usize::from(b)].push(Entry::towards(
                                across,
                                b,
                                direction.opposite().bit(),
                            ));
                        }
                    }
                }
            }
        }
    }

    /// Seeds sky light crossing from a finished neighbour's [`BorderFaces`] into
    /// an adjacent chunk inside [`Self::prelight_region`].
    #[allow(clippy::too_many_arguments)]
    fn seed_border_face<W: LightWorld>(
        &mut self,
        world: &mut W,
        [dst_x, dst_z]: [i32; 2],
        direction: Direction,
        border: &BorderFaces,
        min_spread: u8,
        sec_range: std::ops::Range<usize>,
        y_lo: i32,
        y_hi: i32,
    ) {
        if !self.height.sky {
            return;
        }
        let min_light_y = self.height.min_light_y();
        let dst_face = direction.opposite();
        let face = border.face(direction);
        for index in sec_range {
            let section = &face[index];
            let bottom = min_light_y + index as i32 * 16;
            let y_start = bottom.max(y_lo);
            let y_end = (bottom + 16).min(y_hi + 1);
            if y_start >= y_end {
                continue;
            }
            match section {
                FaceSection::Uniform(level) => {
                    let level = *level;
                    if level < min_spread {
                        continue;
                    }
                    if let Some(chunk) = world.chunk(dst_x, dst_z)
                        && let SectionLight::Uniform(cur) = chunk.light().layer(Channel::Sky, index)
                        && *cur >= level - 1
                    {
                        continue;
                    }
                    for y in y_start..y_end {
                        for along in 0..16usize {
                            let (tx, tz) = dst_face.face_column(along);
                            let pos = [dst_x * 16 + tx as i32, y, dst_z * 16 + tz as i32];
                            if let Some((idx, lit)) = world.chunk(dst_x, dst_z).and_then(|c| {
                                self.lit_through_fast(
                                    c,
                                    Channel::Sky,
                                    glowberry_data::block::AIR,
                                    false,
                                    level,
                                    direction,
                                    pos,
                                )
                            }) && let Some(chunk) = world.chunk_mut(dst_x, dst_z)
                            {
                                self.light_up_min(
                                    chunk,
                                    Channel::Sky,
                                    direction,
                                    pos,
                                    idx,
                                    lit,
                                    min_spread,
                                );
                            }
                        }
                    }
                }
                FaceSection::Mixed { sky, occluders } => {
                    let i_start = ((y_start - bottom) as usize) << 4;
                    let i_end = ((y_end - bottom) as usize) << 4;
                    let mut occ = 0usize;
                    for i in i_start..i_end {
                        while occ < occluders.len() && usize::from(occluders[occ].0) < i {
                            occ += 1;
                        }
                        let byte = sky[i >> 1];
                        let level = if i & 1 == 0 { byte & 0x0F } else { byte >> 4 };
                        if level < min_spread {
                            continue;
                        }
                        let (from, from_occludes) =
                            if occ < occluders.len() && usize::from(occluders[occ].0) == i {
                                (occluders[occ].1, true)
                            } else {
                                (glowberry_data::block::AIR, false)
                            };
                        let (ly, along) = (i >> 4, i & 15);
                        let y = bottom + ly as i32;
                        let (tx, tz) = dst_face.face_column(along);
                        let pos = [dst_x * 16 + tx as i32, y, dst_z * 16 + tz as i32];
                        if let Some((idx, lit)) = world.chunk(dst_x, dst_z).and_then(|c| {
                            self.lit_through_fast(
                                c,
                                Channel::Sky,
                                from,
                                from_occludes,
                                level,
                                direction,
                                pos,
                            )
                        }) && let Some(chunk) = world.chunk_mut(dst_x, dst_z)
                        {
                            self.light_up_min(
                                chunk,
                                Channel::Sky,
                                direction,
                                pos,
                                idx,
                                lit,
                                min_spread,
                            );
                        }
                    }
                }
            }
        }
    }

    /// A chunk was added to the world. Light it if needed and settle newly
    /// shared faces.
    pub fn chunk_loaded(&mut self, x: i32, z: i32) {
        self.loads.push([x, z]);
    }

    /// A block changed. Call after the chunk holds the new block.
    pub fn block_changed(&mut self, x: i32, y: i32, z: i32) {
        self.edits.push([x, y, z]);
    }

    /// Chunks that may have changed sections to send, each listed once
    /// until taken. Take their masks with [`ChunkLight::take_changed`].
    pub fn changed_chunks(&mut self) -> std::vec::Drain<'_, [i32; 2]> {
        self.changed.drain(..)
    }

    pub fn has_work(&self) -> bool {
        !self.loads.is_empty() || !self.edits.is_empty()
    }

    /// Settles all queued work.
    pub fn drain<W: LightWorld>(&mut self, world: &mut W) {
        if !self.has_work() {
            return;
        }
        let mut loads = std::mem::take(&mut self.loads);
        loads.sort_unstable();
        loads.dedup();
        let edits = std::mem::take(&mut self.edits);

        self.install(world, &mut loads);
        for &[x, z] in &loads {
            self.add_area(world, x, z);
        }
        let runs = edits.chunk_by(|&a, &b| same_chunk(a, b));
        for run in runs.clone() {
            let [x, _, z] = run[0];
            self.add_area(world, x >> 4, z >> 4);
        }
        for &[x, z] in &self.area {
            if let Some(light) = world.light_scratch(x, z) {
                light.make_all_concrete();
            }
        }

        self.seed_loads(world, &loads);
        for run in runs {
            // Every edit sees the final blocks. Only the first edit in a
            // column can move its sky boundary, but every voxel still seeds.
            let mut scanned = [0u16; 16];
            for &pos in run {
                self.seed_edit(world, pos, &mut scanned);
            }
        }

        for channel in Channel::BOTH {
            self.remove(world, channel);
        }
        self.seed_faces(world, &loads);
        for channel in Channel::BOTH {
            self.spread(world, channel);
        }

        self.finish(world);
        self.loads = loads;
        self.loads.clear();
        self.edits = edits;
        self.edits.clear();
    }

    /// Adds a chunk and its loaded neighbours to the work area.
    fn add_area<W: LightWorld>(&mut self, world: &mut W, x: i32, z: i32) {
        for dz in -1..=1 {
            for dx in -1..=1 {
                if let Some(light) = world.light_scratch(x + dx, z + dz)
                    && !light.in_area
                {
                    light.in_area = true;
                    self.area.push([x + dx, z + dz]);
                }
            }
        }
    }

    /// Reads what arriving chunks hold and settles their own stored
    /// sections, before anything is made concrete. Drops requests for chunks
    /// that have since unloaded.
    fn install<W: LightWorld>(&mut self, world: &mut W, loads: &mut Vec<[i32; 2]>) {
        let height = self.height;
        loads.retain(|&[x, z]| {
            let Some(chunk) = world.chunk_mut(x, z) else {
                return false;
            };
            if chunk.light().is_prelit() {
                self.fresh.push([x, z]);
                return true;
            }
            let non_empty = non_empty_sections(chunk, height);
            let tops = column_tops(chunk, height);
            let light = chunk.light_mut();
            if !light.is_lit() {
                *light = ChunkLight::new(height);
                self.fresh.push([x, z]);
            }
            light.non_empty = non_empty;
            for (i, &top) in tops.iter().enumerate() {
                light.set_top(i & 15, i >> 4, top);
            }
            true
        });

        for &[x, z] in loads.iter() {
            // Saved light that no neighbour needs any more is kept: dropping
            // it would lose light that came from there.
            let required = required_sections(world, x, z, height);
            let Some(chunk) = world.chunk_mut(x, z) else {
                continue;
            };
            let light = chunk.light_mut();
            let added = required & !light.stored;
            light.stored |= required;
            if light.is_lit() {
                // Saving leaves empty layers out, so a needed layer that
                // wasn't saved was empty.
                for index in bits(added) {
                    *light.layer_mut(Channel::Sky, index) = SectionLight::Uniform(0);
                }
            } else if light.is_prelit() {
                for index in bits(added) {
                    for channel in Channel::BOTH {
                        let bit = 1u64 << index;
                        if light.layer(channel, index).is_zero() {
                            light.written[channel as usize] &= !bit;
                        } else {
                            light.written[channel as usize] |= bit;
                        }
                    }
                }
            }
        }
    }

    /// Reports arriving chunks' blocks, stores what their neighbours now
    /// need, and seeds the ones that need lighting.
    fn seed_loads<W: LightWorld>(&mut self, world: &mut W, arrived: &[[i32; 2]]) {
        for &[x, z] in arrived {
            let Some(chunk) = world.chunk(x, z) else {
                continue;
            };
            self.report_status(world, x, z, chunk.light().non_empty);
            for (nx, nz) in neighbours(x, z) {
                self.store_required(world, nx, nz);
            }
        }
        for i in 0..self.fresh.len() {
            let [x, z] = self.fresh[i];
            if world
                .chunk(x, z)
                .is_some_and(|chunk| chunk.light().is_prelit())
            {
                continue;
            }
            self.seed_fresh(world, x, z);
        }
    }

    /// Lights a chunk from scratch: open sky down each column, emitters, and
    /// whatever its lit neighbours already hold at the shared faces.
    fn seed_fresh<W: LightWorld>(&mut self, world: &mut W, x: i32, z: i32) {
        let height = self.height;
        let min_light_y = height.min_light_y();
        let Some(chunk) = world.chunk_mut(x, z) else {
            return;
        };

        // Open sky, a section at a time where whole sections are open or shut.
        let light = chunk.light_mut();
        let tops: [i32; 256] = std::array::from_fn(|i| light.top(i & 15, i >> 4));
        let (lowest, highest) = tops
            .iter()
            .fold((i32::MAX, i32::MIN), |(lo, hi), &t| (lo.min(t), hi.max(t)));
        for index in 0..height.light_sections() {
            let bottom = min_light_y + index as i32 * 16;
            if highest <= bottom {
                light.fill(Channel::Sky, index, 15);
            } else if lowest < bottom + 16 {
                light.fill_sky_partial(index, bottom, &tops);
            }
        }

        // Spread where the open sky meets a column that is shut further up.
        for (column, &top) in tops.iter().enumerate() {
            let (cx, cz) = (column & 15, column >> 4);
            let (wx, wz) = (x * 16 + cx as i32, z * 16 + cz as i32);
            let mut lit_edges = 0;
            let neighbour_tops = Direction::HORIZONTAL.map(|direction| {
                let [nx, _, nz] = direction.step([wx, top, wz]);
                let (lx, lz) = ((nx & 15) as usize, (nz & 15) as usize);
                if nx >> 4 == x && nz >> 4 == z {
                    tops[lz * 16 + lx]
                } else if let Some(neighbour) = world.chunk(nx >> 4, nz >> 4) {
                    let light = neighbour.light();
                    if light.has_levels() {
                        // Saved light can differ from what its column top implies.
                        lit_edges |= direction.bit();
                    }
                    light.top(lx, lz)
                } else {
                    top
                }
            });
            let highest_neighbour = neighbour_tops.into_iter().max().unwrap_or(top);
            for y in top..(top + 1).max(highest_neighbour).min(height.max_y() + 16) {
                // The next voxel up and any open neighbouring columns are already at 15.
                let mut directions = lit_edges;
                if y == top {
                    directions |= Direction::Down.bit();
                }
                for (direction, neighbour_top) in
                    Direction::HORIZONTAL.into_iter().zip(neighbour_tops)
                {
                    if y < neighbour_top {
                        directions |= direction.bit();
                    }
                }
                self.spreads[Channel::Sky as usize][15].push(Entry::towards(
                    [wx, y, wz],
                    15,
                    directions,
                ));
            }
        }

        // Emitters.
        let Some(chunk) = world.chunk_mut(x, z) else {
            return;
        };
        for section in 0..height.sections {
            if chunk.is_section_empty(section) || !chunk.may_emit_light(section) {
                continue;
            }
            let bottom = height.min_y + section as i32 * 16;
            self.emitters.clear();
            chunk.for_each_emitter(section, bottom, |local, emission| {
                self.emitters.push((local, emission));
            });
            for &(local, emission) in &self.emitters {
                let (cx, cz, y) = (local & 15, (local >> 4) & 15, bottom + (local >> 8) as i32);
                chunk
                    .light_mut()
                    .set(Channel::Block, section + 1, local, emission);
                let pos = [x * 16 + cx as i32, y, z * 16 + cz as i32];
                self.spreads[Channel::Block as usize][usize::from(emission)]
                    .push(Entry::new(pos, emission));
            }
        }

        // Light already in lit neighbours, at the faces they share with this chunk.
        for direction in Direction::HORIZONTAL {
            let [nx, _, nz] = direction.step([x, 0, z]);
            let Some(neighbour) = world.chunk(nx, nz) else {
                continue;
            };
            let light = neighbour.light();
            if !light.has_levels() {
                continue;
            }
            for channel in Channel::BOTH {
                for index in 0..height.light_sections() {
                    if let SectionLight::Uniform(level) = light.layer(channel, index)
                        && *level <= 1
                    {
                        continue;
                    }
                    let bottom = min_light_y + index as i32 * 16;
                    if channel == Channel::Sky && bottom >= highest {
                        break;
                    }
                    for along in 0..16 {
                        // The neighbour's column at the face, and ours beside it.
                        let (lx, lz) = direction.opposite().face_column(along);
                        let (ox, oz) = direction.face_column(along);
                        let our_top = tops[oz * 16 + ox];
                        for y in bottom..bottom + 16 {
                            if channel == Channel::Sky && y >= our_top {
                                break;
                            }
                            let level = light.get(channel, index, local_index(lx, y, lz));
                            if level >= 2 {
                                let pos = [nx * 16 + lx as i32, y, nz * 16 + lz as i32];
                                self.spreads[channel as usize][usize::from(level)]
                                    .push(Entry::towards(pos, level, direction.opposite().bit()));
                            }
                        }
                    }
                }
            }
        }
    }

    /// Fresh light already spreads across loaded faces. When both chunks
    /// came with saved light, they may have been lit with the other absent.
    fn seed_faces<W: LightWorld>(&mut self, world: &mut W, loads: &[[i32; 2]]) {
        for &[x, z] in loads {
            for direction in Direction::HORIZONTAL {
                let [nx, _, nz] = direction.step([x, 0, z]);
                let (Some(chunk), Some(neighbour)) = (world.chunk(x, z), world.chunk(nx, nz))
                else {
                    continue;
                };
                let (light, other) = (chunk.light(), neighbour.light());
                let (bit, opposite) = (direction.face_bit(), direction.opposite().face_bit());
                // One side may have saved successfully before the other.
                if light.settled_faces() & bit != 0 && other.settled_faces() & opposite != 0 {
                    continue;
                }
                if light.has_levels() && other.has_levels() {
                    self.seed_saved_face([x, z], direction, light, other);
                }
                // Record settled faces in memory only: a face with matching
                // light never dirties or copies either chunk, and face bits are
                // never persisted to disk.
                if light.settled_faces() & bit == 0 {
                    self.settled.push(([x, z], bit));
                }
                if other.settled_faces() & opposite == 0 {
                    self.settled.push(([nx, nz], opposite));
                }
            }
        }
    }

    fn seed_saved_face(
        &mut self,
        [x, z]: [i32; 2],
        direction: Direction,
        light: &ChunkLight,
        other: &ChunkLight,
    ) {
        for channel in Channel::BOTH {
            for index in 0..self.height.light_sections() {
                if let (SectionLight::Uniform(a), SectionLight::Uniform(b)) =
                    (light.layer(channel, index), other.layer(channel, index))
                    && a.abs_diff(*b) <= 1
                {
                    continue;
                }
                let bottom = self.height.min_light_y() + index as i32 * 16;
                for along in 0..16 {
                    let (lx, lz) = direction.face_column(along);
                    for y in bottom..bottom + 16 {
                        let pos = [x * 16 + lx as i32, y, z * 16 + lz as i32];
                        let across = direction.step(pos);
                        let a = light.get(channel, index, local_index(lx, y, lz));
                        let b = other.get(channel, index, local_at(across));
                        if a > b + 1 {
                            self.spreads[channel as usize][usize::from(a)].push(Entry::towards(
                                pos,
                                a,
                                direction.bit(),
                            ));
                        } else if b > a + 1 {
                            self.spreads[channel as usize][usize::from(b)].push(Entry::towards(
                                across,
                                b,
                                direction.opposite().bit(),
                            ));
                        }
                    }
                }
            }
        }
    }

    fn seed_edit<W: LightWorld>(
        &mut self,
        world: &mut W,
        [x, y, z]: [i32; 3],
        scanned: &mut [u16; 16],
    ) {
        let height = self.height;
        let (cx, cz) = (x >> 4, z >> 4);
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        let Some(chunk) = world.chunk(cx, cz) else {
            return;
        };
        if !chunk.light().has_levels() || !(height.min_y..height.max_y()).contains(&y) {
            return;
        }
        if chunk.light().is_prelit() {
            self.edited_prelit.push([cx, cz]);
        }

        // A section that gained its first block or lost its last.
        let section = ((y - height.min_y) >> 4) as usize;
        let index = section + 1;
        let empty = chunk.is_section_empty(section);
        let was_empty = chunk.light().non_empty >> index & 1 == 0;
        if empty != was_empty {
            if let Some(light) = world.light_scratch(cx, cz) {
                light.non_empty ^= 1 << index;
            }
            if empty {
                let around = mask_range(index.saturating_sub(1), index + 2);
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        self.trims.push(([cx + dx, cz + dz], around));
                    }
                }
            } else {
                self.report_status(world, cx, cz, 1 << index);
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        self.store_required(world, cx + dx, cz + dz);
                    }
                }
            }
        }

        if scanned[lz] & (1 << lx) == 0 {
            scanned[lz] |= 1 << lx;
            self.seed_column(world, x, z);
        }

        // The voxel itself.
        for channel in Channel::BOTH {
            let pos = [x, y, z];
            let Some(voxel) = probe(world, height, channel, pos) else {
                return;
            };
            self.set_level(world, channel, pos, voxel.base);
            // Even from 0: the neighbours are queued to spread into it again.
            self.removals[channel as usize].push(Entry::new(pos, voxel.level));
            if voxel.base > 0 {
                self.spreads[channel as usize][usize::from(voxel.base)]
                    .push(Entry::new(pos, voxel.base));
            }
        }
    }

    fn seed_column<W: LightWorld>(&mut self, world: &mut W, x: i32, z: i32) {
        let height = self.height;
        let (cx, cz) = (x >> 4, z >> 4);
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        let Some(chunk) = world.chunk(cx, cz) else {
            return;
        };
        let old_top = chunk.light().top(lx, lz);
        let new_top = column_top(chunk, height, lx, lz);
        if new_top != old_top
            && let Some(light) = world.light_scratch(cx, cz)
        {
            light.set_top(lx, lz, new_top);
        }
        for y in old_top.min(new_top)..old_top.max(new_top) {
            let pos = [x, y, z];
            if new_top > old_top {
                let old = self.set_level(world, Channel::Sky, pos, 0);
                self.removals[Channel::Sky as usize].push(Entry::new(pos, old));
            } else {
                self.set_level(world, Channel::Sky, pos, 15);
                self.spreads[Channel::Sky as usize][15].push(Entry::new(pos, 15));
            }
        }
    }

    /// Clears what may have been lit through removed levels.
    ///
    /// A chunk the world hands out ready to change is worked on in place.
    /// One it would have to do something for first, such as copy it for a
    /// save, is read, and only taken to change if a level in it drops: most
    /// chunks a removal looks into stay as they are.
    fn remove<W: LightWorld>(&mut self, world: &mut W, channel: Channel) {
        while let Some(entry) = self.removals[channel as usize].pop() {
            let from = entry.pos();
            let (cx, cz) = (entry.x >> 4, entry.z >> 4);
            // Neighbours in the same chunk share its borrow; the rest look theirs up.
            let mut across = [None; 6];
            if let Some(chunk) = world.chunk_mut_ready(cx, cz) {
                for (i, direction) in Direction::ALL.into_iter().enumerate() {
                    let pos = direction.step(from);
                    if !same_chunk(from, pos) {
                        across[i] = Some(pos);
                    } else if let Some(removal) = self.removal_at(chunk, channel, entry.level, pos)
                    {
                        self.remove_in(chunk, channel, pos, removal);
                    }
                }
            } else if let Some(chunk) = world.chunk(cx, cz) {
                let mut near = [None; 6];
                for (i, direction) in Direction::ALL.into_iter().enumerate() {
                    let pos = direction.step(from);
                    if same_chunk(from, pos) {
                        near[i] = self
                            .removal_at(chunk, channel, entry.level, pos)
                            .map(|removal| (pos, removal));
                    } else {
                        across[i] = Some(pos);
                    }
                }
                for (pos, removal) in near.into_iter().flatten() {
                    self.remove_through(world, channel, pos, removal);
                }
            } else {
                continue;
            }
            for pos in across.into_iter().flatten() {
                let (x, z) = (pos[0] >> 4, pos[2] >> 4);
                if let Some(chunk) = world.chunk_mut_ready(x, z) {
                    if let Some(removal) = self.removal_at(chunk, channel, entry.level, pos) {
                        self.remove_in(chunk, channel, pos, removal);
                    }
                } else if let Some(removal) = world
                    .chunk(x, z)
                    .and_then(|chunk| self.removal_at(chunk, channel, entry.level, pos))
                {
                    self.remove_through(world, channel, pos, removal);
                }
            }
        }
    }

    /// Carries out a removal in a chunk that is ready to change.
    #[inline(always)]
    fn remove_in<C: LitChunk>(
        &mut self,
        chunk: &mut C,
        channel: Channel,
        pos: [i32; 3],
        removal: Removal,
    ) {
        match removal {
            Removal::Respread(level) => self.respread(channel, pos, level),
            Removal::Clear { index, level, base } => {
                self.clear(chunk, channel, pos, index, level, base);
            }
        }
    }

    /// Carries out a removal, taking the chunk to change only for a level
    /// that drops.
    fn remove_through<W: LightWorld>(
        &mut self,
        world: &mut W,
        channel: Channel,
        pos: [i32; 3],
        removal: Removal,
    ) {
        match removal {
            Removal::Respread(level) => self.respread(channel, pos, level),
            Removal::Clear { index, level, base } => {
                if let Some(chunk) = world.chunk_mut(pos[0] >> 4, pos[2] >> 4) {
                    self.clear(chunk, channel, pos, index, level, base);
                }
            }
        }
    }

    /// What removing a level of `removed` beside `pos` does to it.
    #[inline(always)]
    fn removal_at<C: LitChunk>(
        &self,
        chunk: &C,
        channel: Channel,
        removed: u8,
        pos: [i32; 3],
    ) -> Option<Removal> {
        let index = self.height.light_index(pos[1])?;
        let level = chunk.light().get(channel, index, local_at(pos));
        if level == 0 {
            return None;
        }
        let base = base_in(chunk, self.height, channel, pos);
        Some(if level <= base || level >= removed {
            Removal::Respread(level)
        } else {
            Removal::Clear { index, level, base }
        })
    }

    fn respread(&mut self, channel: Channel, pos: [i32; 3], level: u8) {
        self.spreads[channel as usize][usize::from(level)].push(Entry::new(pos, level));
    }

    /// Drops a voxel to the level it has on its own and queues what it lit.
    fn clear<C: LitChunk>(
        &mut self,
        chunk: &mut C,
        channel: Channel,
        pos: [i32; 3],
        index: usize,
        level: u8,
        base: u8,
    ) {
        self.set_in(chunk, channel, pos, index, base);
        self.removals[channel as usize].push(Entry::new(pos, level));
        if base > 0 {
            self.respread(channel, pos, base);
        }
    }

    /// Spreads light from the brightest queued voxels down. As in
    /// [`Self::remove`], a chunk that isn't ready to change is read, and
    /// only taken to change once a level in it is about to rise.
    ///
    /// Consecutive entries in the same chunk share one world lookup; cross-chunk
    /// steps write strictly dimmer levels (`<= level - 1`) and are applied once
    /// the current level bucket drains, preserving final light values identically.
    fn spread<W: LightWorld>(&mut self, world: &mut W, channel: Channel) {
        self.spread_min(world, channel, 2);
    }

    fn spread_min<W: LightWorld>(&mut self, world: &mut W, channel: Channel, min_spread: u8) {
        let height = self.height;
        for level in (min_spread..16u8).rev() {
            self.across_spread.clear();
            let bucket = usize::from(level);
            while let Some(&first) = self.spreads[channel as usize][bucket].last() {
                let (cx, cz) = (first.x >> 4, first.z >> 4);
                if let Some(chunk) = world.chunk_mut_ready(cx, cz) {
                    while let Some(&peek) = self.spreads[channel as usize][bucket].last() {
                        if peek.x >> 4 != cx || peek.z >> 4 != cz {
                            break;
                        }
                        let entry = self.spreads[channel as usize][bucket].pop().unwrap();
                        let from = entry.pos();
                        // Superseded: removed since, or queued again brighter.
                        if level_in(chunk, height, channel, from) != Some(level) {
                            continue;
                        }
                        let source = block_in(chunk, height, from);
                        let source_occludes = occlusion::has_geometry(source);
                        for direction in Direction::ALL {
                            if entry.directions & direction.bit() == 0 {
                                continue;
                            }
                            let pos = direction.step(from);
                            if !same_chunk(from, pos) {
                                self.across_spread
                                    .push((direction, pos, source, source_occludes));
                            } else if let Some((index, lit)) = self.lit_through_fast(
                                chunk,
                                channel,
                                source,
                                source_occludes,
                                level,
                                direction,
                                pos,
                            ) {
                                self.light_up_min(
                                    chunk, channel, direction, pos, index, lit, min_spread,
                                );
                            }
                        }
                    }
                } else {
                    let entry = self.spreads[channel as usize][bucket].pop().unwrap();
                    let from = entry.pos();
                    let Some(chunk) = world.chunk(cx, cz) else {
                        continue;
                    };
                    if level_in(chunk, height, channel, from) != Some(level) {
                        continue;
                    }
                    let source = block_in(chunk, height, from);
                    let source_occludes = occlusion::has_geometry(source);
                    let mut near = [None; 6];
                    for (i, direction) in Direction::ALL.into_iter().enumerate() {
                        if entry.directions & direction.bit() == 0 {
                            continue;
                        }
                        let pos = direction.step(from);
                        if same_chunk(from, pos) {
                            near[i] = self
                                .lit_through_fast(
                                    chunk,
                                    channel,
                                    source,
                                    source_occludes,
                                    level,
                                    direction,
                                    pos,
                                )
                                .map(|(index, lit)| (direction, pos, index, lit));
                        } else {
                            self.across_spread
                                .push((direction, pos, source, source_occludes));
                        }
                    }
                    for (direction, pos, index, lit) in near.into_iter().flatten() {
                        if let Some(chunk) = world.chunk_mut(cx, cz) {
                            self.light_up_min(
                                chunk, channel, direction, pos, index, lit, min_spread,
                            );
                        }
                    }
                }
            }
            let across_len = self.across_spread.len();
            let mut idx = 0;
            while idx < across_len {
                let (direction, pos, source, source_occludes) = self.across_spread[idx];
                let (x, z) = (pos[0] >> 4, pos[2] >> 4);
                if let Some(chunk) = world.chunk_mut_ready(x, z) {
                    loop {
                        let (dir, p, src, src_occ) = self.across_spread[idx];
                        if let Some((index, lit)) =
                            self.lit_through_fast(chunk, channel, src, src_occ, level, dir, p)
                        {
                            self.light_up_min(chunk, channel, dir, p, index, lit, min_spread);
                        }
                        idx += 1;
                        if idx >= across_len {
                            break;
                        }
                        let next_pos = self.across_spread[idx].1;
                        if next_pos[0] >> 4 != x || next_pos[2] >> 4 != z {
                            break;
                        }
                    }
                } else {
                    if let Some((index, lit)) = world.chunk(x, z).and_then(|chunk| {
                        self.lit_through_fast(
                            chunk,
                            channel,
                            source,
                            source_occludes,
                            level,
                            direction,
                            pos,
                        )
                    }) && let Some(chunk) = world.chunk_mut(x, z)
                    {
                        self.light_up_min(chunk, channel, direction, pos, index, lit, min_spread);
                    }
                    idx += 1;
                }
            }
        }
        // Level 1 and 0 entries can't light anything.
        self.spreads[channel as usize][0].clear();
        self.spreads[channel as usize][1].clear();
    }

    /// The level that light of `level`, leaving a block of `from` in
    /// `direction`, gives the voxel at `pos`, with its light section, if
    /// that is brighter than what the voxel has.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn lit_through_fast<C: LitChunk>(
        &self,
        chunk: &C,
        channel: Channel,
        from: BlockState,
        from_occludes: bool,
        level: u8,
        direction: Direction,
        pos: [i32; 3],
    ) -> Option<(usize, u8)> {
        let index = self.height.light_index(pos[1])?;
        let current = chunk.light().get(channel, index, local_at(pos));
        // Most neighbours are already as bright as this could make them.
        if current >= level - 1 {
            return None;
        }
        let state = block_in(chunk, self.height, pos);
        let data = state.data();
        let lit = level.saturating_sub(data.light_block.max(1));
        if lit <= current {
            return None;
        }
        if (from_occludes || (data.has_occlusion() && data.uses_light_face_shape()))
            && occlusion::shared_face_is_closed(from, state, direction)
        {
            return None;
        }
        Some((index, lit))
    }

    /// Lights a voxel that light reached from the other side of `direction`,
    /// enqueuing further spread only when `lit >= min_spread`.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn light_up_min<C: LitChunk>(
        &mut self,
        chunk: &mut C,
        channel: Channel,
        direction: Direction,
        pos: [i32; 3],
        index: usize,
        lit: u8,
        min_spread: u8,
    ) {
        self.set_in(chunk, channel, pos, index, lit);
        if lit >= min_spread {
            // The voxel behind this one has already settled at a brighter level.
            let directions = Direction::ALL_BITS & !direction.opposite().bit();
            self.spreads[channel as usize][usize::from(lit)]
                .push(Entry::towards(pos, lit, directions));
        }
    }

    /// Trims stored sections, compacts layers, and records what changed.
    fn finish<W: LightWorld>(&mut self, world: &mut W) {
        let height = self.height;
        for &([x, z], candidates) in &self.trims {
            let required = required_sections(world, x, z, height);
            if let Some(light) = world.light_scratch(x, z) {
                let cleared = candidates & !required & light.stored;
                light.stored &= !cleared;
                if cleared != 0 {
                    light.touched[Channel::Sky as usize] |= cleared;
                }
            }
        }
        self.trims.clear();

        for &([x, z], channel, mask) in &self.reports {
            if let Some(light) = world.light_scratch(x, z) {
                mark_changed(&mut self.changed, light, [x, z], channel, mask);
            }
        }
        self.reports.clear();

        for &[x, z] in &self.fresh {
            if let Some(chunk) = world.chunk_mut(x, z) {
                chunk.light_mut().set_lit();
            }
        }
        self.fresh.clear();

        for ([x, z], bit) in self.settled.drain(..) {
            if let Some(light) = world.light_scratch(x, z) {
                light.settle_face(bit);
            }
        }

        for &[x, z] in &self.area {
            if let Some(light) = world.light_scratch(x, z) {
                light.in_area = false;
                light.compact();
            }
        }
        self.area.clear();

        for &[x, z] in &self.edited_prelit {
            if let Some(light) = world.light_scratch(x, z) {
                light.clear_empty_written();
            }
        }
        self.edited_prelit.clear();
    }

    /// Stores every section the rule now asks for in one chunk. A newly
    /// stored layer holds data if it has any light.
    fn store_required<W: LightWorld>(&mut self, world: &mut W, x: i32, z: i32) {
        let required = required_sections(world, x, z, self.height);
        let Some(light) = world.light_scratch(x, z) else {
            return;
        };
        let added = required & !light.stored;
        light.stored |= added;
        for index in bits(added) {
            for channel in Channel::BOTH {
                let bit = 1u64 << index;
                if light.layer(channel, index).is_zero() {
                    light.written[channel as usize] &= !bit;
                } else {
                    light.written[channel as usize] |= bit;
                }
            }
        }
    }

    /// A section gained blocks: vanilla reports every section within two of
    /// it, in both channels.
    fn report_status<W: LightWorld>(&mut self, world: &mut W, x: i32, z: i32, sections: u64) {
        if sections == 0 {
            return;
        }
        let mask = (sections | sections << 1 | sections << 2 | sections >> 1 | sections >> 2)
            & self.height.light_mask();
        for dz in -2..=2 {
            for dx in -2..=2 {
                if let Some(light) = world.light_scratch(x + dx, z + dz) {
                    for channel in Channel::BOTH {
                        mark_changed(&mut self.changed, light, [x + dx, z + dz], channel, mask);
                    }
                }
            }
        }
    }

    /// Sets a level and returns the old one. The chunk is only taken to
    /// change if the level does.
    fn set_level<W: LightWorld>(
        &mut self,
        world: &mut W,
        channel: Channel,
        pos: [i32; 3],
        level: u8,
    ) -> u8 {
        let Some(index) = self.height.light_index(pos[1]) else {
            return 0;
        };
        let (x, z) = (pos[0] >> 4, pos[2] >> 4);
        let Some(chunk) = world.chunk(x, z) else {
            return 0;
        };
        let old = chunk.light().get(channel, index, local_at(pos));
        if old != level
            && let Some(chunk) = world.chunk_mut(x, z)
        {
            self.set_in(chunk, channel, pos, index, level);
        }
        old
    }

    /// Sets a level in the chunk holding `pos`. A change in a stored
    /// section is reported for every section the voxel
    /// and its neighbours touch, as vanilla reports it.
    fn set_in<C: LitChunk>(
        &mut self,
        chunk: &mut C,
        channel: Channel,
        [x, y, z]: [i32; 3],
        index: usize,
        level: u8,
    ) {
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        let light = chunk.light_mut();
        let local = local_index(lx, y, lz);
        if self.recording_prelight_undo {
            let (cx, cz) = (x >> 4, z >> 4);
            let old = light.get(channel, index, local);
            if old != level {
                let slot = ((cz + 1) * 3 + (cx + 1)) as u8;
                self.prelight_undo
                    .push((slot, channel as u8, index as u8, local as u16, old));
            }
            light.set(channel, index, local, level);
            return;
        }
        if !light.set(channel, index, local, level) || light.stored >> index & 1 == 0 {
            return;
        }
        let ly = y & 15;
        let sections = mask_range(
            if ly == 0 {
                index.saturating_sub(1)
            } else {
                index
            },
            if ly == 15 { index + 2 } else { index + 1 },
        ) & self.height.light_mask();
        let (cx, cz) = (x >> 4, z >> 4);
        mark_changed(&mut self.changed, light, [cx, cz], channel, sections);
        if lx == 0 || lx == 15 || lz == 0 || lz == 15 {
            let xs = if lx == 0 { -1 } else { 0 }..=if lx == 15 { 1 } else { 0 };
            for dx in xs {
                let zs = if lz == 0 { -1 } else { 0 }..=if lz == 15 { 1 } else { 0 };
                for dz in zs {
                    if dx != 0 || dz != 0 {
                        self.reports.push(([cx + dx, cz + dz], channel, sections));
                    }
                }
            }
        }
    }
}

fn mark_changed(
    list: &mut Vec<[i32; 2]>,
    light: &mut ChunkLight,
    pos: [i32; 2],
    channel: Channel,
    mask: u64,
) {
    if mask == 0 || !light.is_lit() {
        return;
    }
    if light.changed == [0; 2] {
        list.push(pos);
    }
    light.changed[channel as usize] |= mask;
}

/// What the passes need to know about one voxel.
struct Voxel {
    level: u8,
    /// The level it has on its own: its emission, or 15 under open sky.
    base: u8,
}

fn probe<W: LightWorld>(
    world: &W,
    height: Height,
    channel: Channel,
    pos: [i32; 3],
) -> Option<Voxel> {
    let chunk = world.chunk(pos[0] >> 4, pos[2] >> 4)?;
    Some(Voxel {
        level: level_in(chunk, height, channel, pos)?,
        base: base_in(chunk, height, channel, pos),
    })
}

fn level_in<C: LitChunk>(chunk: &C, height: Height, channel: Channel, pos: [i32; 3]) -> Option<u8> {
    let index = height.light_index(pos[1])?;
    Some(chunk.light().get(channel, index, local_at(pos)))
}

fn local_at([x, y, z]: [i32; 3]) -> usize {
    local_index((x & 15) as usize, y, (z & 15) as usize)
}

pub(crate) fn block_in<C: LitChunk>(chunk: &C, height: Height, [x, y, z]: [i32; 3]) -> BlockState {
    if (height.min_y..height.max_y()).contains(&y) {
        chunk.block((x & 15) as usize, y, (z & 15) as usize)
    } else {
        BlockState::AIR
    }
}

/// The level a voxel has on its own: its emission, or 15 under open sky.
fn base_in<C: LitChunk>(chunk: &C, height: Height, channel: Channel, pos: [i32; 3]) -> u8 {
    match channel {
        Channel::Sky
            if pos[1]
                >= chunk
                    .light()
                    .top((pos[0] & 15) as usize, (pos[2] & 15) as usize) =>
        {
            15
        }
        Channel::Sky => 0,
        Channel::Block => block_in(chunk, height, pos).data().light_emission,
    }
}

fn same_chunk(a: [i32; 3], b: [i32; 3]) -> bool {
    a[0] >> 4 == b[0] >> 4 && a[2] >> 4 == b[2] >> 4
}

/// Light sections holding blocks.
fn non_empty_sections<C: LitChunk>(chunk: &C, height: Height) -> u64 {
    (0..height.sections)
        .filter(|&s| !chunk.is_section_empty(s))
        .fold(0, |mask, s| mask | 1 << (s + 1))
}

/// The sections vanilla stores light for: any within one section, in any
/// direction, of a section with blocks in a loaded chunk.
fn required_sections<W: LightWorld>(world: &W, x: i32, z: i32, height: Height) -> u64 {
    let mut near = 0;
    for dz in -1..=1 {
        for dx in -1..=1 {
            if let Some(chunk) = world.chunk(x + dx, z + dz) {
                near |= chunk.light().non_empty;
            }
        }
    }
    (near | near << 1 | near >> 1) & height.light_mask()
}

fn neighbours(x: i32, z: i32) -> impl Iterator<Item = (i32, i32)> {
    (-1..=1)
        .flat_map(move |dz| (-1..=1).map(move |dx| (x + dx, z + dz)))
        .filter(move |&p| p != (x, z))
}

/// Whether straight-down sky light stops between two vertically touching blocks.
fn stops_sky(above: BlockState, below: BlockState) -> bool {
    below.data().light_block != 0 || occlusion::shared_face_is_closed(above, below, Direction::Down)
}

/// Light guaranteed to reach the last block from the open sky directly
/// above this column, before any light spreads in from the sides.
pub fn direct_sky(column: impl Iterator<Item = BlockState>) -> u8 {
    let mut light = 15u8;
    let mut above = BlockState::AIR;
    for state in column {
        if occlusion::shared_face_is_closed(above, state, Direction::Down) {
            return 0;
        }
        let opacity = state.data().light_block;
        if opacity != 0 || light < 15 {
            light = light.saturating_sub(opacity.max(1));
            if light == 0 {
                break;
            }
        }
        above = state;
    }
    light
}

/// The lowest y in a column that sky light reaches undimmed.
fn column_top<C: LitChunk>(chunk: &C, height: Height, x: usize, z: usize) -> i32 {
    if !height.sky {
        // No column is open, so the sky channel is never seeded.
        return height.max_y() + 16;
    }
    let mut above = BlockState::AIR;
    for section in (0..height.sections).rev() {
        let bottom = height.min_y + section as i32 * 16;
        if chunk.is_section_empty(section) {
            // Air below air never stops it, so only the first step matters.
            if stops_sky(above, BlockState::AIR) {
                return bottom + 16;
            }
            above = BlockState::AIR;
            continue;
        }
        for y in (bottom..bottom + 16).rev() {
            let below = chunk.block(x, y, z);
            if stops_sky(above, below) {
                return y + 1;
            }
            above = below;
        }
    }
    // Through the bottom of the world and the light section below it.
    if stops_sky(above, BlockState::AIR) {
        height.min_y
    } else {
        height.min_light_y()
    }
}

fn column_tops<C: LitChunk>(chunk: &C, height: Height) -> [i32; 256] {
    if !height.sky {
        return [height.max_y() + 16; 256];
    }
    let mut tops = [i32::MIN; 256];
    let mut above = [BlockState::AIR; 256];
    let mut remaining = 256usize;
    let mut all_above_air = true;
    for section in (0..height.sections).rev() {
        let bottom = height.min_y + section as i32 * 16;
        if chunk.is_section_empty(section) {
            if all_above_air {
                continue;
            }
            for col in 0..256 {
                if tops[col] != i32::MIN || above[col] == BlockState::AIR {
                    continue;
                }
                if stops_sky(above[col], BlockState::AIR) {
                    tops[col] = bottom + 16;
                    remaining -= 1;
                    if remaining == 0 {
                        return tops;
                    }
                } else {
                    above[col] = BlockState::AIR;
                }
            }
            all_above_air = true;
            continue;
        }
        if let Some(state) = chunk.uniform_block(section) {
            if state.data().light_block != 0 {
                for top in &mut tops {
                    if *top == i32::MIN {
                        *top = bottom + 16;
                    }
                }
                return tops;
            }
            let stops_self = stops_sky(state, state);
            for col in 0..256 {
                if tops[col] != i32::MIN {
                    continue;
                }
                if stops_sky(above[col], state) {
                    tops[col] = bottom + 16;
                    remaining -= 1;
                } else if stops_self {
                    tops[col] = bottom + 15;
                    remaining -= 1;
                } else {
                    above[col] = state;
                }
            }
            if remaining == 0 {
                return tops;
            }
            all_above_air = state == BlockState::AIR;
            continue;
        }
        all_above_air = false;
        for col in 0..256 {
            if tops[col] != i32::MIN {
                continue;
            }
            let (x, z) = (col & 15, col >> 4);
            let mut prev = above[col];
            let mut found = i32::MIN;
            for y in (bottom..bottom + 16).rev() {
                let below = chunk.block(x, y, z);
                if prev == BlockState::AIR && below == BlockState::AIR {
                    continue;
                }
                if stops_sky(prev, below) {
                    found = y + 1;
                    break;
                }
                prev = below;
            }
            if found != i32::MIN {
                tops[col] = found;
                remaining -= 1;
                if remaining == 0 {
                    return tops;
                }
            } else {
                above[col] = prev;
            }
        }
    }
    for col in 0..256 {
        if tops[col] == i32::MIN {
            tops[col] = if stops_sky(above[col], BlockState::AIR) {
                height.min_y
            } else {
                height.min_light_y()
            };
        }
    }
    tops
}
