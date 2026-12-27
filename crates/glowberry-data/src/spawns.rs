//! Biome spawn lists, mob categories and spawn settings baked from vanilla data.

pub use crate::bake::gameplay::spawning::{EnvironmentMatches, environment_colour};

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

pub fn sky_light_factor() -> &'static [(i64, f32)] {
    crate::bake::gameplay::spawning::visual_track(false)
}

pub fn star_brightness() -> &'static [(i64, f32)] {
    crate::bake::gameplay::spawning::visual_track(true)
}

fn lunar_day(day_time: i64) -> usize {
    day_time.div_euclid(24_000).rem_euclid(8) as usize
}

pub const MOON_PHASES: [&str; 8] = [
    "full_moon",
    "new_moon",
    "first_quarter",
    "third_quarter",
    "waning_crescent",
    "waning_gibbous",
    "waxing_crescent",
    "waxing_gibbous",
];

pub fn moon_phase(day_time: i64) -> &'static str {
    MOON_PHASES[usize::from(light_data().phases[lunar_day(day_time)])]
}

pub fn surface_slime_chance(day_time: i64) -> f32 {
    light_data().surface_slime[lunar_day(day_time)]
}

/// The structures a fed dolphin leads the way to.
pub fn dolphin_located() -> &'static [&'static str] {
    dolphin_landmarks()
}

pub fn overworld_spawn_targets() -> &'static [[Option<[f32; 2]>; 6]] {
    spawn_targets()
}

pub struct VariantRule {
    pub(crate) id: u8,
    pub(crate) priority: i32,
    pub(crate) place: VariantPlace,
}

/// Where a variant's rule applies.
pub(crate) enum VariantPlace {
    Any,
    Nowhere,
    /// The biomes in a tag.
    Biomes(crate::TagKey),
    /// One biome, by its id in the registry.
    Biome(u16),
    /// Inside any of these structures.
    Structures(&'static [&'static str]),
    /// The least and the most moonlight, from 0 to 1.
    Moon([f32; 2]),
}

/// What there is to know about the spot an animal turns up at.
#[derive(Clone, Copy)]
pub struct Spot<'a> {
    pub biome: u16,
    pub moon: f32,
    /// Whether it is inside a structure, given the structure's id.
    pub inside: &'a dyn Fn(&str) -> bool,
}

impl Spot<'_> {
    /// Somewhere in the open under a new moon.
    pub fn of(biome: u16) -> Self {
        Self {
            biome,
            moon: 0.,
            inside: &|_| false,
        }
    }
}

/// Picks one of the variants that go before the others at a spot. Only a tie
/// takes a roll, which is given the number of variants in it.
pub fn pick_variant(registry: &str, spot: &Spot<'_>, roll: impl FnOnce(u32) -> u32) -> Option<u8> {
    let (_, rules) = variant_data().iter().find(|(name, _)| *name == registry)?;
    let fits = |rule: &&VariantRule| match rule.place {
        VariantPlace::Any => true,
        VariantPlace::Nowhere => false,
        VariantPlace::Biomes(tag) => tag.contains(spot.biome),
        VariantPlace::Biome(biome) => biome == spot.biome,
        VariantPlace::Structures(ids) => ids.iter().any(|id| (spot.inside)(id)),
        VariantPlace::Moon([least, most]) => (least..=most).contains(&spot.moon),
    };
    let best = rules.iter().filter(fits).map(|rule| rule.priority).max()?;
    let mut first = rules
        .iter()
        .filter(|rule| rule.priority == best && fits(rule));
    let index = match first.clone().count() {
        1 => 0,
        count => roll(count as u32) as usize,
    };
    first.nth(index).map(|rule| rule.id)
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
                let spot = Spot {
                    biome,
                    moon: 0.0,
                    inside: &|_| false,
                };
                let id = pick_variant(&registry, &spot, |_| panic!("a tie")).unwrap();
                assert_eq!(variants.entries[usize::from(id)], expected);
            }
        }
    }

    #[test]
    fn moonlight_adds_the_black_cat_at_the_lower_bound() {
        let registry = "minecraft:cat_variant";
        let cats = SyncedRegistry::get(registry).unwrap();
        for (moon, eligible) in [(0.899, false), (0.9, true), (1., true)] {
            let spot = Spot {
                moon,
                ..Spot::of(0)
            };
            let first = pick_variant(registry, &spot, |_| 0).unwrap();
            assert_eq!(
                cats.entries[usize::from(first)] == "minecraft:all_black",
                eligible
            );
        }
    }
}
