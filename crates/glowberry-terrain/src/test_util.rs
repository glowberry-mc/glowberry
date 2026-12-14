//! Reading vanilla's reference dumps for parity tests.

use std::path::PathBuf;

/// The directory `tools/worldgen-harness` wrote, if `GLOWBERRY_WORLDGEN_REF` names one.
pub fn reference_dir() -> Option<PathBuf> {
    std::env::var_os("GLOWBERRY_WORLDGEN_REF").map(PathBuf::from)
}

/// One of the reference files, or `None` (and a note) when there are no dumps.
pub fn reference(name: &str) -> Option<String> {
    let Some(dir) = reference_dir() else {
        eprintln!("GLOWBERRY_WORLDGEN_REF unset: {name} not checked");
        return None;
    };
    Some(std::fs::read_to_string(dir.join(name)).unwrap())
}

/// A chunk vanilla generated, from `chunks.txt` and its file.
pub struct ReferenceChunk {
    pub seed: i64,
    pub x: i32,
    pub z: i32,
    pub tag: String,
    values: Vec<u16>,
    /// Biome names in the order the file numbers them.
    pub biome_names: std::rc::Rc<Vec<String>>,
    /// The dimension's lowest block and its height.
    min_y: i32,
    height: usize,
}

impl ReferenceChunk {
    /// Every overworld reference chunk, or none when there are no dumps.
    pub fn all() -> Vec<Self> {
        Self::read("", -64, 384)
    }

    /// The Nether's, from the harness's `nether` mode.
    pub fn nether() -> Vec<Self> {
        Self::read("nether", 0, 256)
    }

    pub fn end() -> Vec<Self> {
        Self::read("end", 0, 256)
    }

    /// The End dump appends the zoomed biome of every block.
    pub fn block_biome(&self, section: usize, index: usize) -> &str {
        let offset = self.height * (4 + 512) + 256;
        &self.biome_names[usize::from(self.values[offset + section * 4096 + index])]
    }

    fn read(folder: &str, min_y: i32, height: usize) -> Vec<Self> {
        let Some(dir) = reference_dir().map(|dir| dir.join(folder)) else {
            eprintln!("GLOWBERRY_WORLDGEN_REF unset: no reference chunks");
            return Vec::new();
        };
        let names = std::rc::Rc::new(
            std::fs::read_to_string(dir.join("biomes.txt"))
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        );
        let only = std::env::var("GLOWBERRY_REF_ONLY").ok();
        std::fs::read_to_string(dir.join("chunks.txt"))
            .unwrap()
            .lines()
            .filter(|line| only.as_ref().is_none_or(|o| line.contains(o.as_str())))
            .map(|line| {
                let w: Vec<&str> = line.split(' ').collect();
                let bytes = std::fs::read(dir.join(w[6])).unwrap();
                Self {
                    seed: w[1].parse().unwrap(),
                    x: w[2].parse().unwrap(),
                    z: w[3].parse().unwrap(),
                    tag: w[4].to_owned(),
                    values: bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_be_bytes(*b))
                        .collect(),
                    biome_names: names.clone(),
                    min_y,
                    height,
                }
            })
            .collect()
    }

    /// The biome name of a quart cell, `qy` counted from the bottom.
    pub fn biome(&self, qx: usize, qy: usize, qz: usize) -> &str {
        &self.biome_names[usize::from(self.values[(qy * 4 + qz) * 4 + qx])]
    }

    /// The block state after terrain filling, before the surface.
    pub fn filled(&self, x: usize, y: i32, z: usize) -> u16 {
        self.values[self.height * 4 + ((y - self.min_y) as usize * 16 + z) * 16 + x]
    }

    /// The block state after the surface (material) rules.
    pub fn surface(&self, x: usize, y: i32, z: usize) -> u16 {
        let blocks = self.height * 256;
        self.values[self.height * 4 + blocks + 256 + ((y - self.min_y) as usize * 16 + z) * 16 + x]
    }
}
