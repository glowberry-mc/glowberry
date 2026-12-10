//! Block and biome storage for one 16x16x16 section.
//!
//! Blocks use vanilla's bit widths and packing exactly (see docs/memory.md),
//! so the network encoding is a straight copy of the words, and so is loading
//! from disk whenever the disk width is one PatinaMC keeps in memory. A section
//! holding a single state, which covers most of the sky and deep stone, costs
//! no heap.

use bytes::{BufMut, BytesMut};
use patinamc_data::{BLOCK_STATE_COUNT, BlockState, SyncedRegistry};
use patinamc_protocol::WriteExt;

/// Entries in a section.
const ENTRIES: usize = 4096;
/// Biome cells in a section: 4x4x4.
const BIOME_CELLS: usize = 64;

/// Bits per entry once the palette is dropped and entries are global state ids.
const GLOBAL_BITS: u8 = ceil_log2(BLOCK_STATE_COUNT as usize);

const fn ceil_log2(n: usize) -> u8 {
    if n <= 1 {
        0
    } else {
        (usize::BITS - (n - 1).leading_zeros()) as u8
    }
}

/// Vanilla's in-memory width for a palette of `len` states.
fn bits_for(len: usize) -> u8 {
    match ceil_log2(len) {
        0 => 0,
        1..=4 => 4,
        bits @ 5..=8 => bits,
        _ => GLOBAL_BITS,
    }
}

/// Vanilla's disk width for a palette of `len` entries. Disk always keeps a
/// local palette, so past 8 bits it only grows as far as the palette needs.
fn disk_bits(len: usize, min_bits: u8) -> u8 {
    match ceil_log2(len) {
        0 => 0,
        bits => bits.max(min_bits),
    }
}

/// Packs `values` at `bits` each, never spanning a long.
fn pack(mut values: impl ExactSizeIterator<Item = u16>, bits: u8) -> Box<[u64]> {
    let per_word = 64 / usize::from(bits);
    let mut words = vec![0u64; values.len().div_ceil(per_word)].into_boxed_slice();
    let shifts = (0..per_word * usize::from(bits)).step_by(usize::from(bits));
    for word in &mut words {
        for (shift, value) in shifts.clone().zip(&mut values) {
            *word |= u64::from(value) << shift;
        }
    }
    words
}

fn unpack(words: &[u64], bits: u8, index: usize) -> usize {
    let per_word = 64 / bits as usize;
    let shift = (index % per_word) as u32 * u32::from(bits);
    ((words[index / per_word] >> shift) & ((1 << bits) - 1)) as usize
}

/// Why stored section data can't be used.
#[derive(Debug, thiserror::Error)]
pub enum DiskError {
    #[error("{kind} data refers to palette entry {index} of {len}")]
    PaletteIndex {
        kind: &'static str,
        index: usize,
        len: usize,
    },
    #[error("{kind} data has {got} longs, expected {expected}")]
    Length {
        kind: &'static str,
        got: usize,
        expected: usize,
    },
}

/// A disk container: a local palette, already mapped to ids, and its longs.
pub struct DiskContainer<T> {
    pub palette: Vec<T>,
    pub data: Option<Box<[u64]>>,
}

/// Maps each entry to its index in a palette built in first-appearance
/// order, which is how vanilla compacts a container before saving it.
fn compact<T: Copy + PartialEq>(entries: impl Iterator<Item = T>) -> (Vec<T>, Vec<u16>) {
    let mut palette: Vec<T> = Vec::new();
    let mut last: Option<(T, u16)> = None;
    let indices = entries
        .map(|entry| match last {
            // Runs are common, so skip the search for a repeat.
            Some((value, index)) if value == entry => index,
            _ => {
                let index = match palette.iter().position(|&p| p == entry) {
                    Some(i) => i,
                    None => {
                        palette.push(entry);
                        palette.len() - 1
                    }
                } as u16;
                last = Some((entry, index));
                index
            }
        })
        .collect();
    (palette, indices)
}

