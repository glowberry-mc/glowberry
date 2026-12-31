//! Block and biome storage for one 16x16x16 section.
//!
//! Both use vanilla's bit widths and packing exactly (see docs/memory.md),
//! so the network encoding is a straight copy of the words, and so is loading
//! from disk whenever the disk width is one Glowberry keeps in memory. A section
//! holding a single state or biome, which covers most of the sky, deep stone
//! and the inside of every biome, costs no heap.

use bytes::{BufMut, BytesMut};
use glowberry_data::{BLOCK_STATE_COUNT, BlockState, SyncedRegistry};
use glowberry_protocol::{WriteExt, codec::varint_len};

/// Entries in a section.
const ENTRIES: usize = 4096;

// Fit the mask beside bits and compacted in the last word of Packed.
#[cfg(target_pointer_width = "64")]
type TickGroups = u32;
#[cfg(target_pointer_width = "32")]
type TickGroups = u16;

fn tick_group(index: usize) -> TickGroups {
    1 << (index / (ENTRIES / TickGroups::BITS as usize))
}

/// Bits per block once the palette is dropped and entries are global state ids.
const GLOBAL_BITS: u8 = ceil_log2(BLOCK_STATE_COUNT as usize);
/// The widest local palette, past which vanilla switches to global ids.
const MAX_LOCAL_BITS: u8 = 8;

const fn ceil_log2(n: usize) -> u8 {
    if n <= 1 {
        0
    } else {
        (usize::BITS - (n - 1).leading_zeros()) as u8
    }
}

/// What a section's container holds: block states or biomes.
pub trait Entry: Copy + Eq {
    /// The narrowest width vanilla gives a local palette.
    const MIN_BITS: u8;
    /// What errors call it.
    const NAME: &'static str;
    /// The width of a global id, used past [`MAX_LOCAL_BITS`].
    fn global_bits() -> u8;
    /// One past the highest valid global id.
    #[cfg(any(test, feature = "embedded"))]
    fn id_count() -> usize;
    fn id(self) -> u16;
    fn from_id(id: u16) -> Self;
    fn random_tick_target(self) -> bool {
        false
    }
}

impl Entry for BlockState {
    const MIN_BITS: u8 = 4;
    const NAME: &'static str = "block";

    fn global_bits() -> u8 {
        GLOBAL_BITS
    }

    #[cfg(any(test, feature = "embedded"))]
    fn id_count() -> usize {
        BLOCK_STATE_COUNT as usize
    }

    fn id(self) -> u16 {
        self.0
    }

    fn from_id(id: u16) -> Self {
        BlockState(id)
    }

    fn random_tick_target(self) -> bool {
        self.data().takes_random_ticks() || crate::block::portal::is_portal(self)
    }
}

static BIOME_COUNT: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
    SyncedRegistry::get("minecraft:worldgen/biome")
        .expect("vanilla has biomes")
        .entries
        .len()
});

/// Biome ids are network ids in the synced biome registry.
impl Entry for u16 {
    const MIN_BITS: u8 = 1;
    const NAME: &'static str = "biome";

    fn global_bits() -> u8 {
        ceil_log2(*BIOME_COUNT)
    }

    #[cfg(any(test, feature = "embedded"))]
    fn id_count() -> usize {
        *BIOME_COUNT
    }

    fn id(self) -> u16 {
        self
    }

    fn from_id(id: u16) -> Self {
        id
    }
}

