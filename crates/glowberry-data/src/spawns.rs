//! Biome spawn lists, mob categories and spawn settings baked from vanilla data.

use crate::{
    EntityTypeId,
    bake::gameplay::spawning::{
        biome_data, light_data, spawn_targets, structure_data, variant_data,
    },
};

pub struct BiomeSpawns {
    pub probability: f32,
    pub entries: &'static [SpawnEntry],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, glowberry_bake::Pod, glowberry_bake::Zeroable)]
pub struct SpawnEntry {
    pub entity: EntityTypeId,
    pub weight: u8,
    pub min: u8,
    pub max: u8,
    pub(crate) padding: u8,
}

pub fn max_creature_probability() -> f32 {
    biome_data().max_probability
}

pub fn creatures(biome: u16) -> BiomeSpawns {
    let (probability, lists) = &biome_data().natural[usize::from(biome)];
    BiomeSpawns {
        probability: *probability,
        entries: lists[Category::Creature as usize].entries,
    }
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

#[derive(Debug)]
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
    &biome_data().natural[usize::from(biome)].1[category as usize]
}

#[derive(Debug)]
pub enum SpawnBounds {
    Piece,
    Full { padding: i32 },
}

#[derive(Debug)]
pub struct StructureSpawns {
    pub id: &'static str,
    pub bounds: SpawnBounds,
    pub list: SpawnList,
}

pub fn structure_overrides(category: Category) -> &'static [StructureSpawns] {
    structure_data()[category as usize]
}

/// The block light limit, then the range the light level a monster needs is
/// drawn from, of a dimension.
pub fn monster_light() -> [[u8; 3]; 3] {
    light_data().monster
}

pub fn overworld_sky_light() -> &'static [(i64, f32)] {
    light_data().sky
}

pub fn overworld_spawn_targets() -> &'static [[Option<[f32; 2]>; 6]] {
    spawn_targets()
}

#[derive(Debug)]
pub struct VariantRule {
    pub id: u8,
    pub priority: i32,
    pub biome: VariantBiome,
}

/// Where a variant's rule applies.
#[derive(Debug)]
pub enum VariantBiome {
    Any,
    Tag(crate::TagKey),
    /// One biome, by its id in the registry.
    One(u16),
}

pub fn variants(registry: &str) -> &'static [VariantRule] {
    variant_data()
        .iter()
        .find(|&&(name, _)| name == registry)
        .map_or(&[], |&(_, rules)| rules)
}

impl VariantRule {
    pub fn matches(&self, biome: u16) -> bool {
        match self.biome {
            VariantBiome::Any => true,
            VariantBiome::Tag(tag) => tag.contains(biome),
            VariantBiome::One(one) => one == biome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SyncedRegistry;

    #[test]
    fn winter_packs_match_vanilla() {
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let mut actual = biomes
            .entries
            .iter()
            .enumerate()
            .filter_map(|(biome, name)| {
                let list = natural(biome as u16, Category::Monster);
                let frostbite = list
                    .entries
                    .iter()
                    .find(|entry| entry.entity.name() == "minecraft:frostbite")?;
                let stray = list
                    .entries
                    .iter()
                    .find(|entry| entry.entity.name() == "minecraft:stray")
                    .unwrap();
                for entry in [frostbite, stray] {
                    assert_eq!([entry.min, entry.max], [4, 4]);
                }
                Some((
                    name.strip_prefix("minecraft:").unwrap(),
                    frostbite.weight,
                    stray.weight,
                ))
            })
            .collect::<Vec<_>>();
        actual.sort_unstable();
        assert_eq!(
            actual,
            [
                ("deep_frozen_ocean", 25, 95),
                ("frozen_ocean", 25, 95),
                ("frozen_peaks", 25, 95),
                ("frozen_river", 25, 95),
                ("ice_caves", 50, 10),
                ("ice_spikes", 25, 80),
                ("jagged_peaks", 10, 95),
                ("snowy_plains", 10, 80),
                ("snowy_slopes", 10, 95),
            ]
        );
    }

    #[test]
    fn vanilla_farm_animals_take_their_appearance_from_the_spawn_biome() {
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        for name in ["pig_variant", "cow_variant", "chicken_variant"] {
            let registry = format!("minecraft:{name}");
            let variants = SyncedRegistry::get(&registry).unwrap();
            for (biome, expected) in [
                ("minecraft:ice_caves", "minecraft:cold"),
                ("minecraft:snowy_plains", "minecraft:cold"),
                ("minecraft:plains", "minecraft:temperate"),
                ("minecraft:desert", "minecraft:warm"),
            ] {
                let biome = biomes.id_of(biome).unwrap() as u16;
                let rule = super::variants(&registry)
                    .iter()
                    .filter(|rule| rule.matches(biome))
                    .max_by_key(|rule| rule.priority)
                    .unwrap();
                assert_eq!(variants.entries[usize::from(rule.id)], expected);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn baked_spawning_matches_compiled() {
    use crate::{
        BIOME_CLIMATES, CREATURE_SPAWNS, END_MONSTER_LIGHT, MAX_CREATURE_PROBABILITY,
        NATURAL_SPAWNS, NETHER_MONSTER_LIGHT, OVERWORLD_MONSTER_LIGHT, OVERWORLD_SKY_LIGHT,
        OVERWORLD_SPAWN_TARGETS, SPAWN_VARIANTS, STRUCTURE_SPAWNS,
    };

    assert_eq!(max_creature_probability(), MAX_CREATURE_PROBABILITY);
    let data = biome_data();
    assert_eq!(data.climates.len(), BIOME_CLIMATES.len());
    assert_eq!(data.natural.len(), NATURAL_SPAWNS.len());
    for (i, old) in BIOME_CLIMATES.iter().enumerate() {
        let climate = crate::BiomeClimate::get(i as u16).unwrap();
        assert_eq!(format!("{climate:?}"), format!("{old:?}"), "climate {i}");
        let creature = creatures(i as u16);
        assert_eq!(creature.probability, CREATURE_SPAWNS[i].probability);
        assert_eq!(
            format!("{:?}", creature.entries),
            format!("{:?}", CREATURE_SPAWNS[i].entries)
        );
        assert_eq!(
            format!("{:?}", data.natural[i].1),
            format!("{:?}", NATURAL_SPAWNS[i])
        );
    }

    for category in Category::ALL {
        assert_eq!(
            format!("{:?}", structure_overrides(category)),
            format!("{:?}", STRUCTURE_SPAWNS[category as usize])
        );
    }
    assert_eq!(
        format!("{:?}", variant_data()),
        format!("{SPAWN_VARIANTS:?}")
    );
    assert_eq!(
        monster_light(),
        [
            OVERWORLD_MONSTER_LIGHT,
            NETHER_MONSTER_LIGHT,
            END_MONSTER_LIGHT,
        ]
        .map(|(limit, min, max)| [limit, min, max])
    );
    assert_eq!(overworld_sky_light(), OVERWORLD_SKY_LIGHT);
    assert_eq!(overworld_spawn_targets(), OVERWORLD_SPAWN_TARGETS);
}