#[derive(Clone)]
pub enum Blocks {
    Uniform(BlockState),
    Packed(Box<Packed>),
}

/// For each width, how many entries share a word and a multiplier that
/// divides an entry's index by that count: reading a block is the hottest
/// thing the server does, and a division costs more than the rest of it.
/// The multiplier is exact for every index in a section.
const SLOTS: [(u32, u64); GLOBAL_BITS as usize + 1] = {
    let mut slots = [(0, 0); GLOBAL_BITS as usize + 1];
    let mut bits = 1;
    while bits < slots.len() {
        let per_word = 64 / bits as u32;
        slots[bits] = (per_word, (1 << 24) / per_word as u64 + 1);
        bits += 1;
    }
    slots
};

#[derive(Clone)]
pub struct Packed {
    bits: u8,
    /// Indexed by the stored values. Empty at the global width, where stored
    /// values are the state ids themselves.
    palette: Vec<BlockState>,
    words: Box<[u64]>,
}

impl Packed {
    fn new(bits: u8, palette: Vec<BlockState>) -> Self {
        let per_word = 64 / bits as usize;
        Self {
            bits,
            palette,
            words: vec![0; ENTRIES.div_ceil(per_word)].into_boxed_slice(),
        }
    }

    fn is_global(&self) -> bool {
        self.bits == GLOBAL_BITS
    }

    fn slot(&self, index: usize) -> (usize, u32) {
        let (per_word, reciprocal) = SLOTS[usize::from(self.bits)];
        let word = (index as u64 * reciprocal) >> 24;
        let within = index as u32 - word as u32 * per_word;
        (word as usize, within * u32::from(self.bits))
    }

    fn raw(&self, index: usize) -> u64 {
        let (word, shift) = self.slot(index);
        (self.words[word] >> shift) & ((1 << self.bits) - 1)
    }

    /// Reads in storage order, taking the entries from one word at a time.
    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        let bits = usize::from(self.bits);
        let mask = (1 << bits) - 1;
        let used_bits = 64 / bits * bits;
        self.words
            .iter()
            .flat_map(move |&word| {
                (0..used_bits)
                    .step_by(bits)
                    .map(move |shift| ((word >> shift) & mask) as usize)
            })
            .take(ENTRIES)
    }

    fn set_raw(&mut self, index: usize, value: u64) {
        let (word, shift) = self.slot(index);
        let mask = ((1u64 << self.bits) - 1) << shift;
        self.words[word] = (self.words[word] & !mask) | (value << shift);
    }

    pub(super) fn get(&self, index: usize) -> BlockState {
        let raw = self.raw(index);
        if self.is_global() {
            BlockState(raw as u16)
        } else {
            self.palette[raw as usize]
        }
    }

    /// The stored value for `state`, growing the palette or width if needed.
    fn value_for(&mut self, state: BlockState) -> u64 {
        if self.is_global() {
            return u64::from(state.0);
        }
        if let Some(i) = self.palette.iter().position(|&s| s == state) {
            return i as u64;
        }
        self.palette.push(state);
        let bits = bits_for(self.palette.len());
        if bits != self.bits {
            self.repack(bits);
            if self.is_global() {
                return u64::from(state.0);
            }
        }
        (self.palette.len() - 1) as u64
    }

    fn repack(&mut self, bits: u8) {
        let palette = if bits == GLOBAL_BITS {
            Vec::new()
        } else {
            self.palette.clone()
        };
        let mut next = Packed::new(bits, palette);
        for i in 0..ENTRIES {
            let value = if next.is_global() {
                u64::from(self.get(i).0)
            } else {
                self.raw(i)
            };
            next.set_raw(i, value);
        }
        *self = next;
    }
}