/// Vanilla's in-memory width for a palette of `len` entries.
fn bits_for<T: Entry>(len: usize) -> u8 {
    match ceil_log2(len) {
        0 => 0,
        bits @ 1..=MAX_LOCAL_BITS => bits.max(T::MIN_BITS),
        _ => T::global_bits(),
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

/// Packs a slice at `bits` each into `out`, returning how many `u64` words were
/// written. Specialises the 1..=6 bit widths used by biomes and generated block
/// sections.
fn pack_slice_into(values: &[u16], bits: u8, out: &mut [u64]) -> usize {
    let per_word = 64 / usize::from(bits);
    let len = values.len().div_ceil(per_word);
    let words = &mut out[..len];
    match bits {
        1 => {
            let (chunks, remainder) = values.as_chunks::<64>();
            for (word, chunk) in words.iter_mut().zip(chunks) {
                let mut w = 0u64;
                for (i, &v) in chunk.iter().enumerate() {
                    w |= u64::from(v) << i;
                }
                *word = w;
            }
            if !remainder.is_empty() {
                let mut w = 0u64;
                for (i, &v) in remainder.iter().enumerate() {
                    w |= u64::from(v) << i;
                }
                words[chunks.len()] = w;
            }
        }
        2 => {
            let (chunks, remainder) = values.as_chunks::<32>();
            for (word, chunk) in words.iter_mut().zip(chunks) {
                let mut w = 0u64;
                for (i, &v) in chunk.iter().enumerate() {
                    w |= u64::from(v) << (i * 2);
                }
                *word = w;
            }
            if !remainder.is_empty() {
                let mut w = 0u64;
                for (i, &v) in remainder.iter().enumerate() {
                    w |= u64::from(v) << (i * 2);
                }
                words[chunks.len()] = w;
            }
        }
        3 => {
            let (chunks, remainder) = values.as_chunks::<21>();
            for (word, chunk) in words.iter_mut().zip(chunks) {
                let mut w = 0u64;
                for (i, &v) in chunk.iter().enumerate() {
                    w |= u64::from(v) << (i * 3);
                }
                *word = w;
            }
            if !remainder.is_empty() {
                let mut w = 0u64;
                for (i, &v) in remainder.iter().enumerate() {
                    w |= u64::from(v) << (i * 3);
                }
                words[chunks.len()] = w;
            }
        }
        4 => {
            let (chunks, remainder) = values.as_chunks::<16>();
            for (word, chunk) in words.iter_mut().zip(chunks) {
                *word = u64::from(chunk[0])
                    | (u64::from(chunk[1]) << 4)
                    | (u64::from(chunk[2]) << 8)
                    | (u64::from(chunk[3]) << 12)
                    | (u64::from(chunk[4]) << 16)
                    | (u64::from(chunk[5]) << 20)
                    | (u64::from(chunk[6]) << 24)
                    | (u64::from(chunk[7]) << 28)
                    | (u64::from(chunk[8]) << 32)
                    | (u64::from(chunk[9]) << 36)
                    | (u64::from(chunk[10]) << 40)
                    | (u64::from(chunk[11]) << 44)
                    | (u64::from(chunk[12]) << 48)
                    | (u64::from(chunk[13]) << 52)
                    | (u64::from(chunk[14]) << 56)
                    | (u64::from(chunk[15]) << 60);
            }
            if !remainder.is_empty() {
                let mut w = 0u64;
                for (i, &v) in remainder.iter().enumerate() {
                    w |= u64::from(v) << (i * 4);
                }
                words[chunks.len()] = w;
            }
        }
        5 => {
            let (chunks, remainder) = values.as_chunks::<12>();
            for (word, chunk) in words.iter_mut().zip(chunks) {
                *word = u64::from(chunk[0])
                    | (u64::from(chunk[1]) << 5)
                    | (u64::from(chunk[2]) << 10)
                    | (u64::from(chunk[3]) << 15)
                    | (u64::from(chunk[4]) << 20)
                    | (u64::from(chunk[5]) << 25)
                    | (u64::from(chunk[6]) << 30)
                    | (u64::from(chunk[7]) << 35)
                    | (u64::from(chunk[8]) << 40)
                    | (u64::from(chunk[9]) << 45)
                    | (u64::from(chunk[10]) << 50)
                    | (u64::from(chunk[11]) << 55);
            }
            if !remainder.is_empty() {
                let mut w = 0u64;
                for (i, &v) in remainder.iter().enumerate() {
                    w |= u64::from(v) << (i * 5);
                }
                words[chunks.len()] = w;
            }
        }
        6 => {
            let (chunks, remainder) = values.as_chunks::<10>();
            for (word, chunk) in words.iter_mut().zip(chunks) {
                *word = u64::from(chunk[0])
                    | (u64::from(chunk[1]) << 6)
                    | (u64::from(chunk[2]) << 12)
                    | (u64::from(chunk[3]) << 18)
                    | (u64::from(chunk[4]) << 24)
                    | (u64::from(chunk[5]) << 30)
                    | (u64::from(chunk[6]) << 36)
                    | (u64::from(chunk[7]) << 42)
                    | (u64::from(chunk[8]) << 48)
                    | (u64::from(chunk[9]) << 54);
            }
            if !remainder.is_empty() {
                let mut w = 0u64;
                for (i, &v) in remainder.iter().enumerate() {
                    w |= u64::from(v) << (i * 6);
                }
                words[chunks.len()] = w;
            }
        }
        _ => {
            let shifts = (0..per_word * usize::from(bits)).step_by(usize::from(bits));
            let mut iter = values.iter().copied();
            for word in words.iter_mut() {
                let mut w = 0u64;
                for (shift, value) in shifts.clone().zip(&mut iter) {
                    w |= u64::from(value) << shift;
                }
                *word = w;
            }
        }
    }
    len
}

/// Packs a slice at `bits` each into an owned boxed slice.
fn pack_slice(values: &[u16], bits: u8) -> Box<[u64]> {
    let per_word = 64 / usize::from(bits);
    let mut words = vec![0u64; values.len().div_ceil(per_word)].into_boxed_slice();
    pack_slice_into(values, bits, &mut words);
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
fn compact_indices<T: Copy + PartialEq>(
    entries: impl Iterator<Item = T>,
    palette: &mut Vec<T>,
) -> impl Iterator<Item = u16> {
    let mut last: Option<(T, u16)> = None;
    entries.map(move |entry| match last {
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
}

fn compact<T: Copy + PartialEq>(entries: impl Iterator<Item = T>) -> (Vec<T>, Vec<u16>) {
    let mut palette = Vec::new();
    let indices = compact_indices(entries, &mut palette).collect();
    (palette, indices)
}

/// One entry per block of a section, inline when they are all the same.
#[derive(Clone)]
pub enum Container<T> {
    Uniform(T),
    Packed(Box<Packed<T>>),
}

struct Swar<const B: u32>;

impl<const B: u32> Swar<B> {
    const PER_WORD: usize = 64 / B as usize;
    const FULL_WORDS: usize = ENTRIES / Self::PER_WORD;
    const LAST_LANES: usize = ENTRIES % Self::PER_WORD;
    const LANE_MASK: u64 = (1u64 << B) - 1;
    const EVEN_ONES: u64 = {
        let mut m = 0u64;
        let mut i = 0;
        while i < Self::PER_WORD {
            m |= 1u64 << (i * B as usize);
            i += 2;
        }
        m
    };
    const ODD_ONES: u64 = {
        let mut m = 0u64;
        let mut i = 1;
        while i < Self::PER_WORD {
            m |= 1u64 << ((i - 1) * B as usize);
            i += 2;
        }
        m
    };
    const EVEN_MASK: u64 = Self::EVEN_ONES * Self::LANE_MASK;
    const ODD_MASK: u64 = Self::ODD_ONES * Self::LANE_MASK;
    const EVEN_CARRY: u64 = Self::EVEN_ONES << B;

    fn indices_in_bounds(words: &[u64], limit: u64) -> bool {
        const {
            assert!(B >= 1 && B <= 16);
            assert!((Self::EVEN_CARRY >> B) == Self::EVEN_ONES);
        }
        debug_assert!(limit >= 1 && limit < (1u64 << B));
        let add = (1u64 << B) - limit;
        let even_add = Self::EVEN_ONES * add;
        let odd_add = Self::ODD_ONES * add;

        let mut bad = 0u64;
        for &w in &words[..Self::FULL_WORDS] {
            let even = (w & Self::EVEN_MASK).wrapping_add(even_add);
            let odd = ((w >> B) & Self::ODD_MASK).wrapping_add(odd_add);
            bad |= even | odd;
        }
        if (bad & Self::EVEN_CARRY) != 0 {
            return false;
        }
        if Self::LAST_LANES != 0 {
            let mut w = words[Self::FULL_WORDS];
            for _ in 0..Self::LAST_LANES {
                if (w & Self::LANE_MASK) >= limit {
                    return false;
                }
                w >>= B;
            }
        }
        true
    }
}

fn indices_in_bounds(bits: u8, words: &[u64], limit: usize) -> bool {
    let limit = limit as u64;
    match bits {
        1 => Swar::<1>::indices_in_bounds(words, limit),
        2 => Swar::<2>::indices_in_bounds(words, limit),
        3 => Swar::<3>::indices_in_bounds(words, limit),
        4 => Swar::<4>::indices_in_bounds(words, limit),
        5 => Swar::<5>::indices_in_bounds(words, limit),
        6 => Swar::<6>::indices_in_bounds(words, limit),
        7 => Swar::<7>::indices_in_bounds(words, limit),
        8 => Swar::<8>::indices_in_bounds(words, limit),
        9 => Swar::<9>::indices_in_bounds(words, limit),
        10 => Swar::<10>::indices_in_bounds(words, limit),
        11 => Swar::<11>::indices_in_bounds(words, limit),
        12 => Swar::<12>::indices_in_bounds(words, limit),
        13 => Swar::<13>::indices_in_bounds(words, limit),
        14 => Swar::<14>::indices_in_bounds(words, limit),
        15 => Swar::<15>::indices_in_bounds(words, limit),
        16 => Swar::<16>::indices_in_bounds(words, limit),
        _ => false,
    }
}

#[cfg(any(test, feature = "embedded"))]
impl<T: Entry> Container<T> {
    pub(super) fn write_job(&self, out: &mut Vec<u8>) {
        match self {
            Self::Uniform(entry) => {
                out.put_u8(0);
                out.put_u16(entry.id());
            }
            Self::Packed(p) => {
                out.put_u8(p.bits);
                out.put_u8(p.compacted as u8);
                out.put_u16(p.palette.len() as u16);
                for entry in &p.palette {
                    out.put_u16(entry.id());
                }
                for &word in &p.words {
                    out.put_u64(word);
                }
            }
        }
    }

    pub(super) fn read_job(input: &mut &[u8], validate: bool) -> Option<Self> {
        use bytes::Buf;
        let bits = input.try_get_u8().ok()?;
        let id_count = T::id_count();
        if bits == 0 {
            let id = input.try_get_u16().ok()?;
            return (usize::from(id) < id_count).then(|| Self::Uniform(T::from_id(id)));
        }
        let compacted = match input.try_get_u8().ok()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let palette_len = usize::from(input.try_get_u16().ok()?);
        let (palette, limit) = if palette_len == 0 {
            if bits != T::global_bits() || compacted {
                return None;
            }
            (Vec::new(), id_count)
        } else {
            if !(T::MIN_BITS..=MAX_LOCAL_BITS).contains(&bits) || palette_len > (1 << bits) {
                return None;
            }
            let (raw_palette, rest) = input.split_at_checked(palette_len * 2)?;
            *input = rest;
            let mut palette = Vec::with_capacity(palette_len);
            for &chunk in raw_palette.as_chunks::<2>().0 {
                let id = u16::from_be_bytes(chunk);
                if usize::from(id) >= id_count {
                    return None;
                }
                palette.push(T::from_id(id));
            }
            (palette, palette_len)
        };
        let per_word = 64 / usize::from(bits);
        let len = ENTRIES.div_ceil(per_word);
        let (raw_words, rest) = input.split_at_checked(len * 8)?;
        *input = rest;
        let words: Box<[u64]> = raw_words
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&chunk| u64::from_be_bytes(chunk))
            .collect();
        if validate && limit < (1usize << bits) && !indices_in_bounds(bits, &words, limit) {
            return None;
        }
        Some(Self::Packed(Box::new(Packed {
            bits,
            compacted,
            tick_groups: TickGroups::MAX,
            palette,
            words,
        })))
    }
}

/// A section's blocks.
pub type Blocks = Container<BlockState>;
/// A section's biomes, one per block, as vanilla 26.4 keeps them.
pub type Biomes = Container<u16>;
mod biomes;
pub(super) use biomes::StoredBiomes;

/// For each width, how many entries share a word and a multiplier that
/// divides an entry's index by that count: reading a block is the hottest
/// thing the server does, and a division costs more than the rest of it.
/// The multiplier is exact for every index in a section.
const SLOTS: [(u32, u64); 17] = {
    let mut slots = [(0, 0); 17];
    let mut bits = 1;
    while bits < slots.len() {
        let per_word = 64 / bits as u32;
        slots[bits] = (per_word, (1 << 24) / per_word as u64 + 1);
        bits += 1;
    }
    slots
};

#[derive(Clone)]
pub struct Packed<T> {
    bits: u8,
    /// True when `palette` is already in first-appearance order with no unused
    /// entries, so saving can borrow `palette` and `words` without scanning.
    compacted: bool,
    /// A clear bit rules out every target in that group. Unknown groups
    /// (including worker imports) and groups with removed targets stay set.
    tick_groups: TickGroups,
    /// Indexed by the stored values. Empty once the entries are global ids.
    palette: Vec<T>,
    words: Box<[u64]>,
}

const _: () = assert!(size_of::<Packed<BlockState>>() == 6 * size_of::<usize>());

impl<T: Entry> Packed<T> {
    fn new(bits: u8, palette: Vec<T>, tick_groups: TickGroups) -> Self {
        let per_word = 64 / bits as usize;
        Self {
            bits,
            compacted: false,
            tick_groups,
            palette,
            words: vec![0; ENTRIES.div_ceil(per_word)].into_boxed_slice(),
        }
    }

    fn header_len(&self) -> usize {
        if self.is_global() {
            return 1;
        }
        1 + varint_len(self.palette.len() as i32)
            + self
                .palette
                .iter()
                .map(|entry| varint_len(i32::from(entry.id())))
                .sum::<usize>()
    }

    fn write_header(&self, out: &mut BytesMut) {
        out.put_u8(self.bits);
        if !self.is_global() {
            out.put_varint(self.palette.len() as i32);
            for entry in &self.palette {
                out.put_varint(i32::from(entry.id()));
            }
        }
    }

    fn from_uniform(palette: Vec<T>) -> Self {
        let groups = if palette[0].random_tick_target() {
            TickGroups::MAX
        } else {
            0
        };
        Self::new(bits_for::<T>(2), palette, groups)
    }

    fn note_write(&mut self, index: usize, entry: T) {
        if entry.random_tick_target() {
            self.tick_groups |= tick_group(index);
        }
    }

    /// A local palette always has an entry, so an empty one means the
    /// stored values are global ids. A biome's global width can be one a
    /// local palette uses too, so the width can't tell.
    fn is_global(&self) -> bool {
        self.palette.is_empty()
    }

    #[inline(always)]
    fn slot(&self, index: usize) -> (usize, u32) {
        if self.bits == 4 {
            return (index >> 4, ((index & 15) << 2) as u32);
        }
        let (per_word, reciprocal) = SLOTS[usize::from(self.bits)];
        let word = (index as u64 * reciprocal) >> 24;
        let within = index as u32 - word as u32 * per_word;
        (word as usize, within * u32::from(self.bits))
    }

    #[inline(always)]
    fn raw(&self, index: usize) -> u64 {
        if self.bits == 4 {
            return (self.words[index >> 4] >> ((index & 15) << 2)) & 0xF;
        }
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

    #[inline]
    pub(super) fn get(&self, index: usize) -> T {
        let raw = self.raw(index);
        if self.is_global() {
            T::from_id(raw as u16)
        } else {
            self.palette[raw as usize]
        }
    }

    /// The stored value for `entry`, growing the palette or width if needed.
    fn value_for(&mut self, entry: T) -> u64 {
        if self.is_global() {
            return u64::from(entry.id());
        }
        if let Some(i) = self.palette.iter().position(|&s| s == entry) {
            return i as u64;
        }
        self.palette.push(entry);
        let bits = bits_for::<T>(self.palette.len());
        if bits != self.bits || self.palette.len() > 1 << MAX_LOCAL_BITS {
            self.repack(bits);
            if self.is_global() {
                return u64::from(entry.id());
            }
        }
        (self.palette.len() - 1) as u64
    }

    fn repack(&mut self, bits: u8) {
        let global = self.palette.len() > 1 << MAX_LOCAL_BITS;
        let palette = if global {
            Vec::new()
        } else {
            self.palette.clone()
        };
        let mut next = Packed::new(bits, palette, self.tick_groups);
        for i in 0..ENTRIES {
            let value = if global {
                u64::from(self.get(i).id())
            } else {
                self.raw(i)
            };
            next.set_raw(i, value);
        }
        *self = next;
    }
}

impl<T: Entry> Container<T> {
    /// Heap bytes behind this container, for measurements.
    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Uniform(_) => 0,
            Self::Packed(packed) => {
                size_of::<Packed<T>>()
                    + size_of_val(&packed.palette[..])
                    + size_of_val(&packed.words[..])
            }
        }
    }

    #[inline]
    pub fn get(&self, index: usize) -> T {
        match self {
            Self::Uniform(entry) => *entry,
            Self::Packed(packed) => packed.get(index),
        }
    }

    /// Sets one entry and returns what was there.
    pub fn set(&mut self, index: usize, entry: T) -> T {
        let packed = match self {
            Self::Uniform(old) if *old == entry => return entry,
            Self::Uniform(old) => {
                *self = Self::Packed(Box::new(Packed::from_uniform(vec![*old])));
                let Self::Packed(packed) = self else {
                    unreachable!()
                };
                packed
            }
            Self::Packed(packed) => packed,
        };
        let (word, shift) = packed.slot(index);
        let bits = packed.bits;
        let raw = (packed.words[word] >> shift) & ((1u64 << bits) - 1);
        let old = if packed.is_global() {
            T::from_id(raw as u16)
        } else {
            packed.palette[raw as usize]
        };
        if old == entry {
            return old;
        }
        packed.compacted = false;
        packed.note_write(index, entry);
        let value = packed.value_for(entry);
        if packed.bits == bits {
            let mask = ((1u64 << bits) - 1) << shift;
            packed.words[word] = (packed.words[word] & !mask) | (value << shift);
        } else {
            packed.set_raw(index, value);
        }
        old
    }

    /// Reads entries at `(ly << 8) | col_xz` for each set bit `ly` in `sec_mask`
    /// (`0..16`), calling `visit(ly, entry)`.
    #[inline]
    pub fn read_column_bits(
        &self,
        col_xz: usize,
        mut sec_mask: u16,
        mut visit: impl FnMut(usize, T),
    ) {
        match self {
            Self::Uniform(entry) => {
                let entry = *entry;
                while sec_mask != 0 {
                    let ly = sec_mask.trailing_zeros() as usize;
                    sec_mask &= sec_mask - 1;
                    visit(ly, entry);
                }
            }
            Self::Packed(packed) => {
                let bits = packed.bits;
                if bits == 4 && !packed.is_global() {
                    let words = &packed.words;
                    let palette = &packed.palette;
                    while sec_mask != 0 {
                        let ly = sec_mask.trailing_zeros() as usize;
                        sec_mask &= sec_mask - 1;
                        let idx = (ly << 8) | col_xz;
                        let raw = (words[idx >> 4] >> ((idx & 15) << 2)) & 0xF;
                        visit(ly, palette[raw as usize]);
                    }
                } else {
                    while sec_mask != 0 {
                        let ly = sec_mask.trailing_zeros() as usize;
                        sec_mask &= sec_mask - 1;
                        visit(ly, packed.get((ly << 8) | col_xz));
                    }
                }
            }
        }
    }

    /// Replaces entries at `(ly << 8) | col_xz` for each set bit `ly` in
    /// `sec_mask` (`0..16`, ascending), caching palette lookups across the
    /// column and skipping non-matching uniform sections in one check.
    pub fn replace_column_bits(
        &mut self,
        col_xz: usize,
        sec_base_y: i32,
        mut sec_mask: u16,
        height_independent: bool,
        mut pick: impl FnMut(T, i32) -> Option<T>,
        mut on_change: impl FnMut(usize, T, T),
    ) -> bool {
        if let Self::Uniform(old) = *self {
            if height_independent {
                let Some(next) = pick(old, sec_base_y + sec_mask.trailing_zeros() as i32) else {
                    return false;
                };
                if next == old {
                    return true;
                }
                let mut packed = Box::new(Packed::from_uniform(vec![old, next]));
                while sec_mask != 0 {
                    let ly = sec_mask.trailing_zeros() as usize;
                    sec_mask &= sec_mask - 1;
                    packed.set_raw((ly << 8) | col_xz, 1);
                    packed.note_write((ly << 8) | col_xz, next);
                    on_change(ly, old, next);
                }
                *self = Self::Packed(packed);
                return true;
            }
            let mut matched = false;
            while sec_mask != 0 {
                let ly = sec_mask.trailing_zeros() as usize;
                sec_mask &= sec_mask - 1;
                let Some(next) = pick(old, sec_base_y + ly as i32) else {
                    continue;
                };
                matched = true;
                if next == old {
                    continue;
                }
                let mut packed = Box::new(Packed::from_uniform(vec![old, next]));
                packed.set_raw((ly << 8) | col_xz, 1);
                packed.note_write((ly << 8) | col_xz, next);
                on_change(ly, old, next);
                *self = Self::Packed(packed);
                if sec_mask != 0 {
                    self.replace_column_bits(col_xz, sec_base_y, sec_mask, false, pick, on_change);
                }
                return true;
            }
            return matched;
        }

        let Self::Packed(packed) = self else {
            unreachable!()
        };
        let mut matched = false;
        let mut cached: Option<(T, u64)> = None;
        while sec_mask != 0 {
            let ly = sec_mask.trailing_zeros() as usize;
            sec_mask &= sec_mask - 1;
            let idx = (ly << 8) | col_xz;
            let (word, shift) = packed.slot(idx);
            let bits = packed.bits;
            let raw = (packed.words[word] >> shift) & ((1u64 << bits) - 1);
            let old = if packed.is_global() {
                T::from_id(raw as u16)
            } else {
                packed.palette[raw as usize]
            };
            let Some(next) = pick(old, sec_base_y + ly as i32) else {
                continue;
            };
            matched = true;
            if next == old {
                continue;
            }
            packed.compacted = false;
            packed.note_write(idx, next);
            let value = match cached {
                Some((state, v)) if state == next => v,
                _ => {
                    let v = packed.value_for(next);
                    cached = Some((next, v));
                    v
                }
            };
            if packed.bits == bits {
                let mask = ((1u64 << bits) - 1) << shift;
                packed.words[word] = (packed.words[word] & !mask) | (value << shift);
            } else {
                packed.set_raw(idx, value);
            }
            on_change(ly, old, next);
        }
        matched
    }

    /// A global palette cannot rule out a match without reading the blocks.
    pub(super) fn may_have_state(&self, f: impl FnMut(T) -> bool) -> bool {
        matches!(self, Self::Packed(packed) if packed.is_global()) || self.any_state(f)
    }

    /// Whether `f` holds for any entry the palette can hold. A local palette
    /// may still list an entry nothing uses any more.
    pub fn any_state(&self, mut f: impl FnMut(T) -> bool) -> bool {
        match self {
            Self::Uniform(entry) => f(*entry),
            Self::Packed(packed) if packed.is_global() => (0..ENTRIES).any(|i| f(packed.get(i))),
            Self::Packed(packed) => packed.palette.iter().any(|&entry| f(entry)),
        }
    }

    /// Calls `visit(local_index, value)` for every entry where `value = f(entry)`
    /// is non-zero, evaluating `f` once per palette entry for paletted sections.
    pub fn for_each_nonzero(&self, mut f: impl FnMut(T) -> u8, mut visit: impl FnMut(usize, u8)) {
        match self {
            Self::Uniform(entry) => {
                let val = f(*entry);
                if val != 0 {
                    for local in 0..ENTRIES {
                        visit(local, val);
                    }
                }
            }
            Self::Packed(packed) if packed.is_global() => {
                for (local, id) in packed.indices().enumerate() {
                    let val = f(T::from_id(id as u16));
                    if val != 0 {
                        visit(local, val);
                    }
                }
            }
            Self::Packed(packed) => {
                let mut table = [0u8; 256];
                let mut any = false;
                for (slot, &entry) in table.iter_mut().zip(&packed.palette) {
                    let val = f(entry);
                    *slot = val;
                    any |= val != 0;
                }
                if !any {
                    return;
                }
                let bits = usize::from(packed.bits);
                let mask = (1u64 << bits) - 1;
                let per_word = 64 / bits;
                let mut local = 0usize;
                for &word in &packed.words {
                    let mut w = word;
                    let end = (local + per_word).min(ENTRIES);
                    while local < end {
                        let val = table[(w & mask) as usize];
                        if val != 0 {
                            visit(local, val);
                        }
                        w >>= bits;
                        local += 1;
                    }
                }
            }
        }
    }

    /// Entries matching `same` contribute identically to the caller's totals.
    /// Count them together using one representative and the remaining volume.
    pub(super) fn count_grouped(&self, same: impl Fn(T) -> bool, mut visit: impl FnMut(T, u16)) {
        let Self::Packed(packed) = self else {
            return self.count(visit);
        };
        if packed.bits != 4 {
            return self.count(visit);
        }

        // Bound the number of passes for palettes full of exceptional states.
        let mut exceptions = 0u16;
        let mut representative = None;
        for (i, &state) in packed.palette.iter().enumerate() {
            if same(state) {
                representative = Some(state);
            } else {
                exceptions |= 1 << i;
            }
        }
        if exceptions.count_ones() > 6 {
            return self.count(visit);
        }

        let mut remaining = ENTRIES as u16;
        while exceptions != 0 {
            let i = exceptions.trailing_zeros() as usize;
            exceptions &= exceptions - 1;
            let repeated = i as u64 * 0x1111_1111_1111_1111;
            let count = packed
                .words
                .iter()
                .map(|&word| {
                    // XOR leaves zero in matching nibbles. Adding seven to the
                    // low three bits sets the high bit for any nonzero low bits
                    // without carrying into the next nibble.
                    const LOW: u64 = 0x7777_7777_7777_7777;
                    let x = word ^ repeated;
                    (!(((x & LOW) + LOW) | x) & !LOW).count_ones()
                })
                .sum::<u32>() as u16;
            remaining -= count;
            visit(packed.palette[i], count);
        }
        if let Some(state) = representative {
            visit(state, remaining);
        }
    }

    /// Calls `f` with each entry present and how many blocks hold it.
    pub fn count(&self, mut f: impl FnMut(T, u16)) {
        match self {
            Self::Uniform(entry) => f(*entry, ENTRIES as u16),
            Self::Packed(packed) if packed.is_global() => {
                (0..ENTRIES).for_each(|i| f(packed.get(i), 1));
            }
            Self::Packed(packed) => {
                let mut counts = vec![0u16; packed.palette.len()];
                packed.indices().for_each(|i| counts[i] += 1);
                for (entry, count) in packed.palette.iter().zip(counts) {
                    if count > 0 {
                        f(*entry, count);
                    }
                }
            }
        }
    }

    /// Packs a whole section, palette in first-appearance order.
    pub fn from_entries(entries: &[T; ENTRIES]) -> Self {
        let first = entries[0];
        if entries[1..].iter().all(|&entry| entry == first) {
            return Self::Uniform(first);
        }
        let mut palette = Vec::new();
        let mut indices = [0u16; ENTRIES];
        let mut lut = [u16::MAX; 256];
        let mut last = (first, 0u16);
        palette.push(first);
        let first_id = usize::from(first.id());
        if first_id < lut.len() {
            lut[first_id] = 0;
        }
        for (slot, &entry) in indices.iter_mut().zip(entries.iter()) {
            if entry == last.0 {
                *slot = last.1;
                continue;
            }
            let id = usize::from(entry.id());
            let index = if id < lut.len() {
                let existing = lut[id];
                if existing != u16::MAX {
                    existing
                } else {
                    let next = palette.len() as u16;
                    palette.push(entry);
                    lut[id] = next;
                    next
                }
            } else if let Some(pos) = palette.iter().position(|&p| p == entry) {
                pos as u16
            } else {
                let next = palette.len() as u16;
                palette.push(entry);
                next
            };
            last = (entry, index);
            *slot = index;
        }
        let bits = bits_for::<T>(palette.len());
        let packed = if palette.len() > 1 << MAX_LOCAL_BITS {
            Packed {
                bits,
                compacted: false,
                tick_groups: TickGroups::MAX,
                palette: Vec::new(),
                words: pack(entries.iter().map(|entry| entry.id()), bits),
            }
        } else {
            Packed {
                bits,
                compacted: true,
                tick_groups: TickGroups::MAX,
                palette,
                words: pack_slice(&indices, bits),
            }
        };
        Self::Packed(Box::new(packed))
    }

    /// Builds the in-memory form from a disk container. Where the disk width
    /// is one Glowberry keeps (up to 8 bits) the longs are used as they are;
    /// wider local palettes are expanded to global ids, as vanilla does.
    pub fn from_disk(disk: DiskContainer<T>) -> Result<Self, DiskError> {
        let DiskContainer { palette, data } = disk;
        let bits = disk_bits(palette.len(), T::MIN_BITS);
        if bits == 0 {
            return Ok(Self::Uniform(palette[0]));
        }
        let words = check_data(data, bits, ENTRIES, T::NAME)?;
        check_indices(&words, bits, palette.len(), ENTRIES, T::NAME)?;
        if bits <= MAX_LOCAL_BITS {
            return Ok(Self::Packed(Box::new(Packed {
                bits,
                compacted: false,
                tick_groups: TickGroups::MAX,
                palette,
                words,
            })));
        }
        let ids = (0..ENTRIES).map(|i| palette[unpack(&words, bits, i)].id());
        let bits = T::global_bits();
        Ok(Self::Packed(Box::new(Packed {
            bits,
            compacted: false,
            tick_groups: TickGroups::MAX,
            palette: Vec::new(),
            words: pack(ids, bits),
        })))
    }

    /// The disk form: compacted in first-appearance order, then packed at
    /// the disk width. A loaded section that hasn't changed comes out with
    /// its original palette, so its longs are copied rather than repacked.
    pub fn to_disk(&self) -> DiskContainer<T> {
        let packed = match self {
            Self::Uniform(entry) => {
                return DiskContainer {
                    palette: vec![*entry],
                    data: None,
                };
            }
            Self::Packed(packed) => packed,
        };
        if packed.is_global() {
            let mut palette = Vec::new();
            let mut indices = [0u16; ENTRIES];
            let entries = packed.indices().map(|raw| T::from_id(raw as u16));
            for (slot, index) in indices
                .iter_mut()
                .zip(compact_indices(entries, &mut palette))
            {
                *slot = index;
            }
            let bits = disk_bits(palette.len(), T::MIN_BITS);
            let data = (bits > 0).then(|| pack(indices.into_iter(), bits));
            return DiskContainer { palette, data };
        }

        // Local words already contain indices. Build the palette and remap
        // from first appearances, then only repack if the words must change.
        let mut palette = Vec::with_capacity(packed.palette.len());
        let mut remap = [u16::MAX; 1 << MAX_LOCAL_BITS];
        for index in packed.indices() {
            if remap[index] != u16::MAX {
                continue;
            }
            let entry = packed.palette[index];
            let compacted = palette
                .iter()
                .position(|&known| known == entry)
                .unwrap_or_else(|| {
                    palette.push(entry);
                    palette.len() - 1
                });
            remap[index] = compacted as u16;
            if palette.len() == packed.palette.len() {
                break;
            }
        }
        let bits = disk_bits(palette.len(), T::MIN_BITS);
        let data = if bits == 0 {
            None
        } else if bits == packed.bits && palette == packed.palette {
            Some(packed.words.clone())
        } else {
            let mut indices = [0u16; ENTRIES];
            for (slot, index) in indices.iter_mut().zip(packed.indices()) {
                *slot = remap[index];
            }
            Some(pack(indices.into_iter(), bits))
        };
        DiskContainer { palette, data }
    }

    /// Visits the compacted disk palette and packed words without cloning
    /// `words` when the in-memory container is already compacted.
    pub fn for_disk<R>(&self, f: impl FnOnce(&[T], Option<&[u64]>) -> R) -> R {
        const REPEAT_4: u64 = 0x1111_1111_1111_1111;
        const REPEAT_5: u64 = 0x0084_2108_4210_8421;

        let packed = match self {
            Self::Uniform(entry) => return f(&[*entry], None),
            Self::Packed(packed) => packed,
        };
        if packed.is_global() {
            let disk = self.to_disk();
            return f(&disk.palette, disk.data.as_deref());
        }
        if packed.compacted {
            return f(&packed.palette, Some(&packed.words));
        }
        let mut palette = smallvec::SmallVec::<[T; 32]>::new();
        let mut remap = [u16::MAX; 1 << MAX_LOCAL_BITS];
        let mut in_order = true;
        let mut early_unchanged = false;
        let orig_len = packed.palette.len();
        let can_keep_words = disk_bits(orig_len, T::MIN_BITS) == packed.bits;

        let mut register = |remap: &mut [u16; 1 << MAX_LOCAL_BITS], index: usize| -> bool {
            let entry = packed.palette[index];
            let compacted = palette
                .iter()
                .position(|&known| known == entry)
                .unwrap_or_else(|| {
                    palette.push(entry);
                    palette.len() - 1
                }) as u16;
            remap[index] = compacted;
            if usize::from(compacted) != index {
                in_order = false;
            }
            in_order && can_keep_words && palette.len() == orig_len
        };

        // Pass 1: discover first-appearance palette order without unpacking
        // into a full index buffer, skipping uniform 4-bit and 5-bit words.
        if packed.bits == 4 {
            'scan4: for &word in &packed.words {
                let n0 = word & 0xF;
                if word == n0.wrapping_mul(REPEAT_4) {
                    let idx = n0 as usize;
                    if remap[idx] == u16::MAX && register(&mut remap, idx) {
                        early_unchanged = true;
                        break 'scan4;
                    }
                    continue;
                }
                let mut w = word;
                for _ in 0..16 {
                    let idx = (w & 0xF) as usize;
                    if remap[idx] == u16::MAX && register(&mut remap, idx) {
                        early_unchanged = true;
                        break 'scan4;
                    }
                    w >>= 4;
                }
            }
        } else if packed.bits == 5 {
            let full_words = ENTRIES / 12;
            'scan5: for &word in &packed.words[..full_words] {
                let n0 = word & 0x1F;
                if word == n0.wrapping_mul(REPEAT_5) {
                    let idx = n0 as usize;
                    if remap[idx] == u16::MAX && register(&mut remap, idx) {
                        early_unchanged = true;
                        break 'scan5;
                    }
                    continue;
                }
                let mut w = word;
                for _ in 0..12 {
                    let idx = (w & 0x1F) as usize;
                    if remap[idx] == u16::MAX && register(&mut remap, idx) {
                        early_unchanged = true;
                        break 'scan5;
                    }
                    w >>= 5;
                }
            }
            if !early_unchanged {
                let mut w = packed.words[full_words];
                for _ in 0..(ENTRIES - full_words * 12) {
                    let idx = (w & 0x1F) as usize;
                    if remap[idx] == u16::MAX && register(&mut remap, idx) {
                        early_unchanged = true;
                        break;
                    }
                    w >>= 5;
                }
            }
        } else {
            let bits = usize::from(packed.bits);
            let mask = (1u64 << bits) - 1;
            let per_word = 64 / bits;
            let mut pos = 0usize;
            'scan: for &word in &packed.words {
                let mut w = word;
                let end = (pos + per_word).min(ENTRIES);
                while pos < end {
                    let idx = (w & mask) as usize;
                    if remap[idx] == u16::MAX && register(&mut remap, idx) {
                        early_unchanged = true;
                        break 'scan;
                    }
                    w >>= bits;
                    pos += 1;
                }
            }
        }

        if early_unchanged {
            return f(&palette, Some(&packed.words));
        }
        let bits = disk_bits(palette.len(), T::MIN_BITS);
        if bits == 0 {
            return f(&palette, None);
        }
        if bits == packed.bits && palette.as_slice() == packed.palette.as_slice() {
            return f(&palette, Some(&packed.words));
        }

        // Pass 2: remap directly word-to-word when width stays 4 or 5 bits.
        if packed.bits == 4 && bits == 4 {
            let mut words = [0u64; ENTRIES / 16];
            for (dst, &word) in words.iter_mut().zip(&packed.words) {
                let n0 = word & 0xF;
                if word == n0.wrapping_mul(REPEAT_4) {
                    *dst = u64::from(remap[n0 as usize]).wrapping_mul(REPEAT_4);
                    continue;
                }
                *dst = u64::from(remap[(word & 0xF) as usize])
                    | (u64::from(remap[((word >> 4) & 0xF) as usize]) << 4)
                    | (u64::from(remap[((word >> 8) & 0xF) as usize]) << 8)
                    | (u64::from(remap[((word >> 12) & 0xF) as usize]) << 12)
                    | (u64::from(remap[((word >> 16) & 0xF) as usize]) << 16)
                    | (u64::from(remap[((word >> 20) & 0xF) as usize]) << 20)
                    | (u64::from(remap[((word >> 24) & 0xF) as usize]) << 24)
                    | (u64::from(remap[((word >> 28) & 0xF) as usize]) << 28)
                    | (u64::from(remap[((word >> 32) & 0xF) as usize]) << 32)
                    | (u64::from(remap[((word >> 36) & 0xF) as usize]) << 36)
                    | (u64::from(remap[((word >> 40) & 0xF) as usize]) << 40)
                    | (u64::from(remap[((word >> 44) & 0xF) as usize]) << 44)
                    | (u64::from(remap[((word >> 48) & 0xF) as usize]) << 48)
                    | (u64::from(remap[((word >> 52) & 0xF) as usize]) << 52)
                    | (u64::from(remap[((word >> 56) & 0xF) as usize]) << 56)
                    | (u64::from(remap[((word >> 60) & 0xF) as usize]) << 60);
            }
            return f(&palette, Some(&words));
        }
        if packed.bits == 5 && bits == 5 {
            const FULL_5: usize = ENTRIES / 12;
            let mut words = [0u64; FULL_5 + 1];
            for (dst, &word) in words[..FULL_5].iter_mut().zip(&packed.words[..FULL_5]) {
                let n0 = word & 0x1F;
                if word == n0.wrapping_mul(REPEAT_5) {
                    *dst = u64::from(remap[n0 as usize]).wrapping_mul(REPEAT_5);
                    continue;
                }
                *dst = u64::from(remap[(word & 0x1F) as usize])
                    | (u64::from(remap[((word >> 5) & 0x1F) as usize]) << 5)
                    | (u64::from(remap[((word >> 10) & 0x1F) as usize]) << 10)
                    | (u64::from(remap[((word >> 15) & 0x1F) as usize]) << 15)
                    | (u64::from(remap[((word >> 20) & 0x1F) as usize]) << 20)
                    | (u64::from(remap[((word >> 25) & 0x1F) as usize]) << 25)
                    | (u64::from(remap[((word >> 30) & 0x1F) as usize]) << 30)
                    | (u64::from(remap[((word >> 35) & 0x1F) as usize]) << 35)
                    | (u64::from(remap[((word >> 40) & 0x1F) as usize]) << 40)
                    | (u64::from(remap[((word >> 45) & 0x1F) as usize]) << 45)
                    | (u64::from(remap[((word >> 50) & 0x1F) as usize]) << 50)
                    | (u64::from(remap[((word >> 55) & 0x1F) as usize]) << 55);
            }
            let tail = packed.words[FULL_5];
            words[FULL_5] = u64::from(remap[(tail & 0x1F) as usize])
                | (u64::from(remap[((tail >> 5) & 0x1F) as usize]) << 5)
                | (u64::from(remap[((tail >> 10) & 0x1F) as usize]) << 10)
                | (u64::from(remap[((tail >> 15) & 0x1F) as usize]) << 15);
            return f(&palette, Some(&words));
        }

        // Width changed or rare width (1..=3, 6..=8): unpack through remap and repack.
        let mut indices = [0u16; ENTRIES];
        let in_bits = usize::from(packed.bits);
        let mask = (1u64 << in_bits) - 1;
        let per_word = 64 / in_bits;
        let mut pos = 0usize;
        for &word in &packed.words {
            let mut w = word;
            let end = (pos + per_word).min(ENTRIES);
            while pos < end {
                indices[pos] = remap[(w & mask) as usize];
                w >>= in_bits;
                pos += 1;
            }
        }
        // Local palettes have at most 256 entries (<= 8 bits, <= 512 words).
        let mut words = [0u64; 512];
        let len = pack_slice_into(&indices, bits, &mut words);
        f(&palette, Some(&words[..len]))
    }

    /// Size of the network form without scanning the packed words.
    pub(super) fn wire_len(&self) -> usize {
        match self {
            Self::Uniform(entry) => 1 + varint_len(i32::from(entry.id())),
            Self::Packed(packed) => packed.header_len() + size_of_val(&packed.words[..]),
        }
    }

    /// The network form: bits per entry, palette, then the packed words.
    pub fn write(&self, out: &mut BytesMut) {
        match self {
            Self::Uniform(entry) => {
                out.put_u8(0);
                out.put_varint(i32::from(entry.id()));
            }
            Self::Packed(packed) => {
                packed.write_header(out);
                packed.words.iter().for_each(|&w| out.put_u64(w));
            }
        }
    }
}

