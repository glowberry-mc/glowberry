//! Passive animal groups described by the baked biome data.

use crate::EntityTypeId;

pub struct BiomeSpawns {
    pub probability: f32,
    pub entries: &'static [SpawnEntry],
}

pub struct SpawnEntry {
    pub entity: EntityTypeId,
    pub weight: u8,
    pub min: u8,
    pub max: u8,
}

pub const MAX_CREATURE_PROBABILITY: f32 = crate::MAX_CREATURE_PROBABILITY;

pub fn creatures(biome: u16) -> &'static BiomeSpawns {
    &crate::CREATURE_SPAWNS[usize::from(biome)]
}

pub struct VariantRule {
    pub id: u8,
    pub priority: i32,
    pub biome: Option<&'static str>,
}

pub fn variants(registry: &str) -> &'static [VariantRule] {
    crate::SPAWN_VARIANTS
        .iter()
        .find(|&&(name, _)| name == registry)
        .map_or(&[], |&(_, rules)| rules)
}

impl VariantRule {
    pub fn matches(&self, biome: u16) -> bool {
        let registry = "minecraft:worldgen/biome";
        match self.biome {
            None => true,
            Some(name) => match name.strip_prefix('#') {
                Some(tag) => crate::tag(registry, tag)
                    .is_some_and(|ids| ids.binary_search(&u32::from(biome)).is_ok()),
                None => {
                    crate::SyncedRegistry::get(registry).and_then(|r| r.id_of(name))
                        == Some(u32::from(biome))
                }
            },
        }
    }
}
