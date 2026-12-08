//! Biome spawn lists, mob categories and spawn settings baked from vanilla data.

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

/// Spawn order and limits observed by the vanilla mob probe. Miscellaneous
/// entities have no cap and never take part in natural spawning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Monster,
    Creature,
    Ambient,
    Axolotls,
    UndergroundWaterCreature,
    WaterCreature,
    WaterAmbient,
}

impl Category {
    pub const ALL: [Self; 7] = [
        Self::Monster,
        Self::Creature,
        Self::Ambient,
        Self::Axolotls,
        Self::UndergroundWaterCreature,
        Self::WaterCreature,
        Self::WaterAmbient,
    ];

    pub const fn cap(self) -> u32 {
        [70, 10, 15, 5, 5, 5, 20][self as usize]
    }
}

pub type Counts = [u32; Category::ALL.len()];

pub fn category(entity: EntityTypeId) -> Option<Category> {
    crate::ENTITY_SPAWN_CATEGORIES
        .get(usize::from(entity.0))
        .copied()
        .flatten()
}

pub struct SpawnList {
    pub weight: u32,
    pub entries: &'static [SpawnEntry],
}

impl SpawnList {
    pub fn pick(&self, mut ticket: u32) -> Option<&'static SpawnEntry> {
        self.entries.iter().find(|entry| {
            let weight = u32::from(entry.weight);
            if ticket < weight {
                true
            } else {
                ticket -= weight;
                false
            }
        })
    }
}

pub fn natural(biome: u16, category: Category) -> &'static SpawnList {
    &crate::NATURAL_SPAWNS[usize::from(biome)][category as usize]
}

pub enum SpawnBounds {
    Piece,
    Full { padding: i32 },
}

pub struct StructureSpawns {
    pub id: &'static str,
    pub bounds: SpawnBounds,
    pub list: SpawnList,
}

pub fn structure_overrides(category: Category) -> &'static [StructureSpawns] {
    crate::STRUCTURE_SPAWNS[category as usize]
}

/// The block light limit, then the range the light level a monster needs is
/// drawn from, of a dimension.
pub const OVERWORLD_MONSTER_LIGHT: (u8, u8, u8) = crate::OVERWORLD_MONSTER_LIGHT;
pub const NETHER_MONSTER_LIGHT: (u8, u8, u8) = crate::NETHER_MONSTER_LIGHT;
pub const OVERWORLD_SKY_LIGHT: &[(i64, f32)] = crate::OVERWORLD_SKY_LIGHT;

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
