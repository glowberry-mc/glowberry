use std::{fs::File, path::Path};

use super::Square;
use crate::Result;

const MISSING: [u8; 3] = [72, 72, 72];

type Pixel = [u8; 3];

struct Layer {
    y: Option<i32>,
    pixels: [Vec<Pixel>; 3],
}

pub struct Maps {
    side: usize,
    square: Square,
    layers: Vec<Layer>,
}

impl Maps {
    pub fn new(square: Square, slices: &[i32]) -> Self {
        let side = (2 * square.radius as usize + 1) * 16;
        let layers = std::iter::once(None)
            .chain(slices.iter().copied().map(Some))
            .map(|y| Layer {
                y,
                pixels: std::array::from_fn(|_| vec![MISSING; side * side]),
            })
            .collect();
        Self {
            side,
            square,
            layers,
        }
    }

    pub fn paint_chunk(
        &mut self,
        x: i32,
        z: i32,
        mut pixel: impl FnMut(Option<i32>, usize) -> (Pixel, Pixel, u16),
    ) {
        let [min_x, min_z, ..] = self.square.bounds();
        let base = (z - min_z) as usize * 16 * self.side + (x - min_x) as usize * 16;
        for layer in &mut self.layers {
            let [left, right, diff] = &mut layer.pixels;
            for col in 0..256 {
                let index = base + (col / 16) * self.side + col % 16;
                let (a, b, count) = pixel(layer.y, col);
                left[index] = a;
                right[index] = b;
                diff[index] = diff_colour(count);
            }
        }
    }

    pub fn write(self, out: &Path) -> Result<()> {
        for layer in self.layers {
            let name = layer
                .y
                .map_or_else(|| "surface".to_owned(), |y| format!("y{y}"));
            for (side, pixels) in ["vanilla", "glowberry", "diff"]
                .into_iter()
                .zip(layer.pixels)
            {
                let file = File::create(out.join(format!("{name}-{side}.png")))?;
                let mut png = png::Encoder::new(file, self.side as u32, self.side as u32);
                png.set_color(png::ColorType::Rgb);
                png.set_depth(png::BitDepth::Eight);
                let mut writer = png.write_header()?;
                writer.write_image_data(pixels.as_flattened())?;
                writer.finish()?;
            }
        }
        Ok(())
    }
}

fn diff_colour(count: u16) -> Pixel {
    if count == 0 {
        return [0, 0, 0];
    }
    let step = count.ilog2() as u8;
    [95 + step * 20, 20 + step * 23, step * 20]
}

pub fn colour(name: &str) -> Pixel {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    match name {
        "air" | "cave_air" | "void_air" => [22, 23, 27],
        "water" => [47, 98, 182],
        "lava" => [241, 96, 11],
        "grass_block" | "short_grass" | "tall_grass" => [106, 155, 62],
        "sand" | "sandstone" => [218, 205, 158],
        "dirt" | "coarse_dirt" => [116, 84, 56],
        "stone" | "gravel" => [126, 127, 126],
        "deepslate" => [69, 67, 71],
        "snow" | "snow_block" => [237, 245, 250],
        "ice" | "packed_ice" | "blue_ice" => [151, 192, 224],
        "kelp" | "kelp_plant" | "seagrass" | "tall_seagrass" => [65, 103, 48],
        _ if name.ends_with("_leaves") => [46, 111, 53],
        _ if name.ends_with("_log") || name.ends_with("_wood") => [114, 94, 63],
        _ => {
            // FNV-1a gives the same fallback colours across runs.
            let hash = name.bytes().fold(2_166_136_261u32, |hash, byte| {
                (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
            });
            let [r, g, b, _] = hash.to_le_bytes();
            [56 + r % 176, 56 + g % 176, 56 + b % 176]
        }
    }
}
