//! Block and sky light in loaded chunks.
//!
//! Each chunk owns a [`ChunkLight`]: one nibble layer per section and
//! channel, the lowest y in each column that still sees the open sky, and
//! the masks that decide which sections are stored, saved and sent. The
//! [`Relighter`] works on those in place through [`LightWorld`] and
//! [`LitChunk`], which the server implements over its own chunks.
//!
//! Light settles to the same values vanilla reaches. How it gets there is
//! Glowberry's own: one pass that removes light which may have depended on a
//! change, then a pass that spreads light from the brightest voxels down, so
//! each voxel is settled once.

mod border;
mod chunk;
mod engine;
mod layer;
mod occlusion;

pub use border::BorderFaces;
pub use chunk::{ChunkLight, PacketLight};
pub use engine::{LightWorld, LitChunk, Relighter, direct_sky};
pub use layer::SectionLight;
pub use occlusion::lights_alike;

/// Whether a block above an opaque surface cuts off all light at its base.
pub fn covers_surface(above: glowberry_data::BlockState) -> bool {
    above.data().light_block == 15
        || occlusion::shared_face_is_closed(
            above,
            glowberry_data::block::AIR,
            engine::Direction::Down,
        )
}

/// Light's two channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Sky = 0,
    Block = 1,
}

impl Channel {
    pub const BOTH: [Channel; 2] = [Channel::Sky, Channel::Block];
}

/// A dimension's vertical extent. Light covers one more section below and
/// one more above the blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Height {
    /// The lowest block y, a multiple of 16.
    pub min_y: i32,
    /// Sections of blocks.
    pub sections: usize,
    /// Whether the dimension has sky light. Without it the sky channel
    /// stays dark and is neither saved nor sent.
    pub sky: bool,
}

impl Height {
    /// The overworld: y -64 to 319.
    pub const OVERWORLD: Height = Height::new(-64, 24);

    pub const fn new(min_y: i32, sections: usize) -> Self {
        // Section masks are one u64 and column tops are packed in 9 bits.
        assert!(min_y % 16 == 0 && sections + 2 <= 31);
        Self {
            min_y,
            sections,
            sky: true,
        }
    }

    /// The same extent in a dimension with no sky light, such as the Nether.
    pub const fn without_sky(self) -> Self {
        Self { sky: false, ..self }
    }

    pub const fn light_sections(self) -> usize {
        self.sections + 2
    }

    /// The lowest y light covers.
    pub const fn min_light_y(self) -> i32 {
        self.min_y - 16
    }

    /// One above the highest block.
    pub const fn max_y(self) -> i32 {
        self.min_y + self.sections as i32 * 16
    }

    /// The light section holding `y`, if light covers it.
    #[inline]
    pub fn light_index(self, y: i32) -> Option<usize> {
        let index = (y - self.min_light_y()) >> 4;
        (0..self.light_sections() as i32)
            .contains(&index)
            .then_some(index as usize)
    }

    /// Every light section, as a mask.
    pub const fn light_mask(self) -> u64 {
        (1 << self.light_sections()) - 1
    }
}