impl Blocks {
    /// Heap bytes behind these blocks, for measurements.
    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Uniform(_) => 0,
            Self::Packed(packed) => {
                size_of::<Packed>()
                    + size_of_val(&packed.palette[..])
                    + size_of_val(&packed.words[..])
            }
        }
    }

    pub fn get(&self, index: usize) -> BlockState {
        match self {
            Blocks::Uniform(state) => *state,
            Blocks::Packed(packed) => packed.get(index),
        }
    }

    /// Sets one entry and returns what was there.
    pub fn set(&mut self, index: usize, state: BlockState) -> BlockState {
        let packed = match self {
            Blocks::Uniform(old) if *old == state => return state,
            Blocks::Uniform(old) => {
                *self = Blocks::Packed(Box::new(Packed::new(4, vec![*old])));
                let Blocks::Packed(packed) = self else {
                    unreachable!()
                };
                packed
            }
            Blocks::Packed(packed) => packed,
        };
        let old = packed.get(index);
        let value = packed.value_for(state);
        packed.set_raw(index, value);
        old
    }

    /// Whether `f` holds for any state the palette can hold. A local palette
    /// may still list a state no entry uses any more.
    pub fn any_state(&self, mut f: impl FnMut(BlockState) -> bool) -> bool {
        match self {
            Blocks::Uniform(state) => f(*state),
            Blocks::Packed(packed) if packed.is_global() => (0..ENTRIES).any(|i| f(packed.get(i))),
            Blocks::Packed(packed) => packed.palette.iter().any(|&state| f(state)),
        }
    }

    /// Calls `f` with each state present and how many entries hold it.
    pub fn count(&self, mut f: impl FnMut(BlockState, u16)) {
        match self {
            Blocks::Uniform(state) => f(*state, ENTRIES as u16),
            Blocks::Packed(packed) if packed.is_global() => {
                (0..ENTRIES).for_each(|i| f(packed.get(i), 1));
            }
            Blocks::Packed(packed) => {
                let mut counts = vec![0u16; packed.palette.len()];
                packed.indices().for_each(|i| counts[i] += 1);
                for (state, count) in packed.palette.iter().zip(counts) {
                    if count > 0 {
                        f(*state, count);
                    }
                }
            }
        }
    }

    /// Packs a whole section of state ids and counts its non-air, fluid and
    /// randomly ticking blocks in one pass, avoiding a temporary heap vector
    /// and a second unpack pass.
    pub fn from_states_counted(states: &[u16; ENTRIES]) -> (Self, u16, u16, u16) {
        if states[1..].iter().all(|&id| id == states[0]) {
            let state = BlockState(states[0]);
            let data = state.data();
            let non_air = if data.is_air() { 0 } else { ENTRIES as u16 };
            let fluids = if !data.is_air() && !data.fluid.is_empty() {
                ENTRIES as u16
            } else {
                0
            };
                ENTRIES as u16
            } else {
                0
            };
            return (Blocks::Uniform(state), non_air, fluids, random);
        }
        let mut palette: Vec<BlockState> = Vec::with_capacity(16);
        let mut counts = [0u16; 256];
        let mut overflow_counts: Vec<u16> = Vec::new();
        let mut indices = [0u16; ENTRIES];
        let mut last: Option<(u16, u16)> = None;
        for (slot, &raw) in indices.iter_mut().zip(states.iter()) {
            let idx = if let Some((_, cached)) = last.filter(|&(prev, _)| prev == raw) {
                cached
            } else {
                let state = BlockState(raw);
                let idx = match palette.iter().position(|&p| p == state) {
                    Some(i) => i,
                    None => {
                        palette.push(state);
                        palette.len() - 1
                    }
                } as u16;
                last = Some((raw, idx));
                idx
            };
            *slot = idx;
            let i = usize::from(idx);
            if i < counts.len() {
                counts[i] += 1;
            } else {
                let over = i - counts.len();
                if overflow_counts.len() <= over {
                    overflow_counts.resize(over + 1, 0);
                }
                overflow_counts[over] += 1;
            }
        }
        let (mut non_air, mut fluids, mut random) = (0u16, 0u16, 0u16);
        for (i, &state) in palette.iter().enumerate() {
            let count = if i < counts.len() {
                counts[i]
            } else {
                overflow_counts[i - counts.len()]
            };
            let data = state.data();
                random += count;
            }
            if !data.is_air() {
                non_air += count;
                if !data.fluid.is_empty() {
                    fluids += count;
                }
            }
        }
        let bits = bits_for(palette.len());
        let packed = if bits == GLOBAL_BITS {
            Packed {
                bits,
                palette: Vec::new(),
                words: pack(states.iter().copied(), bits),
            }
        } else {
            Packed {
                bits,
                palette,
                words: pack(indices.iter().copied(), bits),
            }
        };
        (Blocks::Packed(Box::new(packed)), non_air, fluids, random)
    }

    /// Builds the in-memory form from a disk container. Where the disk width
    /// is one PatinaMC keeps (4 to 8 bits) the longs are used as they are;
    /// wider local palettes are expanded to global ids, as vanilla does.
    pub fn from_disk(disk: DiskContainer<BlockState>) -> Result<Self, DiskError> {
        let DiskContainer { palette, data } = disk;
        let bits = disk_bits(palette.len(), 4);
        if bits == 0 {
            return Ok(Blocks::Uniform(palette[0]));
        }
        let words = check_data(data, bits, ENTRIES, "block")?;
        check_indices(&words, bits, palette.len(), ENTRIES, "block")?;
        if bits <= 8 {
            return Ok(Blocks::Packed(Box::new(Packed {
                bits,
                palette,
                words,
            })));
        }
        let ids = (0..ENTRIES).map(|i| palette[unpack(&words, bits, i)].0);
        Ok(Blocks::Packed(Box::new(Packed {
            bits: GLOBAL_BITS,
            palette: Vec::new(),
            words: pack(ids, GLOBAL_BITS),
        })))
    }

    /// The disk form: compacted in first-appearance order, then packed at
    /// the disk width. A loaded section that hasn't changed comes out with
    /// its original palette, so its longs are copied rather than repacked.
    pub fn to_disk(&self) -> DiskContainer<BlockState> {
        let packed = match self {
            Blocks::Uniform(state) => {
                return DiskContainer {
                    palette: vec![*state],
                    data: None,
                };
            }
            Blocks::Packed(packed) => packed,
        };
        let (palette, indices) = if packed.is_global() {
            let mut palette: Vec<BlockState> = Vec::new();
            let mut indices = [0u16; ENTRIES];
            let mut last: Option<(BlockState, u16)> = None;
            for (slot, raw) in indices.iter_mut().zip(packed.indices()) {
                let state = BlockState(raw as u16);
                let idx = match last {
                    Some((value, index)) if value == state => index,
                    _ => {
                        let index = match palette.iter().position(|&p| p == state) {
                            Some(i) => i,
                            None => {
                                palette.push(state);
                                palette.len() - 1
                            }
                        } as u16;
                        last = Some((state, index));
                        index
                    }
                };
                *slot = idx;
            }
            (palette, indices)
        } else {
            // Local words already contain indices. Each index needs looking
            // up only on its first appearance in the compacted palette.
            let mut palette = Vec::with_capacity(packed.palette.len());
            let mut remap = [u16::MAX; 256];
            let mut indices = [0u16; ENTRIES];
            for (slot, index) in indices.iter_mut().zip(packed.indices()) {
                let new_index = &mut remap[index];
                if *new_index == u16::MAX {
                    let state = packed.palette[index];
                    let compacted = palette
                        .iter()
                        .position(|&entry| entry == state)
                        .unwrap_or_else(|| {
                            palette.push(state);
                            palette.len() - 1
                        });
                    *new_index = compacted as u16;
                }
                *slot = *new_index;
            }
            (palette, indices)
        };
        let bits = disk_bits(palette.len(), 4);
        let data = if bits == 0 {
            None
        } else if bits == packed.bits && palette == packed.palette {
            Some(packed.words.clone())
        } else {
            Some(pack(indices.iter().copied(), bits))
        };
        DiskContainer { palette, data }
    }

    /// The network form: bits per entry, palette, then the packed words.
    pub fn write(&self, out: &mut BytesMut) {
        match self {
            Blocks::Uniform(state) => {
                out.put_u8(0);
                out.put_varint(i32::from(state.0));
            }
            Blocks::Packed(packed) => {
                out.put_u8(packed.bits);
                if !packed.is_global() {
                    out.put_varint(packed.palette.len() as i32);
                    packed
                        .palette
                        .iter()
                        .for_each(|s| out.put_varint(i32::from(s.0)));
                }
                packed.words.iter().for_each(|&w| out.put_u64(w));
            }
        }
    }
}