impl Blocks {
    /// Only mixed sections with targets need an extra pass when built or loaded.
    pub(super) fn index_random_ticks(&mut self, active: bool) {
        let mut groups = 0;
        if active && matches!(self, Self::Packed(_)) {
            self.for_each_nonzero(
                |state| u8::from(state.random_tick_target()),
                |index, _| groups |= tick_group(index),
            );
        }
        if let Self::Packed(packed) = self {
            packed.tick_groups = groups;
        }
    }

    #[inline]
    pub(super) fn random_tick_at(&self, index: usize) -> Option<BlockState> {
        let state = match self {
            Self::Uniform(state) => *state,
            Self::Packed(packed) if packed.tick_groups & tick_group(index) == 0 => return None,
            Self::Packed(packed) => packed.get(index),
        };
        state.random_tick_target().then_some(state)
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
            let random = if data.takes_random_ticks() {
                ENTRIES as u16
            } else {
                0
            };
            return (Self::Uniform(state), non_air, fluids, random);
        }
        // Fast path for sections with at most 16 distinct block states (the
        // vast majority of newly generated terrain sections): pack 4-bit words
        // directly per 16-block row, skipping uniform rows in one word store.
        const REPEAT_4: u64 = 0x1111_1111_1111_1111;
        let mut palette: Vec<BlockState> = Vec::with_capacity(16);
        let mut counts = [0u16; 256];
        let mut words4 = [0u64; ENTRIES / 16];
        let mut prev_raw = states[0];
        let mut prev_idx = 0u16;
        palette.push(BlockState(prev_raw));
        let mut cache = [(prev_raw, 0u16); 64];
        let mut overflowed_4 = false;

