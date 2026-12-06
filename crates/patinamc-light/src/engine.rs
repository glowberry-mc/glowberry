//! Spreading and removing light across loaded chunks.
//!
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
//! 4. The spreading pass runs from 15 down. Since every step costs at least
//!    one level, a voxel's level is final by the time its bucket is reached.
//! 5. Stored sections are trimmed, layers compacted, and the sections that
//!    changed are recorded for light update packets.

use patinamc_data::BlockState;

use crate::{
    chunk::{local_index, mask_range},
    occlusion,
};

/// A chunk the engine can light. The server implements this over its own chunks.
    /// The block at chunk-local `x` and `z` and world `y`, inside the world.
    fn block(&self, x: usize, y: i32, z: usize) -> BlockState;
    /// Whether a section of blocks (0 is the lowest) is all air.
    fn is_section_empty(&self, section: usize) -> bool;
    /// Whether a section may hold a block that emits light. False positives
    /// only cost a scan.
    fn may_emit_light(&self, section: usize) -> bool;
    fn light(&self) -> &ChunkLight;
    fn light_mut(&mut self) -> &mut ChunkLight;
}

/// The loaded chunks, by chunk coordinates. A chunk that isn't here blocks
/// light and has nothing stored for it.
pub trait LightWorld {
    fn chunk(&self, x: i32, z: i32) -> Option<&Self::Chunk>;
    fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Self::Chunk>;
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
}

impl Entry {
    fn new([x, y, z]: [i32; 3], level: u8) -> Self {
        Self {
            x,
            z,
            y: y as i16,
            level,
        }
    }

    fn pos(self) -> [i32; 3] {
        [self.x, i32::from(self.y), self.z]
    }
}

