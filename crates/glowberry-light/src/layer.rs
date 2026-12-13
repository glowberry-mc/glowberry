//! One section's worth of one light channel.

/// Bytes in a full layer: 4,096 levels at 4 bits each.
const BYTES: usize = 2048;
/// A sparse layer splits the section into this many 4x4x4 cubes.
const CUBES: usize = 64;
/// Bytes of one cube's levels: four rows of four levels for each of four
/// heights, two bytes a row.
const CUBE_BYTES: usize = 32;
/// The first cube table value that names stored levels, not a level itself.
const STORED: u8 = 16;
/// More mixed cubes than this and a sparse layer saves under a fifth of the
/// full array, which isn't worth the slower reads.
const MAX_STORED_CUBES: usize = 48;

/// Light levels for a 16x16x16 section, in vanilla's YZX order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionLight {
    /// Every voxel at one level. Costs no heap.
    Uniform(u8),
    /// Two 4 bit levels per byte, low nibble first.
    Nibbles(Box<[u8; BYTES]>),
    /// A settled layer that is mostly dark or mostly open sky. One byte for
    /// each 4x4x4 cube, ordered like the levels, gives the level the whole
    /// cube holds, or [`STORED`] plus the number of the 32 byte block that
    /// follows the table with the cube's own levels. Lava at the bottom of a
    /// cave lights a few cubes of its section, so this is a few hundred
    /// bytes where the full array is 2,048. A write turns it back into
    /// [`Nibbles`](Self::Nibbles) until the engine has settled again.
    Sparse(Box<[u8]>),
    /// Sky light in a section that stores nothing: each column carries the
    /// level at the bottom of the nearest concrete layer above it, or 15 if
    /// there is none. That is what open air under an overhang settles to, so
    /// it costs no heap either.
    Implied,
}

/// The sparse form of a full layer, if few enough cubes are mixed.
fn sparse(nibbles: &[u8; BYTES]) -> Option<Box<[u8]>> {
    let mut packed = [0; CUBES + MAX_STORED_CUBES * CUBE_BYTES];
    let mut len = CUBES;
    for cy in 0..4 {
        let y_base = cy << 9;
        for cz in 0..4 {
            let yz_base = y_base | (cz << 5);
            for cx in 0..4 {
                let cube = (cy << 4) | (cz << 2) | cx;
                let base = yz_base | (cx << 1);
                let first = nibbles[base];
                let mut uniform = (first >> 4) == (first & 0xF);
                if uniform {
                    let pair = u16::from_ne_bytes([first, first]);
                    'check: for dy in 0..4 {
                        let y_off = base + (dy << 7);
                        for dz in 0..4 {
                            let at = y_off + (dz << 3);
                            if u16::from_ne_bytes([nibbles[at], nibbles[at + 1]]) != pair {
                                uniform = false;
                                break 'check;
                            }
                        }
                    }
                }
                if uniform {
                    packed[cube] = first & 0xF;
                    continue;
                }
                if len == packed.len() {
                    return None;
                }
                packed[cube] = STORED + ((len - CUBES) / CUBE_BYTES) as u8;
                for dy in 0..4 {
                    let y_off = base + (dy << 7);
                    for dz in 0..4 {
                        let at = y_off + (dz << 3);
                        packed[len] = nibbles[at];
                        packed[len + 1] = nibbles[at + 1];
                        len += 2;
                    }
                }
            }
        }
    }
    Some(packed[..len].into())
}

fn sparse_level(packed: &[u8], index: usize) -> u8 {
    let (y, z, x) = (index >> 8, index >> 4 & 15, index & 15);
    let cube = packed[(y >> 2) << 4 | (z >> 2) << 2 | x >> 2];
    if cube < STORED {
        return cube;
    }
    let block = CUBES + usize::from(cube - STORED) * CUBE_BYTES;
    let byte = packed[block + ((y & 3) << 3 | (z & 3) << 1 | (x >> 1 & 1))];
    (byte >> ((x & 1) * 4)) & 0xF
}

impl SectionLight {
    /// A stored array, in the smallest form that holds it.
    pub fn from_nibbles(nibbles: Box<[u8; BYTES]>) -> Self {
        let mut layer = SectionLight::Nibbles(nibbles);
        layer.collapse();
        layer.thin();
        layer
    }

    /// The 2,048 bytes vanilla stores and sends.
    pub fn to_nibbles(&self) -> Box<[u8; BYTES]> {
        let mut nibbles = Box::new([0; BYTES]);
        self.write_nibbles(&mut nibbles);
        nibbles
    }

