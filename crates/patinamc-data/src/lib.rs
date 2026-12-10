//! Vanilla's static data, built from the reports and extractor output of
//! `cargo xtask datagen`. Tables live in static storage without heap allocation.

mod block_data;
pub mod loot;
mod mining;
pub mod packs;
mod properties;
pub mod recipe_book;
pub mod recipes;
mod resource_hash;
pub mod spawns;
#[cfg(test)]
mod tests;
pub mod villagers;

pub use block_data::{
    Aabb, BlockData, BlockEntityTypeId, BlockId, BlockStateData, EntityTypeId, EquipmentSlot,
    SoundEventId, SoundGroup, SoundGroupId, ToolBlocks, ToolData, ToolRule,
};
pub use mining::{
    MiningModifiers, destroy_progress_per_tick, destroy_progress_with_attributes, mining_time_ticks,
};
pub use properties::{ParseBlockStateError, Property, PropertyValue, property};

/// A block state's global id, as used in the global palette and on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct BlockState(pub u16);

impl BlockState {
    pub const AIR: Self = block::AIR;

    pub const fn id(self) -> u16 {
        self.0
    }
}

/// A block and the contiguous run of state ids it owns.
#[derive(Debug)]
pub struct BlockInfo {
    pub name: &'static str,
    pub first_state: u16,
    pub state_count: u16,
    pub default_state: u16,
}

/// A built-in registry such as `minecraft:block` or `minecraft:entity_type`.
#[derive(Debug)]
pub struct StaticRegistry {
    pub name: &'static str,
    /// Entry names, indexed by protocol id.
    pub entries: &'static [&'static str],
    /// The same entries sorted by name, for lookups.
    pub by_name: &'static [(&'static str, u32)],
}

impl StaticRegistry {
    pub fn get(name: &str) -> Option<&'static Self> {
        STATIC_REGISTRIES.iter().find(|r| r.name == name)
    }

    pub fn id_of(&self, entry: &str) -> Option<u32> {
        self.by_name
            .binary_search_by(|(name, _)| (*name).cmp(entry))
            .ok()
            .map(|i| self.by_name[i].1)
    }
}

/// A data-driven registry the client receives during configuration.
#[derive(Debug)]
pub struct SyncedRegistry {
    pub name: &'static str,
    /// Sorted entry names. An entry's network id is its index.
    pub entries: &'static [&'static str],
    /// Where each entry's network NBT sits in the shared blob.
    nbt: &'static [(u32, u32)],
}

impl SyncedRegistry {
    /// An entry's full contents as network NBT, for clients without the vanilla data pack.
    pub fn entry_nbt(&self, index: usize) -> &'static [u8] {
        let (start, len) = self.nbt[index];
        &REGISTRY_NBT[start as usize..(start + len) as usize]
    }

    pub fn get(name: &str) -> Option<&'static Self> {
        SYNCED_REGISTRIES.iter().find(|r| r.name == name)
    }

    pub fn id_of(&self, entry: &str) -> Option<u32> {
        self.entries.binary_search(&entry).ok().map(|i| i as u32)
    }
}

/// Every tag of one registry, already flattened to entry ids.
#[derive(Debug)]
pub struct RegistryTags {
    pub registry: &'static str,
    pub tags: &'static [Tag],
}

#[derive(Clone, Copy, Debug)]
pub struct BiomeClimate {
    pub temperature: f32,
    pub frozen: bool,
    pub precipitation: bool,
}

impl BiomeClimate {
    pub fn get(biome: u16) -> Option<Self> {
        BIOME_CLIMATES.get(usize::from(biome)).copied()
    }
}

#[derive(Debug)]
pub struct Tag {
    pub name: &'static str,
    pub ids: &'static [u32],
}

pub mod enchantments;
pub mod food;

include!(concat!(env!("OUT_DIR"), "/generated.rs"));

/// A vanilla tag's entry ids, sorted, so membership is a binary search.
pub fn tag(registry: &str, name: &str) -> Option<&'static [u32]> {
    TAGS.iter()
        .find(|tags| tags.registry == registry)?
        .tags
        .iter()
        .find(|tag| tag.name == name)
        .map(|tag| tag.ids)
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn lookups_match_vanilla() {
        let blocks = StaticRegistry::get("minecraft:block").unwrap();
        assert_eq!(blocks.entries[0], "minecraft:air");
        assert_eq!(blocks.id_of("minecraft:stone"), Some(1));

        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let plains = biomes.id_of("minecraft:plains").unwrap();
        assert_eq!(biomes.entries[plains as usize], "minecraft:plains");

        assert_eq!(block::AIR, BlockState(0));
        assert!(BLOCK_STATE_COUNT > u32::from(block::GRASS_BLOCK.0));
    }
}