/// Queues and scratch space, reused so a steady state allocates nothing.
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
    /// Sections that may no longer need storing once the passes are done.
    trims: Vec<([i32; 2], u64)>,
    /// Changed sections reported for other chunks than the one written.
    reports: Vec<([i32; 2], Channel, u64)>,
    /// Chunks with changed sections waiting to be taken.
    changed: Vec<[i32; 2]>,
}

    pub fn new(height: Height) -> Self {
        Self {
            height,
            loads: Vec::new(),
            edits: Vec::new(),
            removals: Default::default(),
            spreads: Default::default(),
            area: Vec::new(),
            fresh: Vec::new(),
            trims: Vec::new(),
            reports: Vec::new(),
            changed: Vec::new(),
        }
    }

    /// A chunk was added to the world. Unlit chunks are lit; lit ones keep
    /// their light.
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

        let arrived = self.install(world, &loads);
        for &[x, z] in &arrived {
            self.add_area(world, x, z);
        }
        for &[x, _, z] in &edits {
            self.add_area(world, x >> 4, z >> 4);
        }
        for &[x, z] in &self.area {
            if let Some(chunk) = world.chunk_mut(x, z) {
                chunk.light_mut().make_all_concrete();
            }
        }

        self.seed_loads(world, &arrived);
        for &pos in &edits {
            self.seed_edit(world, pos);
        }

        for channel in Channel::BOTH {
            self.remove(world, channel);
        }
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
                if let Some(chunk) = world.chunk_mut(x + dx, z + dz) {
                    let light = chunk.light_mut();
                    if !light.in_area {
                        light.in_area = true;
                        self.area.push([x + dx, z + dz]);
                    }
                }
            }
        }
    }

    /// Reads what arriving chunks hold and settles their own stored
    /// sections, before anything is made concrete. Returns the chunks that
    /// are still loaded.
    fn install<W: LightWorld>(&mut self, world: &mut W, loads: &[[i32; 2]]) -> Vec<[i32; 2]> {
        let height = self.height;
        let mut arrived = Vec::new();
        for &[x, z] in loads {
            let Some(chunk) = world.chunk_mut(x, z) else {
                continue;
            };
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
            arrived.push([x, z]);
        }

        for &[x, z] in &arrived {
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
                }
            }
        }
        arrived
    }

    /// Reports arriving chunks' blocks, stores what their neighbours now
    /// need, and seeds the ones that need lighting.
    fn seed_loads<W: LightWorld>(&mut self, world: &mut W, arrived: &[[i32; 2]]) {
        for &[x, z] in arrived {
            let Some(chunk) = world.chunk(x, z) else {
                continue;
            };
            for index in bits(chunk.light().non_empty) {
                self.report_status(world, x, z, index);
            }
            for (nx, nz) in neighbours(x, z) {
                self.store_required(world, nx, nz);
            }
        }
        for i in 0..self.fresh.len() {
            let [x, z] = self.fresh[i];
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
                for (column, &top) in tops.iter().enumerate() {
                    for y in top.max(bottom)..bottom + 16 {
                        light.set(
                            Channel::Sky,
                            index,
                            (((y - bottom) as usize) << 8) | column,
                            15,
                        );
                    }
                }
            }
        }

        // Spread where the open sky meets a column that is shut further up.
        for (column, &top) in tops.iter().enumerate() {
            let (cx, cz) = (column & 15, column >> 4);
            let (wx, wz) = (x * 16 + cx as i32, z * 16 + cz as i32);
            let mut highest_neighbour = top + 1;
            for (nx, nz) in [(wx - 1, wz), (wx + 1, wz), (wx, wz - 1), (wx, wz + 1)] {
                if let Some(neighbour) = world.chunk(nx >> 4, nz >> 4) {
                    let neighbour_top = neighbour
                        .light()
                        .top((nx & 15) as usize, (nz & 15) as usize);
                    highest_neighbour = highest_neighbour.max(neighbour_top);
                }
            }
            for y in top..highest_neighbour.min(height.max_y() + 16) {
                self.spreads[Channel::Sky as usize][15].push(Entry::new([wx, y, wz], 15));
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
            for local in 0..4096 {
                let (cx, cz, y) = (local & 15, (local >> 4) & 15, bottom + (local >> 8) as i32);
                let emission = chunk.block(cx, y, cz).data().light_emission;
                if emission > 0 {
                    chunk
                        .light_mut()
                        .set(Channel::Block, section + 1, local, emission);
                    let pos = [x * 16 + cx as i32, y, z * 16 + cz as i32];
                    self.spreads[Channel::Block as usize][usize::from(emission)]
                        .push(Entry::new(pos, emission));
                }
            }
        }

        // Light already in lit neighbours, at the faces they share with this chunk.
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let Some(neighbour) = world.chunk(x + dx, z + dz) else {
                continue;
            };
            let light = neighbour.light();
            if !light.is_lit() {
                continue;
            }
            for channel in Channel::BOTH {
                for index in 0..height.light_sections() {
                        && *level <= 1
                    {
                        continue;
                    }
                    let bottom = min_light_y + index as i32 * 16;
                    for along in 0..16 {
                        // The neighbour's column at the face, and ours beside it.
                        let (nx, nz, ox, oz) = match (dx, dz) {
                            (-1, _) => (15, along, 0, along),
                            (1, _) => (0, along, 15, along),
                            (_, -1) => (along, 15, along, 0),
                            _ => (along, 0, along, 15),
                        };
                        let our_top = tops[oz * 16 + ox];
                        for y in bottom..bottom + 16 {
                            if channel == Channel::Sky && y >= our_top {
                                break;
                            }
                            let level = light.get(channel, index, local_index(nx, y, nz));
                            if level >= 2 {
                                let pos = [(x + dx) * 16 + nx as i32, y, (z + dz) * 16 + nz as i32];
                                self.spreads[channel as usize][usize::from(level)]
                                    .push(Entry::new(pos, level));
                            }
                        }
                    }
                }
            }
        }
    }

    fn seed_edit<W: LightWorld>(&mut self, world: &mut W, [x, y, z]: [i32; 3]) {
        let height = self.height;
        let (cx, cz) = (x >> 4, z >> 4);
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        let Some(chunk) = world.chunk_mut(cx, cz) else {
            return;
        };
        if !chunk.light().is_lit() || !(height.min_y..height.max_y()).contains(&y) {
            return;
        }

        // A section that gained its first block or lost its last.
        let section = ((y - height.min_y) >> 4) as usize;
        let index = section + 1;
        let empty = chunk.is_section_empty(section);
        let was_empty = chunk.light().non_empty >> index & 1 == 0;
        if empty != was_empty {
            chunk.light_mut().non_empty ^= 1 << index;
            if empty {
                let around = mask_range(index.saturating_sub(1), index + 2);
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        self.trims.push(([cx + dx, cz + dz], around));
                    }
                }
            } else {
                self.report_status(world, cx, cz, index);
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        self.store_required(world, cx + dx, cz + dz);
                    }
                }
            }
        }

        // The column's open-sky top.
        let Some(chunk) = world.chunk_mut(cx, cz) else {
            return;
        };
        let old_top = chunk.light().top(lx, lz);
        let new_top = column_top(chunk, height, lx, lz);
        chunk.light_mut().set_top(lx, lz, new_top);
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

    /// Clears what may have been lit through removed levels.
    fn remove<W: LightWorld>(&mut self, world: &mut W, channel: Channel) {
        while let Some(entry) = self.removals[channel as usize].pop() {
            let from = entry.pos();
            let Some(chunk) = world.chunk_mut(entry.x >> 4, entry.z >> 4) else {
                continue;
            };
            // Neighbours in the same chunk share its borrow; the rest look theirs up.
            let mut across = [None; 6];
            for (i, direction) in Direction::ALL.into_iter().enumerate() {
                let pos = direction.step(from);
                if same_chunk(from, pos) {
                    self.remove_at(chunk, channel, entry.level, pos);
                } else {
                    across[i] = Some(pos);
                }
            }
            for pos in across.into_iter().flatten() {
                if let Some(chunk) = world.chunk_mut(pos[0] >> 4, pos[2] >> 4) {
                    self.remove_at(chunk, channel, entry.level, pos);
                }
            }
        }
    }

        &mut self,
        chunk: &mut C,
        channel: Channel,
        removed: u8,
        pos: [i32; 3],
    ) {
        let Some(level) = level_in(chunk, self.height, channel, pos) else {
            return;
        };
        if level == 0 {
            return;
        }
        let base = base_in(chunk, self.height, channel, pos);
        if level <= base || level >= removed {
            // Lit independently: it spreads again over what was cleared.
            self.spreads[channel as usize][usize::from(level)].push(Entry::new(pos, level));
            return;
        }
        self.set_in(chunk, channel, pos, base);
        self.removals[channel as usize].push(Entry::new(pos, level));
        if base > 0 {
            self.spreads[channel as usize][usize::from(base)].push(Entry::new(pos, base));
        }
    }

    /// Spreads light from the brightest queued voxels down.
    fn spread<W: LightWorld>(&mut self, world: &mut W, channel: Channel) {
        for level in (2..16u8).rev() {
            while let Some(entry) = self.spreads[channel as usize][usize::from(level)].pop() {
                let from = entry.pos();
                let Some(chunk) = world.chunk_mut(entry.x >> 4, entry.z >> 4) else {
                    continue;
                };
                let Some(source) = probe_in(chunk, self.height, channel, from) else {
                    continue;
                };
                // Superseded: removed since, or queued again brighter.
                if source.level != level {
                    continue;
                }
                let mut across = [None; 6];
                for (i, direction) in Direction::ALL.into_iter().enumerate() {
                    let pos = direction.step(from);
                    if same_chunk(from, pos) {
                        self.spread_to(chunk, channel, source.state, level, direction, pos);
                    } else {
                        across[i] = Some((direction, pos));
                    }
                }
                for (direction, pos) in across.into_iter().flatten() {
                    if let Some(chunk) = world.chunk_mut(pos[0] >> 4, pos[2] >> 4) {
                        self.spread_to(chunk, channel, source.state, level, direction, pos);
                    }
                }
            }
        }
        // Level 1 and 0 entries can't light anything.
        self.spreads[channel as usize][0].clear();
        self.spreads[channel as usize][1].clear();
    }

        &mut self,
        chunk: &mut C,
        channel: Channel,
        from: BlockState,
        level: u8,
        direction: Direction,
        pos: [i32; 3],
    ) {
        let Some(current) = level_in(chunk, self.height, channel, pos) else {
            return;
        };
        // Most neighbours are already as bright as this could make them.
        if current >= level - 1 {
            return;
        }
        let state = block_in(chunk, self.height, pos);
            return;
        }
        let lit = level.saturating_sub(state.data().light_block.max(1));
        if lit > current {
            self.set_in(chunk, channel, pos, lit);
            if lit >= 2 {
                self.spreads[channel as usize][usize::from(lit)].push(Entry::new(pos, lit));
            }
        }
    }

    /// Trims stored sections, compacts layers, and records what changed.
    fn finish<W: LightWorld>(&mut self, world: &mut W) {
        let height = self.height;
        for &([x, z], candidates) in &self.trims {
            let required = required_sections(world, x, z, height);
            if let Some(chunk) = world.chunk_mut(x, z) {
                let light = chunk.light_mut();
                light.stored &= !(candidates & !required);
            }
        }
        self.trims.clear();

        for &([x, z], channel, mask) in &self.reports {
            if let Some(chunk) = world.chunk_mut(x, z) {
                mark_changed(&mut self.changed, chunk.light_mut(), [x, z], channel, mask);
            }
        }
        self.reports.clear();

        for &[x, z] in &self.fresh {
            if let Some(chunk) = world.chunk_mut(x, z) {
                let light = chunk.light_mut();
                light.changed = [0; 2];
                light.set_lit();
            }
        }
        self.fresh.clear();

        for &[x, z] in &self.area {
            if let Some(chunk) = world.chunk_mut(x, z) {
                let light = chunk.light_mut();
                light.in_area = false;
                light.compact();
            }
        }
        self.area.clear();
    }

    /// Stores every section the rule now asks for in one chunk. A newly
    /// stored layer holds data if it has any light.
    fn store_required<W: LightWorld>(&mut self, world: &mut W, x: i32, z: i32) {
        let required = required_sections(world, x, z, self.height);
        let Some(chunk) = world.chunk_mut(x, z) else {
            return;
        };
        let light = chunk.light_mut();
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
    fn report_status<W: LightWorld>(&mut self, world: &mut W, x: i32, z: i32, index: usize) {
        let mask = mask_range(index.saturating_sub(2), index + 3) & self.height.light_mask();
        for dz in -2..=2 {
            for dx in -2..=2 {
                if let Some(chunk) = world.chunk_mut(x + dx, z + dz) {
                    for channel in Channel::BOTH {
                        mark_changed(
                            &mut self.changed,
                            chunk.light_mut(),
                            [x + dx, z + dz],
                            channel,
                            mask,
                        );
                    }
                }
            }
        }
    }

    /// Sets a level and returns the old one.
    fn set_level<W: LightWorld>(
        &mut self,
        world: &mut W,
        channel: Channel,
        pos: [i32; 3],
        level: u8,
    ) -> u8 {
        match world.chunk_mut(pos[0] >> 4, pos[2] >> 4) {
            Some(chunk) => self.set_in(chunk, channel, pos, level),
            None => 0,
        }
    }

    /// Sets a level in the chunk holding `pos` and returns the old one. A
    /// change in a stored section is reported for every section the voxel
    /// and its neighbours touch, as vanilla reports it.
        &mut self,
        chunk: &mut C,
        channel: Channel,
        [x, y, z]: [i32; 3],
        level: u8,
    ) -> u8 {
        let height = self.height;
        let Some(index) = height.light_index(y) else {
            return 0;
        };
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        let light = chunk.light_mut();
        let local = local_index(lx, y, lz);
        let old = light.get(channel, index, local);
        if !light.set(channel, index, local, level) || light.stored >> index & 1 == 0 {
            return old;
        }
        let ly = y & 15;
        let sections = mask_range(
            if ly == 0 {
                index.saturating_sub(1)
            } else {
                index
            },
            if ly == 15 { index + 2 } else { index + 1 },
        ) & height.light_mask();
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
        old
    }
}

