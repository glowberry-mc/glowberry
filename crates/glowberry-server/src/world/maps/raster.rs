//! A scan visits one stripe in sixteen. A stripe that changes continues
//! east until it reaches unchanged terrain. The row just north of the
//! visible area contributes to hill shading but never changes a pixel.

use super::{
    super::{
        chunk::{Chunk, ChunkPos},
        chunks::Chunks,
    },
    MapFile,
};
use glowberry_protocol::packets::block::BlockPos;

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub min: [u8; 2],
    pub max: [u8; 2],
}
impl Bounds {
    pub const FULL: Self = Self {
        min: [0; 2],
        max: [127; 2],
    };
    pub fn include(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].min(other.min[i])),
            max: std::array::from_fn(|i| self.max[i].max(other.max[i])),
        }
    }
}

struct Sample {
    colour: u8,
    height: f64,
    depth: i32,
}

impl Sample {
    fn pixel(&self, previous: f64, size: i32, odd: bool) -> u8 {
        let shade = if self.colour == 12 {
            let water = f64::from(self.depth) * 0.1 + if odd { 0.2 } else { 0. };
            if water < 0.5 {
                2
            } else if water > 0.9 {
                0
            } else {
                1
            }
        } else {
            let slope =
                (self.height - previous) * 4.0 / f64::from(size + 4) + if odd { 0.2 } else { -0.2 };
            if slope > 0.6 {
                2
            } else if slope < -0.6 {
                0
            } else {
                1
            }
        };
        self.colour * 4 + shade
    }
}

fn surface(chunk: &Chunk, x: usize, z: usize) -> (u8, i32, i32) {
    let mut y = chunk.height(0, x, z) - 1;
    if y <= chunk.min_y() {
        return (11, chunk.min_y(), 0);
    }
    loop {
        let state = chunk.block(x, y, z);
        let colour = state.map_colour();
        if colour != 0 || y == chunk.min_y() {
            let mut bottom = y;
            if !state.data().fluid.is_empty() {
                while bottom > chunk.min_y() && !chunk.block(x, bottom, z).data().fluid.is_empty() {
                    bottom -= 1;
                }
            }
            return (colour, y, y - bottom);
        }
        y -= 1;
    }
}

// Scale grids align with chunk edges. Resolve a chunk once per pixel,
// counting colours in encounter order so ties keep the first column.
fn sample(chunks: &Chunks, x: i32, z: i32, size: i32, ceiling: bool) -> Option<Sample> {
    let chunk = chunks.get(&ChunkPos {
        x: x >> 4,
        z: z >> 4,
    })?;
    if ceiling {
        // Fitted to the two ceiling colours in the Nether recording.
        // Only the low 21 bits matter. See tools/map-probe.
        let n = x.wrapping_add(z.wrapping_mul(231_871));
        let bits = n.wrapping_mul(n.wrapping_mul(1_926_993).wrapping_add(11));
        return Some(Sample {
            colour: if bits & (1 << 20) == 0 { 10 } else { 11 },
            height: 100.0,
            depth: 0,
        });
    }
    let mut counts = [0_u16; 64];
    let mut order = [0_u8; 64];
    let mut used = 0;
    let mut height = 0;
    let mut depth = 0;
    for dx in 0..size {
        for dz in 0..size {
            let (colour, y, water) =
                surface(chunk, ((x + dx) & 15) as usize, ((z + dz) & 15) as usize);
            height += y;
            depth += water;
            let count = &mut counts[usize::from(colour)];
            if *count == 0 {
                order[used] = colour;
                used += 1;
            }
            *count += 1;
        }
    }
    let colour = *order[..used]
        .iter()
        .rev()
        .max_by_key(|&&c| counts[usize::from(c)])?;
    Some(Sample {
        colour,
        height: f64::from(height) / f64::from(size * size),
        depth: depth / (size * size),
    })
}