        'pack4: for (dst, row) in words4.iter_mut().zip(states.as_chunks::<16>().0) {
            let first = row[0];
            if row[1..].iter().all(|&raw| raw == first) {
                let idx = if first == prev_raw {
                    prev_idx
                } else {
                    let slot = (usize::from(first) ^ (usize::from(first) >> 6)) & 63;
                    let found = if cache[slot].0 == first {
                        cache[slot].1
                    } else if let Some(i) = palette.iter().position(|&p| p.0 == first) {
                        let i = i as u16;
                        cache[slot] = (first, i);
                        i
                    } else {
                        if palette.len() == 16 {
                            overflowed_4 = true;
                            break 'pack4;
                        }
                        let i = palette.len() as u16;
                        palette.push(BlockState(first));
                        cache[slot] = (first, i);
                        i
                    };
                    prev_raw = first;
                    prev_idx = found;
                    found
                };
                counts[usize::from(idx)] += 16;
                *dst = u64::from(idx).wrapping_mul(REPEAT_4);
                continue;
            }
            let mut w = 0u64;
            for (k, &raw) in row.iter().enumerate() {
                let idx = if raw == prev_raw {
                    prev_idx
                } else {
                    let slot = (usize::from(raw) ^ (usize::from(raw) >> 6)) & 63;
                    let found = if cache[slot].0 == raw {
                        cache[slot].1
                    } else if let Some(i) = palette.iter().position(|&p| p.0 == raw) {
                        let i = i as u16;
                        cache[slot] = (raw, i);
                        i
                    } else {
                        if palette.len() == 16 {
                            overflowed_4 = true;
                            break 'pack4;
                        }
                        let i = palette.len() as u16;
                        palette.push(BlockState(raw));
                        cache[slot] = (raw, i);
                        i
                    };
                    prev_raw = raw;
                    prev_idx = found;
                    found
                };
                counts[usize::from(idx)] += 1;
                w |= u64::from(idx) << (k * 4);
            }
            *dst = w;
        }

        if !overflowed_4 {
            let (mut non_air, mut fluids, mut random) = (0u16, 0u16, 0u16);
            for (i, &state) in palette.iter().enumerate() {
                let count = counts[i];
                let data = state.data();
                if data.takes_random_ticks() {
                    random += count;
                }
                if !data.is_air() {
                    non_air += count;
                    if !data.fluid.is_empty() {
                        fluids += count;
                    }
                }
            }
            return (
                Self::Packed(Box::new(Packed {
                    bits: BlockState::MIN_BITS,
                    compacted: true,
                    tick_groups: TickGroups::MAX,
                    palette,
                    words: words4.to_vec().into_boxed_slice(),
                })),
                non_air,
                fluids,
                random,
            );
        }

        palette.clear();
        counts.fill(0);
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
            if data.takes_random_ticks() {
                random += count;
            }
            if !data.is_air() {
                non_air += count;
                if !data.fluid.is_empty() {
                    fluids += count;
                }
            }
        }
        let bits = bits_for::<BlockState>(palette.len());
        let packed = if bits == GLOBAL_BITS {
            Packed {
                bits,
                compacted: false,
                tick_groups: TickGroups::MAX,
                palette: Vec::new(),
                words: pack_slice(states, bits),
            }
        } else {
            Packed {
                bits,
                compacted: true,
                tick_groups: TickGroups::MAX,
                palette,
                words: pack_slice(&indices, bits),
            }
        };
        (Self::Packed(Box::new(packed)), non_air, fluids, random)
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
    // Only full sections fit the packed scan. On failure, find the first
    // offending index in storage order, just as for the 64 noise biome cells.
    if entries == ENTRIES && len > 0 && indices_in_bounds(bits, words, len) {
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

/// Edit a validated disk palette without mapping missing biomes to global ids.
/// Compact the result so repeated edits cannot grow the palette indefinitely.
pub(super) fn edit_biome_names<'a>(
    names: &[&'a str],
    data: &[u64],
    replace: impl Fn(usize) -> Option<&'a str>,
) -> DiskContainer<&'a str> {
    let bits = disk_bits(names.len(), u16::MIN_BITS);
    let (palette, indices) = compact((0..ENTRIES).map(|i| {
        replace(i).unwrap_or_else(|| names[if bits == 0 { 0 } else { unpack(data, bits, i) }])
    }));
    let bits = disk_bits(palette.len(), u16::MIN_BITS);
    let data = (bits > 0).then(|| pack(indices.into_iter(), bits));
    DiskContainer { palette, data }
}

