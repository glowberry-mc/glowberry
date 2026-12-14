//! The superflat generator.

use glowberry_data::{BlockId, BlockState, SyncedRegistry, block};
use glowberry_nbt::{Compound, Tag};

use super::chunk::{Chunk, MIN_Y};

#[derive(Clone, Debug, PartialEq)]
pub struct FlatGenerator {
    /// Layers from the bottom of the world up, one block each.
    layers: Vec<BlockState>,
    pub(super) biome: u16,
    pub(super) villages: bool,
}

fn biomes() -> &'static SyncedRegistry {
    SyncedRegistry::get("minecraft:worldgen/biome").expect("vanilla has biomes")
}

impl FlatGenerator {
    /// Bedrock, two dirt, grass, in plains: vanilla's "Classic Flat".
    pub fn classic() -> Self {
        let biome = biomes()
            .id_of("minecraft:plains")
            .expect("vanilla has plains") as u16;
        Self {
            layers: vec![block::BEDROCK, block::DIRT, block::DIRT, block::GRASS_BLOCK],
            biome,
            villages: true,
        }
    }

    /// Reads the `settings` of a `minecraft:flat` generator in
    /// `world_gen_settings.dat`.
    pub fn from_settings(settings: &Compound) -> Result<Self, String> {
        let biome_name = settings.str("biome").unwrap_or("minecraft:plains");
        let biome = biomes()
            .id_of(biome_name)
            .ok_or_else(|| format!("unknown biome {biome_name:?}"))? as u16;
        let mut layers = Vec::new();
        for layer in settings.list("layers").unwrap_or_default() {
            let layer = layer.as_compound().ok_or("a layer is not a compound")?;
            let name = layer.str("block").ok_or("a layer has no block")?;
            let block =
                BlockId::from_name(name).ok_or_else(|| format!("unknown block {name:?}"))?;
            let height = layer.int("height").unwrap_or(1).max(0) as usize;
            layers.extend(std::iter::repeat_n(block.default_state(), height));
        }
        // Vanilla drops whatever doesn't fit in the world.
        layers.truncate(super::chunk::HEIGHT as usize);
        let villages = settings.list("structure_overrides").is_none_or(|sets| {
            sets.iter()
                .any(|set| set.as_str() == Some("minecraft:villages"))
        });
        Ok(Self {
            layers,
            biome,
            villages,
        })
    }

    /// The `minecraft:flat` generator compound vanilla writes for these
    /// layers, with vanilla's defaults for everything Glowberry doesn't set.
    pub fn settings(&self) -> Compound {
        let mut layers: Vec<(BlockState, i32)> = Vec::new();
        for &state in &self.layers {
            match layers.last_mut() {
                Some((last, height)) if *last == state => *height += 1,
                _ => layers.push((state, 1)),
            }
        }
        let layers: Vec<Tag> = layers
            .into_iter()
            .map(|(state, height)| {
                Tag::compound(
                    Compound::new()
                        .with("block", state.block().name())
                        .with("height", height),
                )
            })
            .collect();
        let structures = vec![
            Tag::string("minecraft:strongholds"),
            Tag::string("minecraft:villages"),
        ];
        let settings = Compound::new()
            .with("features", false)
            .with("biome", biomes().entries[usize::from(self.biome)])
            .with("layers", layers)
            .with("structure_overrides", structures)
            .with("lakes", false);
        Compound::new()
            .with("settings", settings)
            .with("type", "minecraft:flat")
    }

    /// The y a player stands at on top of the layers.
    pub fn surface_y(&self) -> i32 {
        MIN_Y + self.layers.len() as i32
    }

    pub fn generate(&self) -> Chunk {
        let mut chunk = Chunk::empty();
        chunk.fill_biome(self.biome);
        for (i, &state) in self.layers.iter().enumerate() {
            for x in 0..16 {
                for z in 0..16 {
                    chunk.set_block(x, MIN_Y + i as i32, z, state);
                }
            }
        }
        chunk.prime_heightmaps([true; 4]);
        chunk
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vanilla 26.3's generator compound for a new `flat` world.
    #[test]
    fn classic_settings_match_vanilla() {
        let generator = FlatGenerator::classic().settings();
        assert_eq!(generator.str("type"), Some("minecraft:flat"));
        let settings = generator.compound("settings").unwrap();
        assert_eq!(settings.str("biome"), Some("minecraft:plains"));
        assert_eq!(settings.bool("features"), Some(false));
        assert_eq!(settings.bool("lakes"), Some(false));
        let layers: Vec<_> = settings
            .list("layers")
            .unwrap()
            .iter()
            .map(|l| {
                let l = l.as_compound().unwrap();
                (l.str("block").unwrap(), l.int("height").unwrap())
            })
            .collect();
        assert_eq!(
            layers,
            [
                ("minecraft:bedrock", 1),
                ("minecraft:dirt", 2),
                ("minecraft:grass_block", 1)
            ]
        );
        let structures: Vec<_> = settings
            .list("structure_overrides")
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        assert_eq!(structures, ["minecraft:strongholds", "minecraft:villages"]);
        assert_eq!(
            FlatGenerator::from_settings(settings),
            Ok(FlatGenerator::classic())
        );
    }
}