fn check_data(
    data: Option<Box<[u64]>>,
    bits: u8,
    entries: usize,
    kind: &'static str,
) -> Result<Box<[u64]>, DiskError> {
    let expected = entries.div_ceil(64 / bits as usize);
    let got = data.as_ref().map_or(0, |d| d.len());
    match data {
        Some(words) if got == expected => Ok(words),
        _ => Err(DiskError::Length {
            kind,
            got,
            expected,
        }),
    }
}

/// Every stored value must name a palette entry, or reads would panic later.
/// Skipped when the width can't express an out-of-range value.
fn check_indices(
    words: &[u64],
    bits: u8,
    len: usize,
    entries: usize,
    kind: &'static str,
) -> Result<(), DiskError> {
    if len >= 1 << bits {
        return Ok(());
    }
    match (0..entries)
        .map(|i| unpack(words, bits, i))
        .find(|&v| v >= len)
    {
        Some(index) => Err(DiskError::PaletteIndex { kind, index, len }),
        None => Ok(()),
    }
}

/// Biome ids are network ids in the synced biome registry.
#[derive(Clone)]
pub enum Biomes {
    Uniform(u16),
    /// One per 4x4x4 cell, in YZX order.
    Mixed(Box<[u16; BIOME_CELLS]>),
}

