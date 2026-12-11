//! An in-memory world like the reference harness's, for the light tests.

#![allow(dead_code)]

use std::collections::HashMap;

use glowberry_data::BlockState;
use glowberry_light::{ChunkForLighting, ChunkLight, Height, LightWorld, Relighter};

pub struct TestChunk {
    pub sections: Vec<Vec<BlockState>>,
    /// Non-air blocks per section.
    pub counts: Vec<u16>,
    pub light: ChunkLight,
}

impl ChunkForLighting for TestChunk {
    fn block(&self, x: usize, y: i32, z: usize) -> BlockState {
        let section = &self.sections[((y - self.light.height().min_y) >> 4) as usize];
        section[(((y & 15) as usize) << 8) | (z << 4) | x]
    }

    fn is_section_empty(&self, section: usize) -> bool {
        self.counts[section] == 0
    }

    fn may_emit_light(&self, section: usize) -> bool {
        self.sections[section]
            .iter()
            .any(|s| s.data().light_emission > 0)
    }

    fn light(&self) -> &ChunkLight {
        &self.light
    }

    fn light_mut(&mut self) -> &mut ChunkLight {
        &mut self.light
    }
}

/// Chunk positions hash with one multiply, as the server's map does.
#[derive(Default)]
pub struct PosHasher(u64);

impl std::hash::Hasher for PosHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u8(b));
    }
    fn write_u8(&mut self, b: u8) {
        self.write_u64(u64::from(b));
    }
    fn write_i32(&mut self, v: i32) {
        self.write_u64(v as u32 as u64);
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

#[derive(Default)]
pub struct Chunks(pub HashMap<(i32, i32), TestChunk, std::hash::BuildHasherDefault<PosHasher>>);

impl LightWorld for Chunks {
    type Chunk = TestChunk;

    fn chunk(&self, x: i32, z: i32) -> Option<&TestChunk> {
        self.0.get(&(x, z))
    }

    fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut TestChunk> {
        self.0.get_mut(&(x, z))
    }
}

/// The reference harness's in-memory world.
pub struct World {
    pub height: Height,
    pub chunks: Chunks,
    pub order: Vec<(i32, i32)>,
    pub engine: Relighter,
}

impl World {
    pub fn new(min_y: i32, height: i32) -> Self {
        let height = Height::new(min_y, (height / 16) as usize);
        Self {
            height,
            chunks: Chunks::default(),
            order: Vec::new(),
            engine: Relighter::new(height),
        }
    }

    pub fn chunk(&mut self, x: i32, z: i32) {
        let chunk = TestChunk {
            sections: vec![vec![BlockState::AIR; 4096]; self.height.sections],
            counts: vec![0; self.height.sections],
            light: ChunkLight::new(self.height),
        };
        self.chunks.0.insert((x, z), chunk);
        self.order.push((x, z));
    }

    pub fn chunks(&mut self, x: std::ops::RangeInclusive<i32>, z: std::ops::RangeInclusive<i32>) {
        for cx in x {
            for cz in z.clone() {
                self.chunk(cx, cz);
            }
        }
    }

    pub fn set_raw(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        let min_y = self.height.min_y;
        let chunk = self.chunks.0.get_mut(&(x >> 4, z >> 4)).expect("loaded");
        let index = (((y & 15) as usize) << 8) | (((z & 15) as usize) << 4) | (x & 15) as usize;
        let section = ((y - min_y) >> 4) as usize;
        let old = std::mem::replace(&mut chunk.sections[section][index], state);
        chunk.counts[section] = chunk.counts[section] + u16::from(!state.data().is_air())
            - u16::from(!old.data().is_air());
    }

    pub fn fill(&mut self, from: [i32; 3], to: [i32; 3], state: BlockState) {
        for y in from[1]..=to[1] {
            for z in from[2]..=to[2] {
                for x in from[0]..=to[0] {
                    self.set_raw(x, y, z, state);
                }
            }
        }
    }

    /// Lights every chunk together, as the harness does.
    pub fn light_all(&mut self) {
        for &(x, z) in &self.order {
            self.engine.chunk_loaded(x, z);
        }
        self.engine.drain(&mut self.chunks);
    }

    pub fn edit(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        self.set_raw(x, y, z, state);
        self.engine.block_changed(x, y, z);
    }

    pub fn edit_fill(&mut self, from: [i32; 3], to: [i32; 3], state: BlockState) {
        for y in from[1]..=to[1] {
            for z in from[2]..=to[2] {
                for x in from[0]..=to[0] {
                    self.edit(x, y, z, state);
                }
            }
        }
    }

    pub fn run(&mut self) {
        self.engine.drain(&mut self.chunks);
    }

    pub fn level(&self, x: i32, y: i32, z: i32) -> (u8, u8) {
        let chunk = &self.chunks.0[&(x >> 4, z >> 4)];
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        (
            chunk
                .light
                .level(glowberry_light::Channel::Block, lx, y, lz),
            chunk.light.level(glowberry_light::Channel::Sky, lx, y, lz),
        )
    }
}

pub fn state(s: &str) -> BlockState {
    s.parse().unwrap_or_else(|e| panic!("{s}: {e:?}"))
}
