//! Biome spawn lists, mob categories and spawn settings baked from vanilla data.

use crate::{
    EntityTypeId,
    bake::gameplay::spawning::{
        biome_data, dolphin_landmarks, light_data, spawn_targets, structure_data, variant_data,
    },
};

pub struct BiomeSpawns {
    pub probability: f32,
    pub entries: &'static [SpawnEntry],
}

#[repr(C)]
#[derive(Clone, Copy, glowberry_bake::Pod, glowberry_bake::Zeroable)]
pub struct SpawnEntry {
    pub entity: EntityTypeId,
    pub weight: u8,
    pub min: u8,
    pub max: u8,
    pub(crate) padding: u8,
}

pub fn patrol_start() -> i64 {
    i64::from(light_data().patrol_start)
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

/// Only species with a cost in the local biome contribute to spawn density.
#[repr(C)]
#[derive(Clone, Copy, glowberry_bake::Pod, glowberry_bake::Zeroable)]
pub struct SpawnCost {
    pub charge: f64,
    pub budget: f64,
    pub(crate) entity: EntityTypeId,
    pub(crate) biome: u16,
    pub(crate) padding: u32,
}

/// Avoid a biome lookup for species with no cost anywhere.
pub fn cost(entity: EntityTypeId, biome: impl FnOnce() -> u16) -> Option<&'static SpawnCost> {
    let mut costs = biome_data()
        .costs
        .iter()
        .filter(|cost| cost.entity == entity);
    let first = costs.next()?;
    let biome = biome();
    std::iter::once(first)
        .chain(costs)
        .find(|cost| cost.biome == biome)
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
    &biome_data().natural[usize::from(biome)].1[category as usize]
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

pub fn surface_slime_chance(day_time: i64) -> f32 {
    let phases = &light_data().surface_slime;
    phases[day_time.div_euclid(24_000).rem_euclid(phases.len() as i64) as usize]
}

/// The structures a fed dolphin leads the way to.
pub fn dolphin_located() -> &'static [&'static str] {
    dolphin_landmarks()
}

pub fn overworld_spawn_targets() -> &'static [[Option<[f32; 2]>; 6]] {
    spawn_targets()
}

pub struct VariantRule {
    pub id: u8,
    pub priority: i32,
    pub biome: VariantBiome,
}

/// Where a variant's rule applies.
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