/// The 64 biome cells of a section, compacted and packed as vanilla saves
/// its `noise_biomes`.
pub fn cells_to_disk(cells: &[u16; 64]) -> DiskContainer<u16> {
    let (palette, indices) = compact(cells.iter().copied());
    let bits = disk_bits(palette.len(), u16::MIN_BITS);
    let data = (bits > 0).then(|| pack(indices.into_iter(), bits));
    DiskContainer { palette, data }
}

/// The 64 biome cells of a section from its saved `noise_biomes`.
pub fn cells_from_disk(disk: DiskContainer<u16>) -> Result<[u16; 64], DiskError> {
    let DiskContainer { palette, data } = disk;
    let bits = disk_bits(palette.len(), u16::MIN_BITS);
    if bits == 0 {
        return Ok([palette[0]; 64]);
    }
    let words = check_data(data, bits, 64, "noise biome")?;
    check_indices(&words, bits, palette.len(), 64, "noise biome")?;
    Ok(std::array::from_fn(|i| palette[unpack(&words, bits, i)]))
}

/// Index of a block within its section, in vanilla's YZX order.
pub fn section_index(x: usize, y: usize, z: usize) -> usize {
    (y << 8) | (z << 4) | x
}

#[cfg(test)]
mod tests {
    mod random;
    mod tick_groups;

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
        // The global palette needs 16 bits for the current block state registry.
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
        words[100] = (3 << 8) | (15 << 12);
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
    fn validates_the_last_noise_biome_cell() {
        let mut cells = [0; 64];
        cells[1] = 1;
        cells[63] = 2;
        let mut disk = cells_to_disk(&cells);
        disk.data.as_mut().unwrap()[1] |= 3 << 62;
        assert!(matches!(
            cells_from_disk(disk),
            Err(DiskError::PaletteIndex {
                index: 3,
                len: 3,
                ..
            })
        ));
    }