impl Biomes {
    /// Heap bytes behind these biomes, for measurements.
    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Uniform(_) => 0,
            Self::Mixed(cells) => size_of_val(&**cells),
        }
    }

    pub fn get(&self, index: usize) -> u16 {
        match self {
            Biomes::Uniform(id) => *id,
            Biomes::Mixed(cells) => cells[index],
        }
    }

    /// From the 64 cells of a section, in YZX order.
    pub fn from_cells(cells: &[u16; BIOME_CELLS]) -> Self {
        if cells.iter().all(|&id| id == cells[0]) {
            Biomes::Uniform(cells[0])
        } else {
            Biomes::Mixed(Box::new(*cells))
        }
    }

    pub fn from_disk(disk: DiskContainer<u16>) -> Result<Self, DiskError> {
        let DiskContainer { palette, data } = disk;
        let bits = disk_bits(palette.len(), 1);
        if bits == 0 {
            return Ok(Biomes::Uniform(palette[0]));
        }
        let words = check_data(data, bits, BIOME_CELLS, "biome")?;
        check_indices(&words, bits, palette.len(), BIOME_CELLS, "biome")?;
        let cells = std::array::from_fn(|i| palette[unpack(&words, bits, i)]);
        Ok(Biomes::Mixed(Box::new(cells)))
    }

    pub fn to_disk(&self) -> DiskContainer<u16> {
        match self {
            Biomes::Uniform(id) => DiskContainer {
                palette: vec![*id],
                data: None,
            },
            Biomes::Mixed(cells) => {
                let (palette, indices) = compact(cells.iter().copied());
                let bits = disk_bits(palette.len(), 1);
                let data = (bits > 0).then(|| pack(indices.into_iter(), bits));
                DiskContainer { palette, data }
            }
        }
    }

    /// The network form. Up to 8 biomes use a local palette of 1 to 3 bits,
    /// more use global ids, as vanilla's biome strategy does.
    pub fn write(&self, out: &mut BytesMut) {
        let cells = match self {
            Biomes::Uniform(id) => {
                out.put_u8(0);
                out.put_varint(i32::from(*id));
                return;
            }
            Biomes::Mixed(cells) => cells,
        };
        let (palette, indices) = compact(cells.iter().copied());
        let local_bits = ceil_log2(palette.len());
        let words = match local_bits {
            0 => {
                out.put_u8(0);
                out.put_varint(i32::from(palette[0]));
                return;
            }
            1..=3 => {
                out.put_u8(local_bits);
                out.put_varint(palette.len() as i32);
                palette.iter().for_each(|&id| out.put_varint(i32::from(id)));
                pack(indices.into_iter(), local_bits)
            }
            _ => {
                let biomes = SyncedRegistry::get("minecraft:worldgen/biome")
                    .expect("vanilla has biomes")
                    .entries
                    .len();
                let bits = ceil_log2(biomes);
                out.put_u8(bits);
                pack(cells.iter().copied(), bits)
            }
        };
        words.iter().for_each(|&w| out.put_u64(w));
    }
}