fn mark_changed(
    list: &mut Vec<[i32; 2]>,
    light: &mut ChunkLight,
    pos: [i32; 2],
    channel: Channel,
    mask: u64,
) {
    if mask == 0 {
        return;
    }
    if light.changed == [0; 2] {
        list.push(pos);
    }
    light.changed[channel as usize] |= mask;
}

/// What the passes need to know about one voxel.
struct Voxel {
    state: BlockState,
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
    probe_in(world.chunk(pos[0] >> 4, pos[2] >> 4)?, height, channel, pos)
}

/// Looks at a voxel in the chunk that holds it.
    chunk: &C,
    height: Height,
    channel: Channel,
    pos: [i32; 3],
) -> Option<Voxel> {
    let level = level_in(chunk, height, channel, pos)?;
    Some(Voxel {
        state: block_in(chunk, height, pos),
        level,
        base: base_in(chunk, height, channel, pos),
    })
}

    chunk: &C,
    height: Height,
    channel: Channel,
    [x, y, z]: [i32; 3],
) -> Option<u8> {
    let index = height.light_index(y)?;
    let local = local_index((x & 15) as usize, y, (z & 15) as usize);
    Some(chunk.light().get(channel, index, local))
}

    if (height.min_y..height.max_y()).contains(&y) {
        chunk.block((x & 15) as usize, y, (z & 15) as usize)
    } else {
        BlockState::AIR
    }
}

/// The level a voxel has on its own: its emission, or 15 under open sky.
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

fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (mask != 0).then(|| {
            let index = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            index
        })
    })
}

/// Whether straight-down sky light stops between two vertically touching blocks.
fn stops_sky(above: BlockState, below: BlockState) -> bool {
}

/// The lowest y in a column that sky light reaches undimmed.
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

    std::array::from_fn(|i| column_top(chunk, height, i & 15, i >> 4))
}