    #[test]
    fn biome_widths_match_vanilla() {
        // Biomes in a section, then the longs and wire bytes vanilla 26.4
        // gives it: a local palette from 1 bit up, on disk and on the wire.
        let cases = [
            (1, 0, 2),
            (2, 64, 516),
            (3, 128, 1029),
            (5, 196, 1575),
            (9, 256, 2059),
            (17, 342, 2755),
            (33, 410, 3315),
            (65, 456, 3715),
        ];
        for (distinct, longs, wire) in cases {
            let entries: [u16; ENTRIES] = std::array::from_fn(|i| (i % distinct) as u16);
            let biomes = Biomes::from_entries(&entries);
            let mut out = BytesMut::new();
            biomes.write(&mut out);
            assert_eq!(out.len(), wire, "{distinct} biomes on the wire");

            let disk = biomes.to_disk();
            assert_eq!(disk.palette.len(), distinct);
            assert_eq!(disk.data.as_ref().map_or(0, |d| d.len()), longs);
            let mut back = StoredBiomes::from(Biomes::from_disk(disk).unwrap());
            back.compact();
            if matches!(distinct, 2 | 3) {
                assert!(back.heap_bytes() < biomes.heap_bytes());
            }
            let saved = back.expanded().to_disk();
            assert_eq!(saved.data, biomes.to_disk().data);
            let mut again = BytesMut::new();
            back.write(&mut again);
            assert_eq!(again, out, "{distinct} biomes copied from disk");
            for (i, &entry) in entries.iter().enumerate() {
                assert_eq!(back.get(i), entry);
            }
        }
    }

