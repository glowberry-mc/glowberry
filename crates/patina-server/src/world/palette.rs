//! Block storage for one 16x16x16 section.
//!
//! Uses vanilla's bit widths and packing exactly (see docs/memory.md), so the
//! network encoding is a straight copy of the words. A section holding a
//! single state, which covers most of the sky and deep stone, costs no heap.

use bytes::{BufMut, BytesMut};
use patina_data::{BLOCK_STATE_COUNT, BlockState};
use patina_protocol::WriteExt;

/// Entries in a section.
const ENTRIES: usize = 4096;

/// Bits per entry once the palette is dropped and entries are global state ids.
const GLOBAL_BITS: u8 = ceil_log2(BLOCK_STATE_COUNT as usize);

const fn ceil_log2(n: usize) -> u8 {
    if n <= 1 {
        0
    } else {
        (usize::BITS - (n - 1).leading_zeros()) as u8
    }
}

/// Vanilla's storage width for a palette of `len` states.
fn bits_for(len: usize) -> u8 {
    match ceil_log2(len) {
        0 => 0,
        1..=4 => 4,
        bits @ 5..=8 => bits,
        _ => GLOBAL_BITS,
    }
}

pub enum Blocks {
    Uniform(BlockState),
    Packed(Box<Packed>),
}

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
        let per_word = 64 / self.bits as usize;
        (
            index / per_word,
            (index % per_word) as u32 * u32::from(self.bits),
        )
    }

    fn raw(&self, index: usize) -> u64 {
        let (word, shift) = self.slot(index);
        (self.words[word] >> shift) & ((1 << self.bits) - 1)
    }

    fn set_raw(&mut self, index: usize, value: u64) {
        let (word, shift) = self.slot(index);
        let mask = ((1u64 << self.bits) - 1) << shift;
        self.words[word] = (self.words[word] & !mask) | (value << shift);
    }

    fn get(&self, index: usize) -> BlockState {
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
}