/// Index of a block within its section, in vanilla's YZX order.
pub fn section_index(x: usize, y: usize, z: usize) -> usize {
    (y << 8) | (z << 4) | x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_through_every_width_and_keeps_contents() {
        let mut blocks = Blocks::Uniform(BlockState::AIR);
        // 300 distinct states forces linear, hashmap and global widths in turn.
        for i in 0..ENTRIES {
            blocks.set(i, BlockState((i % 300) as u16 + 1));
        }
        for i in 0..ENTRIES {
            assert_eq!(blocks.get(i), BlockState((i % 300) as u16 + 1));
        }
        let Blocks::Packed(packed) = &blocks else {
            panic!()
        };
        assert_eq!(packed.bits, GLOBAL_BITS);
    }

    #[test]
    fn small_palettes_use_four_bits() {
        let mut blocks = Blocks::Uniform(BlockState::AIR);
        assert_eq!(blocks.set(5, BlockState(1)), BlockState::AIR);
        assert_eq!(blocks.get(5), BlockState(1));
        assert_eq!(blocks.get(4), BlockState::AIR);
        let Blocks::Packed(packed) = &blocks else {
            panic!()
        };
        assert_eq!((packed.bits, packed.words.len()), (4, 256));
    }

    #[test]
    fn global_width_matches_vanilla() {
        // 35,723 states in 26.3 need 16 bits.
        assert_eq!(GLOBAL_BITS, 16);
    }

    /// A section with `distinct` states, its palette in first-appearance
    /// order as vanilla saves it.
    fn section(distinct: usize) -> (Vec<BlockState>, Vec<u16>) {
        let palette: Vec<_> = (0..distinct)
            .map(|i| BlockState(i as u16 * 3 + 1))
            .collect();
        let indices = (0..ENTRIES)
            .map(|i| if i < distinct { i } else { i * 7 % distinct } as u16)
            .collect();
        (palette, indices)
    }

    #[test]
    fn disk_widths_match_vanilla_at_every_palette_size() {
        // Palette sizes at each width boundary, with vanilla's disk and memory
        // widths: disk keeps a local palette past 8 bits, memory goes global.
        let cases = [
            (2, 4, 4),
            (16, 4, 4),
            (17, 5, 5),
            (32, 5, 5),
            (33, 6, 6),
            (64, 6, 6),
            (65, 7, 7),
            (128, 7, 7),
            (129, 8, 8),
            (256, 8, 8),
            (257, 9, GLOBAL_BITS),
            (512, 9, GLOBAL_BITS),
            (513, 10, GLOBAL_BITS),
            (1500, 11, GLOBAL_BITS),
        ];
        for (distinct, disk, memory) in cases {
            let (palette, indices) = section(distinct);
            let words = pack(indices.iter().copied(), disk);
            // 64 / bits values per long: 256 longs at 4 bits, 456 at 9.
            assert_eq!(words.len(), ENTRIES.div_ceil(64 / disk as usize));
            let blocks = Blocks::from_disk(DiskContainer {
                palette: palette.clone(),
                data: Some(words.clone()),
            })
            .unwrap();
            let Blocks::Packed(packed) = &blocks else {
                panic!()
            };
            assert_eq!(packed.bits, memory, "{distinct} states");
            if memory == disk {
                assert_eq!(packed.words, words, "copied straight across");
            }
            for i in [0, 1, 777, ENTRIES - 1] {
                assert_eq!(blocks.get(i), palette[usize::from(indices[i])]);
            }

            let back = blocks.to_disk();
            assert_eq!(back.palette, palette);
            assert_eq!(back.data.as_deref(), Some(&words[..]), "{distinct} states");
        }
    }

    #[test]
    fn saving_compacts_like_vanilla() {
        let mut blocks = Blocks::Uniform(BlockState(5));
        blocks.set(10, BlockState(9));
        blocks.set(3, BlockState(7));
        blocks.set(10, BlockState(5));
        // 9 is gone and 7 now appears first after 5: palette [5, 7].
        let disk = blocks.to_disk();
        assert_eq!(disk.palette, [BlockState(5), BlockState(7)]);
        let words = disk.data.unwrap();
        assert_eq!(words[0], 1 << 12);

        blocks.set(3, BlockState(5));
        let disk = blocks.to_disk();
        assert_eq!((disk.palette, disk.data), (vec![BlockState(5)], None));
    }

    #[test]
    fn rejects_values_past_the_palette() {
        let mut words = vec![0u64; 256].into_boxed_slice();
        words[100] = 3 << 8;
        let result = Blocks::from_disk(DiskContainer {
            palette: vec![BlockState(1), BlockState(2), BlockState(3)],
            data: Some(words),
        });
        assert!(matches!(
            result,
            Err(DiskError::PaletteIndex { index: 3, .. })
        ));
        let short = Blocks::from_disk(DiskContainer {
            palette: vec![BlockState(1), BlockState(2)],
            data: Some(vec![0; 255].into_boxed_slice()),
        });
        assert!(matches!(short, Err(DiskError::Length { got: 255, .. })));
    }

    #[test]
    fn biome_widths_match_vanilla() {
        // Disk: 1, 2 and 3 bits, then as many as the palette needs.
        for (distinct, bits, longs) in [(2, 1, 1), (3, 2, 2), (5, 3, 4), (9, 4, 4), (17, 5, 6)] {
            let cells: [u16; 64] = std::array::from_fn(|i| (i % distinct) as u16 * 2);
            let biomes = Biomes::Mixed(Box::new(cells));
            let disk = biomes.to_disk();
            assert_eq!(disk.palette.len(), distinct);
            let data = disk.data.clone().unwrap();
            assert_eq!(data.len(), longs, "{distinct} biomes at {bits} bits");
            let Biomes::Mixed(back) = Biomes::from_disk(disk).unwrap() else {
                panic!()
            };
            assert_eq!(*back, cells);
        }
    }

    #[test]
    fn counted_packing_handles_highest_state_first() {
        for rest in [0u16, 1] {
            let mut states = [rest; ENTRIES];
            // The registry's last state, the closest a real id gets to the old
            // `u16::MAX` sentinel (which is no valid state).
            states[0] = (patinamc_data::BLOCK_STATE_COUNT - 1) as u16;
            let (blocks, ..) = Blocks::from_states_counted(&states);
            for (i, &s) in states.iter().enumerate() {
                assert_eq!(blocks.get(i), BlockState(s));
            }
        }
    }
}
