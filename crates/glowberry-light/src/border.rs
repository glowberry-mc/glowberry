//! Compact outer-face light and occlusion snapshots for finished chunks.
//!
//! A finished chunk leaves the generation pipeline's partial slots once it is
//! handed to the game thread, while diagonal neighbours may still be sampled
//! for animal population light through shared side chunks that have not yet
//! promoted. Keeping only the four 1-voxel-thick outer faces' sky light and
//! occluding block shapes lets [`crate::Relighter::prelight_region`] propagate
//! corner sky light through side chunks during its temporary sampling pass
//! without holding the finished chunk itself. Because `prelight_region`
//! restores all nine chunks (including the centre) to their isolated pre-light
//! before returning, these snapshots never affect final chunk light.

use bytes::{Buf, BufMut};
use glowberry_data::{BLOCK_STATE_COUNT, BlockState};

use crate::{
    Channel, Height, LitChunk,
    SectionLight::Uniform,
    chunk::local_index,
    engine::{Direction, block_in},
    occlusion,
};

const HORIZONTAL: [Direction; 4] = [
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

#[derive(Clone, Debug)]
pub(crate) enum FaceSection {
    /// Every voxel holds the same level and no geometry can affect its spread.
    Uniform(u8),
    /// Two 4-bit sky levels per byte (low nibble for even `along`, high for odd),
    /// indexed by `((ly << 4) | along) >> 1`, plus only those voxels with
    /// sky >= 2 and occluding geometry (sorted by index).
    Mixed {
        sky: Box<[u8; 128]>,
        occluders: Box<[(u8, BlockState)]>,
    },
}

/// The four outer faces of the light used for animal placement.
#[derive(Clone, Debug)]
pub struct BorderFaces {
    faces: [Box<[FaceSection]>; 4],
}

impl BorderFaces {
    /// Extracts the four horizontal sky-light faces of `chunk`.
    pub fn extract<C: LitChunk>(chunk: &C, height: Height) -> Self {
        Self::collect(chunk, height, None)
    }

    /// For an unloaded neighbour the game thread cannot supply block light
    /// either. Both channels lose the same amount crossing the border, and
    /// animal placement only samples their maximum. Keep one nibble as usual.
    pub fn saved<C: LitChunk>(
        chunk: &C,
        height: Height,
        sections: std::ops::RangeInclusive<i32>,
    ) -> Self {
        Self::collect(chunk, height, Some(sections))
    }

    fn collect<C: LitChunk>(
        chunk: &C,
        height: Height,
        saved: Option<std::ops::RangeInclusive<i32>>,
    ) -> Self {
        let light = chunk.light();
        let min_light_y = height.min_light_y();
        let sections = height.light_sections();
        let faces = HORIZONTAL.map(|dir| {
            (0..sections)
                .map(|index| {
                    if !height.sky
                        || saved.as_ref().is_some_and(|range| {
                            !range.contains(&((min_light_y >> 4) + index as i32))
                        })
                    {
                        return FaceSection::Uniform(0);
                    }
                    let block = saved.as_ref().map(|_| light.layer(Channel::Block, index));
                    let uniform_level = match (light.layer(Channel::Sky, index), block) {
                        (Uniform(sky), None) => Some(*sky),
                        (Uniform(sky), Some(Uniform(block))) => Some(*sky.max(block)),
                        _ => None,
                    };
                    // Levels below two cannot spread across the border, even through air.
                    if let Some(level @ 0..=1) = uniform_level {
                        return FaceSection::Uniform(level);
                    }
                    let block_section = index.checked_sub(1).filter(|&s| s < height.sections);
                    let no_occluders = block_section.is_none_or(|s| {
                        chunk.is_section_empty(s)
                            || chunk
                                .uniform_block(s)
                                .is_some_and(|st| !occlusion::has_geometry(st))
                    });
                    if no_occluders && let Some(level) = uniform_level {
                        return FaceSection::Uniform(level);
                    }
                    let bottom = min_light_y + index as i32 * 16;
                    let mut sky_bytes = [0u8; 128];
                    let mut occluders = Vec::new();
                    let mut first = 0u8;
                    let mut uniform = true;
                    for ly in 0..16usize {
                        let y = bottom + ly as i32;
                        for along in 0..16usize {
                            let (lx, lz) = dir.face_column(along);
                            let cell = local_index(lx, y, lz);
                            let mut sky = light.get(Channel::Sky, index, cell);
                            if saved.is_some() {
                                sky = sky.max(light.get(Channel::Block, index, cell));
                            }
                            let i = (ly << 4) | along;
                            if i == 0 {
                                first = sky;
                            } else if sky != first {
                                uniform = false;
                            }
                            if i & 1 == 0 {
                                sky_bytes[i >> 1] = sky;
                            } else {
                                sky_bytes[i >> 1] |= sky << 4;
                            }
                            if !no_occluders && sky >= 2 {
                                let state = block_in(chunk, height, [lx as i32, y, lz as i32]);
                                if occlusion::has_geometry(state) {
                                    occluders.push((i as u8, state));
                                }
                            }
                        }
                    }
                    if uniform && occluders.is_empty() {
                        FaceSection::Uniform(first)
                    } else {
                        FaceSection::Mixed {
                            sky: Box::new(sky_bytes),
                            occluders: occluders.into_boxed_slice(),
                        }
                    }
                })
                .collect::<Vec<_>>()
                .into_boxed_slice()
        });
        Self { faces }
    }

    pub(crate) fn face(&self, dir: Direction) -> &[FaceSection] {
        let index = match dir {
            Direction::North => 0,
            Direction::South => 1,
            Direction::West => 2,
            Direction::East => 3,
            Direction::Down | Direction::Up => unreachable!("border faces are horizontal"),
        };
        &self.faces[index]
    }

    /// Serialises these faces for external worldgen jobs.
    pub fn write(&self, out: &mut Vec<u8>) {
        for face in &self.faces {
            for section in face {
                match section {
                    FaceSection::Uniform(level) => {
                        out.put_u8(0);
                        out.put_u8(*level);
                    }
                    FaceSection::Mixed { sky, occluders } => {
                        out.put_u8(1);
                        out.extend_from_slice(&sky[..]);
                        out.put_u16(occluders.len() as u16);
                        for &(idx, state) in occluders {
                            out.put_u8(idx);
                            out.put_u16(state.0);
                        }
                    }
                }
            }
        }
    }

    /// Decodes bytes written by [`Self::write`] at `height`.
    pub fn read(height: Height, input: &mut &[u8]) -> Option<Self> {
        let sections = height.light_sections();
        let mut faces: [Option<Box<[FaceSection]>>; 4] = [None, None, None, None];
        for face_slot in &mut faces {
            let mut list = Vec::with_capacity(sections);
            for _ in 0..sections {
                let tag = input.try_get_u8().ok()?;
                match tag {
                    0 => {
                        let level = input.try_get_u8().ok()?;
                        if level > 15 {
                            return None;
                        }
                        list.push(FaceSection::Uniform(level));
                    }
                    1 => {
                        let mut sky = Box::new([0u8; 128]);
                        input.try_copy_to_slice(&mut sky[..]).ok()?;
                        let count = usize::from(input.try_get_u16().ok()?);
                        if count > 256 {
                            return None;
                        }
                        let mut occluders = Vec::with_capacity(count);
                        let mut prev: Option<u8> = None;
                        for _ in 0..count {
                            let idx = input.try_get_u8().ok()?;
                            if prev.is_some_and(|p| idx <= p) {
                                return None;
                            }
                            prev = Some(idx);
                            let raw = input.try_get_u16().ok()?;
                            if u32::from(raw) >= BLOCK_STATE_COUNT {
                                return None;
                            }
                            occluders.push((idx, BlockState(raw)));
                        }
                        list.push(FaceSection::Mixed {
                            sky,
                            occluders: occluders.into_boxed_slice(),
                        });
                    }
                    _ => return None,
                }
            }
            *face_slot = Some(list.into_boxed_slice());
        }
        Some(Self {
            faces: faces.map(Option::unwrap),
        })
    }
}