    #[test]
    fn biome_dictionary_checks_collisions_and_saves_space() {
        for (words, limit, palette_len) in [(64, 54, 2), (128, 110, 4)] {
            for nonzero in [limit, limit + 1] {
                // These three words all hash to slot 158. Zero has its own entry.
                let mut data = vec![1, 234, 611];
                data.extend(2..nonzero - 1);
                data.resize(words, 0);
                let plain = Biomes::from_disk(DiskContainer {
                    palette: (0..palette_len).collect(),
                    data: Some(data.into_boxed_slice()),
                })
                .unwrap();
                let mut stored = StoredBiomes::from(plain.clone());
                stored.compact();
                let indexed = matches!(stored, StoredBiomes::Indexed(_));
                assert_eq!(indexed, nonzero == limit);
                for i in 0..ENTRIES {
                    assert_eq!(stored.get(i), plain.get(i));
                }
            }
        }
    }

    #[test]
    fn invalid_biome_word_is_rejected_before_compaction() {
        let mut words = vec![0; 128];
        words[127] = 3 << 62;
        assert!(matches!(
            Biomes::from_disk(DiskContainer {
                palette: vec![0, 1, 2],
                data: Some(words.into_boxed_slice()),
            }),
            Err(DiskError::PaletteIndex {
                index: 3,
                len: 3,
                ..
            })
        ));
    }