impl MapFile {
    pub(super) fn scan(
        &mut self,
        chunks: &Chunks,
        [px, _, pz]: [f64; 3],
        phase: u8,
    ) -> (Option<Bounds>, Option<BlockPos>) {
        let map = &self.header;
        let ceiling = map.dimension.as_ref() == "minecraft:the_nether";
        let size = 1 << map.scale;
        let radius = if ceiling { 64 } else { 128 } / size;
        let axis = |pos: f64, origin: i32| {
            ((pos - f64::from(origin)).floor() as i32 / size).saturating_add(64)
        };
        let cx = axis(px, map.x);
        let cz = axis(pz, map.z);
        if !(-radius..128 + radius).contains(&cx) || !(-radius..128 + radius).contains(&cz) {
            return (None, None);
        }
        let mut scanned = 0_u128;
        let mut bounds: Option<Bounds> = None;
        let mut carry = false;
        for x in (cx - radius + 1).max(0)..(cx + radius).min(128) {
            if !carry && x & 15 != i32::from(phase & 15) {
                continue;
            }
            scanned |= 1_u128 << x;
            carry = false;
            let mut previous = 0.;
            for z in (cz - radius - 1).max(-1)..(cz + radius).min(128) {
                let wx = map.x.wrapping_add((x - 64) * size);
                let wz = map.z.wrapping_add((z - 64) * size);
                let Some(value) = sample(chunks, wx, wz, size, ceiling) else {
                    continue;
                };
                let odd = (x + z) & 1 != 0;
                let pixel = value.pixel(previous, size, odd);
                previous = value.height;
                let distance = (x - cx).pow(2) + (z - cz).pow(2);
                if z < 0 || distance >= radius * radius || (!odd && distance > (radius - 2).pow(2))
                {
                    continue;
                }
                let dest = &mut self.pixels[(z * 128 + x) as usize];
                if *dest != pixel {
                    *dest = pixel;
                    carry = true;
                    let point = [x as u8, z as u8];
                    let change = Bounds {
                        min: point,
                        max: point,
                    };
                    bounds = Some(bounds.map_or(change, |b| b.include(change)));
                }
            }
        }
        // Recheck only banners under this tick's stripes, without walking
        // the marker list at every pixel. Unloaded chunks cannot invalidate a mark.
        let stale = self
            .extra
            .list("banners")
            .unwrap_or_default()
            .iter()
            .find_map(|tag| {
                let marker = tag.as_compound()?;
                let &[x, y, z] = marker.int_array("pos")? else {
                    return None;
                };
                let column = x.checked_sub(map.x)?.div_euclid(size).checked_add(64)?;
                let row = z.checked_sub(map.z)?.div_euclid(size).checked_add(64)?;
                if !(0..128).contains(&column)
                    || scanned & (1_u128 << column) == 0
                    || !(cz - radius - 1..cz + radius).contains(&row)
                {
                    return None;
                }
                let pos = BlockPos::new(x, y, z);
                let chunk = chunks.get(&ChunkPos::of_block(pos))?;
                if !(chunk.min_y()..chunk.max_y()).contains(&y) {
                    return Some(pos);
                }
                let name = chunk
                    .block((x & 15) as usize, y, (z & 15) as usize)
                    .block()
                    .name();
                (banner_colour(name) != marker.str("color")).then_some(pos)
            });
        (bounds, stale)
    }
}

pub(super) fn banner_colour(name: &str) -> Option<&str> {
    let name = name.strip_prefix("minecraft:")?;
    name.strip_suffix("_wall_banner")
        .or_else(|| name.strip_suffix("_banner"))
}

impl MapFile {
    /// Exploration maps sample the generator at sea level without loading
    /// any of the mapped chunks. One bit per pixel suffices for the coast.
    pub(in crate::world) fn outline(&mut self, generator: &glowberry_terrain::Generator) {
        use glowberry_data::tags::worldgen_biome::WATER_ON_MAP_OUTLINES;
        let map = &self.header;
        let step = 1 << map.scale;
        let mut water = [0_u128; 128];
        let mut last = None;
        for (row, mask) in water.iter_mut().enumerate() {
            let z = map.z + (row as i32 - 64) * step;
            for col in 0..128 {
                let x = map.x + (col - 64) * step;
                let cell = generator.biome_cell(x, generator.sea_level(), z);
                if WATER_ON_MAP_OUTLINES
                    .contains(generator.biome_at_quart_with_previous(cell, &mut last))
                {
                    *mask |= 1 << col;
                }
            }
        }

        // The outer ring contributes to the coast but stays transparent.
        for z in 1..127 {
            let shift = (7. * (z as f64).sin()) as i32;
            for x in 1..127 {
                let wet = (water[z] >> x) & 1 != 0;
                let neighbours = water[z - 1..=z + 1]
                    .iter()
                    .map(|row| ((row >> (x - 1)) & 7).count_ones())
                    .sum::<u32>()
                    - u32::from(wet);
                self.pixels[z * 128 + x] = match (wet, neighbours) {
                    (false, 0) => 0,
                    (false, 1..=3) => 107,
                    (false, _) => 105,
                    (true, 0..=1) => 63,
                    (true, 2..=5) => 60,
                    (true, 6..=7) => 61,
                    (true, _) if z % 2 == 1 => 0,
                    (true, _) => {
                        [60, 61, 62, 61, 60][((x as i32 + shift) / 8).rem_euclid(5) as usize]
                    }
                };
            }
        }
    }
}
