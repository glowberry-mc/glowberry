//! One section's worth of one light channel.

/// Light levels for a 16x16x16 section, in vanilla's YZX order.
#[derive(Clone, Debug, PartialEq, Eq)]
    /// Every voxel at one level. Costs no heap.
    Uniform(u8),
    /// Two 4 bit levels per byte, low nibble first.
    Nibbles(Box<[u8; 2048]>),
    /// Sky light in a section that stores nothing: each column carries the
    /// level at the bottom of the nearest concrete layer above it, or 15 if
    /// there is none. That is what open air under an overhang settles to, so
    /// it costs no heap either.
    Implied,
}

    /// A stored array, collapsed when every level is the same.
    pub fn from_nibbles(nibbles: Box<[u8; 2048]>) -> Self {
        let first = nibbles[0];
        if first >> 4 == first & 0xF && nibbles.iter().all(|&b| b == first) {
        } else {
        }
    }

    /// The 2,048 bytes vanilla stores and sends.
    pub fn to_nibbles(&self) -> Box<[u8; 2048]> {
        match self {
        }
    }

    /// The level at a section index. Implied layers need their chunk to resolve.
    #[inline]
    pub(crate) fn get(&self, index: usize) -> Option<u8> {
        match self {
        }
    }

    /// Sets one level on a concrete layer, returning whether it changed.
    pub(crate) fn set(&mut self, index: usize, level: u8) -> bool {
        let nibbles = match self {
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
    pub(crate) fn compact(&mut self) {
            let first = nibbles[0];
            if first >> 4 == first & 0xF && nibbles.iter().all(|&b| b == first) {
            }
        }
    }

    pub(crate) fn is_zero(&self) -> bool {
        match self {
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nibbles_are_low_first_and_collapse() {
        assert!(layer.set(1, 7));
        assert!(!layer.set(1, 7));
            panic!("expanded on write")
        };
        assert_eq!(bytes[0], 0x70);
        assert!(layer.set(1, 0));
        layer.compact();
        assert_eq!(
        );
    }
}