    #[test]
    fn biomes_grow_from_one_bit() {
        let mut biomes = Biomes::Uniform(3);
        assert_eq!(biomes.set(70, 9), 3);
        let Biomes::Packed(packed) = &biomes else {
            panic!()
        };
        assert_eq!((packed.bits, packed.words.len()), (1, 64));
        (0..5).for_each(|i| {
            biomes.set(i, 20 + i as u16);
        });
        let Biomes::Packed(packed) = &biomes else {
            panic!()
        };
        assert_eq!(packed.bits, 3);
        assert_eq!(
            (biomes.get(70), biomes.get(4), biomes.get(4095)),
            (9, 24, 3)
        );
    }

    #[test]
    fn direct_packing_matches_individual_counts_and_disk_words() {
        use glowberry_data::block;

        // Multiples of 65 below 4096 all collide in the row packer's cache.
        let mut choices = [0u16; 16];
        for (i, id) in choices.iter_mut().enumerate() {
            *id = i as u16 * 65;
        }
        choices[2] = block::WATER.0;
        choices[3] = block::GRASS_BLOCK.0;
        let mut seed = 42u32;
        for distinct in 2..=16 {
            for uniform_rows in [true, false] {
                let mut states = [0; ENTRIES];
                for row in states.as_chunks_mut::<16>().0 {
                    for id in &mut *row {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        *id = choices[(seed >> 16) as usize % distinct];
                    }
                    if uniform_rows || seed & 0x10000 == 0 {
                        let first = row[0];
                        row.fill(first);
                    }
                }

                let (blocks, non_air, fluids, random) = Blocks::from_states_counted(&states);
                let mut counts = [0u16; 3];
                for id in states {
                    let data = BlockState(id).data();
                    counts[0] += u16::from(!data.is_air());
                    counts[1] += u16::from(!data.fluid.is_empty());
                    counts[2] += u16::from(data.takes_random_ticks());
                }
                assert_eq!([non_air, fluids, random], counts);
                let (palette, indices) = compact(states.into_iter().map(BlockState));
                let words = pack(indices.into_iter(), 4);
                blocks.for_disk(|saved, data| {
                    assert_eq!(saved, palette);
                    assert_eq!(data, Some(words.as_ref()));
                });
            }
        }
    }

    #[test]
    fn counted_packing_handles_highest_state_first() {
        for rest in [0u16, 1] {
            let mut states = [rest; ENTRIES];
            // The registry's last state, the closest a real id gets to the old
            // `u16::MAX` sentinel (which is no valid state).
            states[0] = (glowberry_data::BLOCK_STATE_COUNT - 1) as u16;
            let (blocks, ..) = Blocks::from_states_counted(&states);
            for (i, &s) in states.iter().enumerate() {
                assert_eq!(blocks.get(i), BlockState(s));
            }
        }
    }

    #[test]
    fn for_disk_matches_to_disk_across_widths_and_remaps() {
        // 4-bit remapped (first entry replaced so palette order changes) and 4-bit shrunk.
        let mut c4 = Blocks::Uniform(BlockState(1));
        c4.set(0, BlockState(2));
        c4.set(17, BlockState(3));
        c4.set(0, BlockState(3));
        let expected = c4.to_disk();
        c4.for_disk(|pal, data| {
            assert_eq!(pal, expected.palette.as_slice());
            assert_eq!(data, expected.data.as_deref());
        });

        // 5-bit unchanged, 5-bit remapped (including tail word 341), and 5-bit shrunk to 4-bit.
        let mut c5 = Blocks::Uniform(BlockState(1));
        for i in 0..20usize {
            c5.set(i * 17, BlockState((i + 2) as u16));
        }
        c5.set(4093, BlockState(21));
        c5.set(4095, BlockState(22));
        let expected = c5.to_disk();
        c5.for_disk(|pal, data| {
            assert_eq!(pal, expected.palette.as_slice());
            assert_eq!(data, expected.data.as_deref());
        });

        // Reorder palette by replacing slot 0's first occurrence.
        c5.set(0, BlockState(22));
        let expected = c5.to_disk();
        c5.for_disk(|pal, data| {
            assert_eq!(pal, expected.palette.as_slice());
            assert_eq!(data, expected.data.as_deref());
        });

        // Shrink 5-bit back down to <= 16 entries (4-bit disk output).
        for i in 5..20usize {
            c5.set(i * 17, BlockState(1));
        }
        let expected = c5.to_disk();
        c5.for_disk(|pal, data| {
            assert_eq!(pal, expected.palette.as_slice());
            assert_eq!(data, expected.data.as_deref());
        });

        // `from_states_counted` with > 16 distinct states exercises the overflow fallback.
        let mut states = [1u16; ENTRIES];
        for i in 0..24usize {
            states[i * 19] = (i + 2) as u16;
        }
        let (blocks, non_air, ..) = Blocks::from_states_counted(&states);
        assert_eq!(non_air, ENTRIES as u16);
        for (i, &s) in states.iter().enumerate() {
            assert_eq!(blocks.get(i), BlockState(s));
        }
    }

    #[cfg(any(test, feature = "embedded"))]
    #[test]
    fn swar_index_scan_matches_scalar_across_all_widths() {
        for bits in 1u8..=16 {
            let max_val = 1usize << bits;
            let per_word = 64 / usize::from(bits);
            let len = ENTRIES.div_ceil(per_word);
            let mut limits = vec![1, max_val - 1];
            if max_val > 3 {
                limits.push(2);
                limits.push(max_val / 2);
                limits.push(max_val / 2 + 1);
            }
            limits.sort_unstable();
            limits.dedup();
            for limit in limits {
                // Fill every active lane with `limit - 1`, and set all unused
                // high bits and trailing lanes to 1s to verify padding is ignored.
                let mut words = vec![0u64; len];
                let mut filled = 0;
                for word in &mut words {
                    let count = per_word.min(ENTRIES - filled);
                    for lane in 0..count {
                        *word |= ((limit - 1) as u64) << (lane * usize::from(bits));
                    }
                    let used_bits = count * usize::from(bits);
                    if used_bits < 64 {
                        *word |= !0u64 << used_bits;
                    }
                    filled += count;
                }
                assert!(
                    indices_in_bounds(bits, &words, limit),
                    "bits={bits} limit={limit} rejected valid max values with padding"
                );
                // Now bump one active lane at a time to `limit` and to `max_val - 1`:
                // first lane, every lane in word 0, and the final active lane.
                let mut probe_positions: Vec<usize> = (0..per_word).collect();
                probe_positions.push(ENTRIES - 1);
                if ENTRIES >= 2 {
                    probe_positions.push(ENTRIES - 2);
                }
                for idx in probe_positions {
                    let w = idx / per_word;
                    let shift = (idx % per_word) * usize::from(bits);
                    let mask = ((1u64 << bits) - 1) << shift;
                    for bad in [limit, max_val - 1] {
                        let saved = words[w];
                        words[w] = (saved & !mask) | ((bad as u64) << shift);
                        assert!(
                            !indices_in_bounds(bits, &words, limit),
                            "bits={bits} limit={limit} idx={idx} bad={bad} was accepted"
                        );
                        words[w] = saved;
                    }
                }
            }
        }
    }
}
