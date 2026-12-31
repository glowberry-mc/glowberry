//! Finished sections replace their biomes as a whole. Keep repeated words
//! once here without adding a branch to block reads.
use super::*;

/// Indexed sections keep one byte per word followed by the dictionary, in
/// the same allocation. Only the in-memory representation changes.
#[derive(Clone)]
pub enum StoredBiomes {
    Plain(Biomes),
    Indexed(Box<Packed<u16>>),
}

const _: () = assert!(size_of::<StoredBiomes>() == size_of::<Biomes>());

impl From<Biomes> for StoredBiomes {
    fn from(value: Biomes) -> Self {
        Self::Plain(value)
    }
}

impl StoredBiomes {
    pub(in crate::world) fn compact(&mut self) {
        let Self::Plain(Biomes::Packed(p)) = self else {
            return;
        };
        // One or two bits per entry give exactly 64 or 128 words.
        if p.bits > 2 || p.is_global() {
            return;
        }
        let Some(words) = index_words(&p.words) else {
            return;
        };
        let Self::Plain(Biomes::Packed(mut packed)) =
            std::mem::replace(self, Biomes::Uniform(0).into())
        else {
            unreachable!()
        };
        packed.words = words;
        *self = Self::Indexed(packed);
    }

    pub fn get(&self, index: usize) -> u16 {
        match self {
            Self::Plain(b) => b.get(index),
            Self::Indexed(p) => {
                let (word, shift) = p.slot(index);
                let (codes, dict) = split(p);
                let code = codes[word / 8].to_le_bytes()[word % 8];
                let data = dict[usize::from(code)];
                p.palette[((data >> shift) & ((1 << p.bits) - 1)) as usize]
            }
        }
    }

    pub fn any_state(&self, f: impl FnMut(u16) -> bool) -> bool {
        match self {
            Self::Plain(b) => b.any_state(f),
            Self::Indexed(p) => p.palette.iter().copied().any(f),
        }
    }

    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Plain(b) => b.heap_bytes(),
            Self::Indexed(p) => {
                size_of_val(p.as_ref()) + size_of_val(&p.words[..]) + size_of_val(&p.palette[..])
            }
        }
    }

    /// Saves and worker jobs use the same palette order and padding as before.
    pub(in crate::world) fn expanded(&self) -> std::borrow::Cow<'_, Biomes> {
        match self {
            Self::Plain(b) => std::borrow::Cow::Borrowed(b),
            Self::Indexed(p) => {
                let (codes, dict) = split(p);
                let words = codes
                    .iter()
                    .flat_map(|w| w.to_le_bytes().map(|i| dict[usize::from(i)]))
                    .collect();
                std::borrow::Cow::Owned(Biomes::Packed(Box::new(Packed {
                    words,
                    palette: p.palette.clone(),
                    ..**p
                })))
            }
        }
    }

    pub(in crate::world) fn wire_len(&self) -> usize {
        match self {
            Self::Plain(b) => b.wire_len(),
            Self::Indexed(p) => p.header_len() + ENTRIES / 8 * usize::from(p.bits),
        }
    }

    pub fn write(&self, out: &mut BytesMut) {
        match self {
            Self::Plain(b) => b.write(out),
            Self::Indexed(p) => {
                p.write_header(out);
                let (codes, dict) = split(p);
                for group in codes {
                    let row = group
                        .to_le_bytes()
                        .map(|code| dict[usize::from(code)].to_be_bytes());
                    out.extend_from_slice(row.as_flattened());
                }
            }
        }
    }
}

fn split(p: &Packed<u16>) -> (&[u64], &[u64]) {
    p.words.split_at(ENTRIES / 64 / 8 * usize::from(p.bits))
}

fn index_words(words: &[u64]) -> Option<Box<[u64]>> {
    let mut table = [0u8; 256];
    let mut dict = [0u64; 128];
    let mut codes = [0u8; 128];
    let header = words.len() / 8;
    // Slot zero already represents a word of zeroes. A hash collision
    // can cost a duplicate dictionary entry, never a different value.
    let mut len = 1;
    for (&word, code) in words.iter().zip(&mut codes) {
        let hash = (word.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as usize;
        if dict[usize::from(table[hash])] != word {
            if header + len + 1 >= words.len() {
                return None;
            }
            table[hash] = len as u8;
            dict[len] = word;
            len += 1;
        }
        *code = table[hash];
    }
    let mut indexed = Vec::with_capacity(header + len);
    indexed.extend(
        codes.as_chunks::<8>().0[..header]
            .iter()
            .copied()
            .map(u64::from_le_bytes),
    );
    indexed.extend_from_slice(&dict[..len]);
    Some(indexed.into_boxed_slice())
}