    /// Writes the 2,048 bytes vanilla stores and sends.
    pub fn write_nibbles(&self, out: &mut [u8; BYTES]) {
        match self {
            SectionLight::Uniform(level) => out.fill(level * 0x11),
            SectionLight::Nibbles(nibbles) => out.copy_from_slice(&nibbles[..]),
            SectionLight::Sparse(packed) => {
                for cy in 0..4 {
                    let y_base = cy << 9;
                    for cz in 0..4 {
                        let yz_base = y_base | (cz << 5);
                        for cx in 0..4 {
                            let cube = (cy << 4) | (cz << 2) | cx;
                            let base = yz_base | (cx << 1);
                            let entry = packed[cube];
                            if let Some(block) = entry.checked_sub(STORED) {
                                let from = CUBES + usize::from(block) * CUBE_BYTES;
                                let levels = &packed[from..from + CUBE_BYTES];
                                let mut row = 0;
                                for dy in 0..4 {
                                    let y_off = base + (dy << 7);
                                    for dz in 0..4 {
                                        let at = y_off + (dz << 3);
                                        out[at] = levels[row];
                                        out[at + 1] = levels[row + 1];
                                        row += 2;
                                    }
                                }
                            } else {
                                let fill = entry * 0x11;
                                for dy in 0..4 {
                                    let y_off = base + (dy << 7);
                                    for dz in 0..4 {
                                        let at = y_off + (dz << 3);
                                        out[at] = fill;
                                        out[at + 1] = fill;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            SectionLight::Implied => unreachable!("implied layers are never stored"),
        }
    }

    /// The level at a section index. Implied layers need their chunk to resolve.
    #[inline]
    pub(crate) fn get(&self, index: usize) -> Option<u8> {
        match self {
            SectionLight::Uniform(level) => Some(*level),
            SectionLight::Nibbles(nibbles) => {
                Some((nibbles[index >> 1] >> ((index & 1) * 4)) & 0xF)
            }
            SectionLight::Sparse(packed) => Some(sparse_level(packed, index)),
            SectionLight::Implied => None,
        }
    }

    /// If the 4x4x4 cube `(cy, cz, cx)` has a uniform level without scanning
    /// its voxels, returns that level.
    #[inline]
    pub(crate) fn cube_uniform(&self, cy: usize, cz: usize, cx: usize) -> Option<u8> {
        match self {
            SectionLight::Uniform(level) => Some(*level),
            SectionLight::Sparse(packed) => {
                let entry = packed[(cy << 4) | (cz << 2) | cx];
                (entry < STORED).then_some(entry)
            }
            SectionLight::Nibbles(_) | SectionLight::Implied => None,
        }
    }

    /// The 16 packed 4-bit light levels along `x = 0..16` for fixed `(ly, lz)`,
    /// when cheap to read as one `u64`.
    #[inline]
    pub(crate) fn z_row_u64(&self, ly: usize, lz: usize) -> Option<u64> {
        match self {
            SectionLight::Uniform(level) => Some(u64::from_ne_bytes([level * 0x11; 8])),
            SectionLight::Nibbles(nibbles) => {
                let off = (ly << 7) | (lz << 3);
                Some(u64::from_ne_bytes(
                    nibbles[off..off + 8].try_into().unwrap(),
                ))
            }
            SectionLight::Sparse(_) | SectionLight::Implied => None,
        }
    }

    /// Sets one level on a concrete layer, returning whether it changed.
    pub(crate) fn set(&mut self, index: usize, level: u8) -> bool {
        let nibbles = match self {
            SectionLight::Nibbles(nibbles) => nibbles,
            SectionLight::Implied => unreachable!("implied layers are made concrete before writes"),
            // A write that changes nothing leaves the compact forms alone.
            _ if self.get(index) == Some(level) => return false,
            _ => {
                *self = SectionLight::Nibbles(self.to_nibbles());
                let SectionLight::Nibbles(nibbles) = self else {
                    unreachable!()
                };
                nibbles
            }
        };
        let shift = (index & 1) * 4;
        let byte = &mut nibbles[index >> 1];
        let old = (*byte >> shift) & 0xF;
        *byte = (*byte & !(0xF << shift)) | (level << shift);
        old != level
    }

    /// Back to `Uniform` if every level is the same.
    pub(crate) fn collapse(&mut self) {
        if let SectionLight::Nibbles(nibbles) = self {
            let first = nibbles[0];
            if first >> 4 == first & 0xF {
                let word = u64::from_ne_bytes([first; 8]);
                if nibbles
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .all(|chunk| u64::from_ne_bytes(*chunk) == word)
                {
                    *self = SectionLight::Uniform(first & 0xF);
                }
            }
        }
    }

    /// From a full array to `Sparse` if that is much smaller.
    pub(crate) fn thin(&mut self) {
        if let SectionLight::Nibbles(nibbles) = self
            && let Some(packed) = sparse(nibbles)
        {
            *self = SectionLight::Sparse(packed);
        }
    }

    pub(crate) fn is_zero(&self) -> bool {
        match self {
            SectionLight::Uniform(level) => *level == 0,
            SectionLight::Nibbles(nibbles) => nibbles
                .as_chunks::<8>()
                .0
                .iter()
                .all(|chunk| u64::from_ne_bytes(*chunk) == 0),
            // Only cubes hold levels here, and a stored cube is never uniform.
            SectionLight::Sparse(packed) => packed[..CUBES].iter().all(|&cube| cube == 0),
            SectionLight::Implied => false,
        }
    }

    /// Heap bytes behind this layer, for measurements.
    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            SectionLight::Uniform(_) | SectionLight::Implied => 0,
            SectionLight::Nibbles(_) => BYTES,
            SectionLight::Sparse(packed) => packed.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nibbles_are_low_first_and_collapse() {
        let mut layer = SectionLight::Uniform(0);
        assert!(layer.set(1, 7));
        assert!(!layer.set(1, 7));
        let SectionLight::Nibbles(bytes) = &layer else {
            panic!("expanded on write")
        };
        assert_eq!(bytes[0], 0x70);
        assert!(layer.set(1, 0));
        layer.collapse();
        assert_eq!(layer, SectionLight::Uniform(0));
        assert_eq!(
            SectionLight::from_nibbles(Box::new([0xFF; 2048])),
            SectionLight::Uniform(15)
        );
    }

    /// A dim light in an otherwise dark section, as a full array.
    fn glow() -> Box<[u8; 2048]> {
        let mut layer = SectionLight::Uniform(0);
        for index in 0..4096usize {
            let (y, z, x) = (index >> 8, index >> 4 & 15, index & 15);
            let distance = y.abs_diff(5) + z.abs_diff(9) + x.abs_diff(2);
            layer.set(index, 7u8.saturating_sub(distance as u8));
        }
        layer.to_nibbles()
    }

    #[test]
    fn sparse_layers_read_and_expand_as_the_array_they_came_from() {
        let full = glow();
        let layer = SectionLight::from_nibbles(full.clone());
        let SectionLight::Sparse(packed) = &layer else {
            panic!("one dim light leaves most cubes dark")
        };
        assert!(packed.len() < 2048 / 2, "{} bytes", packed.len());
        assert!(!layer.is_zero());

        // Scattered levels over open sky, from a few voxels to most cubes.
        let mut seed = 42u32;
        let mut random = move |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % below
        };
        let scattered = (0..40).map(|round| {
            let mut layer = SectionLight::Uniform(15);
            for _ in 0..round * 3 {
                layer.set(random(4096) as usize, random(16) as u8);
            }
            layer.to_nibbles()
        });
        for full in scattered.chain([full]) {
            let layer = SectionLight::from_nibbles(full.clone());
            assert_eq!(layer.to_nibbles(), full);
            let direct = SectionLight::Nibbles(full);
            assert!((0..4096).all(|index| layer.get(index) == direct.get(index)));
        }
    }

    #[test]
    fn sparse_layers_expand_on_a_real_write_only() {
        let mut layer = SectionLight::from_nibbles(glow());
        let lit = layer.get(5 << 8 | 9 << 4 | 2);
        assert_eq!(lit, Some(7));
        assert!(!layer.set(5 << 8 | 9 << 4 | 2, 7));
        assert!(matches!(layer, SectionLight::Sparse(_)));
        assert!(layer.set(5 << 8 | 9 << 4 | 2, 0));
        assert!(matches!(layer, SectionLight::Nibbles(_)));
        assert_eq!(layer.get(5 << 8 | 9 << 4 | 3), Some(6));
    }

    #[test]
    fn busy_layers_stay_full_arrays() {
        // Every cube mixed: nothing to gain.
        let mut noisy = Box::new([0; 2048]);
        for (at, byte) in noisy.iter_mut().enumerate() {
            *byte = (at % 7) as u8;
        }
        assert!(matches!(
            SectionLight::from_nibbles(noisy),
            SectionLight::Nibbles(_)
        ));
    }
}
