//! Vanilla's data. Facts (ids, block states, tags, properties) are built
//! from the reports and extractor output of `cargo xtask datagen` into
//! static tables. Content moving out of the binary is baked from the game's
//! files into the data image at run time (see `bake.rs`).

mod bake;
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

pub use bake::{
    DeathMessage, IMAGE, advancements, archetypes, brewing, name_translation, transform,
    trial_spawner,
};
pub use block_data::{
    Aabb, BlockData, BlockEntityTypeId, BlockId, BlockStateData, Blocking, DamageReduction,
    EntityTypeId, EquipmentSlot, FireProperties, FluidId, FluidState, Instrument, ItemData, ItemId,
    MeleeData, PistonResponse, ShapeId, SoundEventId, SoundGroup, SoundGroupId, Spear, ToolBlocks,
    ToolData, ToolRule,
};
pub use mining::{
    MiningModifiers, destroy_progress_per_tick, destroy_progress_with_attributes, mining_time_ticks,
};
pub use properties::{ParseBlockStateError, Property, PropertyValue, property};

/// A block state's global id, as used in the global palette and on the wire.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    bytemuck::Pod,
    bytemuck::Zeroable,
)]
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

/// Built-in effects in application order as (effect id, ticks, amplifier).
pub fn potion_effects(potion: u16) -> &'static [(u8, u16, u8)] {
    let i = usize::from(potion);
    let Some(&[start, end]) = POTION_OFFSETS.get(i..=i + 1) else {
        return &[];
    };
    &POTION_EFFECTS[usize::from(start)..usize::from(end)]
}

/// A data-driven registry the client receives during configuration.
#[derive(Debug)]
pub struct SyncedRegistry {
    pub name: &'static str,
    /// Sorted entry names. An entry's network id is its index.
    pub entries: &'static [&'static str],
    /// Where its entries start in the data image's table of entry contents.
    first: usize,
}

impl SyncedRegistry {
    /// An entry's full contents as network NBT, for clients without the
    /// vanilla data pack. Read from the data image.
    pub fn entry_nbt(&self, index: usize) -> &'static [u8] {
        assert!(
            index < self.entries.len(),
            "{} has no entry {index}",
            self.name
        );
        let content = bake::content();
        content.slice(content.slice(content.registry_nbt)[self.first + index])
    }

    pub fn get(name: &str) -> Option<&'static Self> {
        SYNCED_REGISTRIES.iter().find(|r| r.name == name)
    }

    pub fn id_of(&self, entry: &str) -> Option<u32> {
        self.entries.binary_search(&entry).ok().map(|i| i as u32)
    }
}

/// Width and height in blocks, indexed by the synced painting variant id.
pub fn painting_sizes() -> &'static [[u8; 2]] {
    let data = bake::content();
    data.slice(data.paintings)
}

/// Metadata for a timeline entry in `minecraft:timeline`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimelineInfo {
    pub id: &'static str,
    pub clock_id: u32,
    pub period_ticks: Option<u32>,
}

/// A named time marker belonging to a timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeMarkerInfo {
    pub id: &'static str,
    pub ticks: u32,
    pub period_ticks: Option<u32>,
    pub show_in_commands: bool,
}

/// All registered world clock ids, indexed by their network id.
pub fn world_clocks() -> &'static [&'static str] {
    SyncedRegistry::get("minecraft:world_clock")
        .expect("vanilla has world clocks")
        .entries
}

/// Looks up a world clock's registry index by full id (e.g. `minecraft:overworld`).
pub fn world_clock_id(id: &str) -> Option<u32> {
    SyncedRegistry::get("minecraft:world_clock")?.id_of(id)
}

/// Looks up a timeline's metadata by full id (e.g. `minecraft:day`).
pub fn timeline(id: &str) -> Option<TimelineInfo> {
    let reg = SyncedRegistry::get("minecraft:timeline")?;
    let index = reg.id_of(id)? as usize;
    let data = bake::content();
    let record = data.slice(data.timelines)[index];
    Some(TimelineInfo {
        id: reg.entries[index],
        clock_id: record.clock,
        period_ticks: std::num::NonZeroU32::new(record.period_ticks).map(u32::from),
    })
}

/// Iterates the timeline ids that track `clock_id`.
pub fn clock_timelines(clock_id: u32) -> impl Iterator<Item = &'static str> {
    let reg = SyncedRegistry::get("minecraft:timeline").expect("vanilla has timelines");
    let data = bake::content();
    let records = data.slice(data.timelines);
    reg.entries
        .iter()
        .enumerate()
        .filter_map(move |(i, &id)| (records[i].clock == clock_id).then_some(id))
}

/// Finds a time marker by full id on any timeline bound to `clock_id`.
pub fn find_time_marker(clock_id: u32, marker_id: &str) -> Option<TimeMarkerInfo> {
    let data = bake::content();
    for record in data.slice(data.timelines) {
        if record.clock != clock_id {
            continue;
        }
        let markers = data.slice(record.markers);
        if let Ok(idx) = markers.binary_search_by_key(&marker_id, |m| data.str(m.id)) {
            let marker = markers[idx];
            return Some(TimeMarkerInfo {
                id: data.str(marker.id),
                ticks: marker.ticks,
                period_ticks: std::num::NonZeroU32::new(record.period_ticks).map(u32::from),
                show_in_commands: marker.show_in_commands != 0,
            });
        }
    }
    None
}

/// Iterates command-visible time marker ids on all timelines bound to `clock_id`.
pub fn command_time_markers(clock_id: u32) -> impl Iterator<Item = &'static str> {
    let data = bake::content();
    data.slice(data.timelines)
        .iter()
        .filter(move |record| record.clock == clock_id)
        .flat_map(move |record| {
            data.slice(record.markers)
                .iter()
                .filter(|m| m.show_in_commands != 0)
                .map(move |m| data.str(m.id))
        })
}

/// Index in the same registry clients use for damage events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageKind(std::num::NonZeroU16);

impl DamageKind {
    // Leave zero for an absent last hit so Vitals still fits in 48 bytes.
    const fn from_index(index: u16) -> Self {
        Self(std::num::NonZeroU16::new(index + 1).unwrap())
    }

    fn index(self) -> u16 {
        self.0.get() - 1
    }

    fn registry() -> &'static SyncedRegistry {
        SyncedRegistry::get("minecraft:damage_type").unwrap()
    }

    pub fn named(name: &str) -> Option<Self> {
        Some(Self::from_index(
            Self::registry().id_of(name)?.try_into().ok()?,
        ))
    }

    pub fn registry_name(self) -> &'static str {
        Self::registry().entries[usize::from(self.index())]
    }

    pub fn id(self) -> i32 {
        i32::from(self.index())
    }

    pub fn has(self, tag: TagKey) -> bool {
        tag.contains(self.index())
    }

    pub fn exhaustion(self) -> f32 {
        let data = bake::content();
        data.slice(data.damage)[usize::from(self.index())].exhaustion
    }

    pub fn death_message(self) -> (&'static str, DeathMessage) {
        let data = bake::content();
        let record = data.slice(data.damage)[usize::from(self.index())];
        (
            data.str(record.message),
            bytemuck::checked::cast(record.variant),
        )
    }

    pub fn scales(self, mob: bool) -> bool {
        let data = bake::content();
        let record = data.slice(data.damage)[usize::from(self.index())];
        match bytemuck::checked::cast(record.scaling) {
            bake::Scaling::Always => true,
            bake::Scaling::WhenCausedByLivingNonPlayer => mob,
            bake::Scaling::Never => false,
        }
    }
}

/// Every tag of one registry, flattened to entry ids and sorted by name.
struct RegistryTags {
    registry: &'static str,
    tags: &'static [Tag],
}

#[derive(Clone, Copy, Debug)]
pub struct BiomeClimate {
    pub temperature: f32,
    pub frozen: bool,
    pub precipitation: bool,
    pub increased_fire_burnout: bool,
    pub patrols: bool,
    pub melts_snow_golems: bool,
}

impl BiomeClimate {
    pub fn get(biome: u16) -> Option<Self> {
        bake::gameplay::spawning::biome_data()
            .climates
            .get(usize::from(biome))
            .copied()
    }
}

/// Where a tag's name and members sit in the shared tables. Offsets, not
/// slices: three slices a tag would be as many relocations, which the loader
/// writes at startup whether or not the tag is ever read.
struct Tag {
    name: u32,
    name_len: u16,
    len: u16,
    /// The members in vanilla's order.
    ordered: u32,
    /// The same members ascending. The same offset when the orders agree.
    sorted: u32,
}

impl Tag {
    fn name(&self) -> &'static str {
        let start = self.name as usize;
        &TAG_NAMES[start..start + usize::from(self.name_len)]
    }

    #[inline]
    fn members(&self, start: u32) -> &'static [u16] {
        let start = start as usize;
        &TAG_MEMBERS[start..start + usize::from(self.len)]
    }
}

/// A tag of one registry. Readers hold the key, never the members: what the
/// key leads to is looked up on each read, so nothing is left holding a list
/// that a data pack could replace. Vanilla's tags have consts in [`tags`];
/// [`TagKey::lookup`] is for names that arrive in data or commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TagKey {
    registry: u8,
    index: u16,
}

impl TagKey {
    const fn new(registry: u8, index: u16) -> Self {
        Self { registry, index }
    }

    /// Finds a tag by its registry and its name, without the `#`.
    pub fn lookup(registry: &str, name: &str) -> Option<Self> {
        let (registry_index, tags) = TAGS
            .iter()
            .enumerate()
            .find(|(_, tags)| tags.registry == registry)?;
        let index = tags
            .tags
            .binary_search_by(|tag| tag.name().cmp(name))
            .ok()?;
        Some(Self::new(registry_index as u8, index as u16))
    }

    /// Every tag of every registry the client is told about, by registry.
    pub fn registries()
    -> impl ExactSizeIterator<Item = (&'static str, impl ExactSizeIterator<Item = Self>)> {
        TAGS.iter().enumerate().map(|(registry, tags)| {
            let keys =
                (0..tags.tags.len()).map(move |index| Self::new(registry as u8, index as u16));
            (tags.registry, keys)
        })
    }

    #[inline]
    fn tag(self) -> &'static Tag {
        &TAGS[usize::from(self.registry)].tags[usize::from(self.index)]
    }

    pub fn name(self) -> &'static str {
        self.tag().name()
    }

    /// The indices used by a compiled mod within this build.
    pub fn indices(self) -> (u8, u16) {
        (self.registry, self.index)
    }

    pub fn from_indices(registry: u8, index: u16, expected: &str) -> Option<Self> {
        let tags = TAGS.get(usize::from(registry))?;
        (tags.registry == expected && usize::from(index) < tags.tags.len())
            .then_some(Self::new(registry, index))
    }

    /// The members in vanilla's order: what the client is sent, and what a
    /// pick by index counts through.
    pub fn ids(self) -> &'static [u16] {
        let tag = self.tag();
        tag.members(tag.ordered)
    }

    /// Whether the entry with this id is in the tag.
    #[inline]
    pub fn contains(self, id: impl Into<u32>) -> bool {
        let Ok(id) = u16::try_from(id.into()) else {
            return false;
        };
        let tag = self.tag();
        // Ore targets often match the first member or miss the entire
        // range. Only search the interior when the endpoints leave a gap.
        match tag.members(tag.sorted) {
            [] => false,
            [only] => id == *only,
            [first, rest @ .., last] => {
                id == *first
                    || id == *last
                    || (*first < id && id < *last && rest.binary_search(&id).is_ok())
            }
        }
    }
}

pub mod enchantments;
pub mod food;

/// Dimension settings used by the server, baked from the same data sent to clients.
pub struct DimensionType {
    pub min_y: i32,
    pub height: i32,
    pub has_skylight: bool,
    pub coordinate_scale: f64,
    pub logical_height: i32,
    pub has_fixed_time: bool,
    pub default_clock: Option<&'static str>,
    pub water_evaporates: bool,
    pub can_start_raid: bool,
    pub snow_golem_melts: bool,
    pub fast_lava: bool,
    pub infiniburn: TagKey,
}

/// A transient modifier per level, keyed by registry ids.
pub struct EffectModifier {
    pub effect: u8,
    pub attribute: u16,
    pub id: &'static str,
    pub amount: f32,
    pub operation: i32,
}

include!(concat!(env!("OUT_DIR"), "/generated.rs"));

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

    #[test]
    fn block_tag_membership_matches_the_ordered_entries() {
        let blocks = StaticRegistry::get("minecraft:block").unwrap();
        let (_, keys) = TagKey::registries()
            .find(|(name, _)| *name == "minecraft:block")
            .unwrap();
        let mut expected = vec![false; blocks.entries.len()];
        for key in keys {
            expected.fill(false);
            for &id in key.ids() {
                expected[usize::from(id)] = true;
            }
            for (id, &member) in expected.iter().enumerate() {
                assert_eq!(key.contains(id as u32), member, "{} at {id}", key.name());
            }
            assert!(!key.contains(u32::MAX));
        }
    }

    /// A tag lists its members as vanilla does: in the order its file names
    /// them, a nested tag's members in its place, and each member once, where
    /// it first turns up.
    #[test]
    fn tags_keep_vanilla_order() {
        let names = |tag: TagKey, registry: &str| {
            let entries = StaticRegistry::get(registry).unwrap().entries;
            tag.ids()
                .iter()
                .map(|&id| entries[usize::from(id)].strip_prefix("minecraft:").unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(tags::item::PLANKS, "minecraft:item").join(" "),
            "oak_planks spruce_planks birch_planks jungle_planks acacia_planks \
             dark_oak_planks pale_oak_planks crimson_planks warped_planks mangrove_planks \
             bamboo_planks cherry_planks poplar_planks"
        );
        // The wooden fences come first, in their own tag's order.
        assert_eq!(
            names(tags::block::FENCES, "minecraft:block").join(" "),
            "oak_fence acacia_fence dark_oak_fence pale_oak_fence spruce_fence birch_fence \
             jungle_fence crimson_fence warped_fence mangrove_fence bamboo_fence cherry_fence \
             poplar_fence nether_brick_fence"
        );
        assert_eq!(
            names(tags::block::LOGS_THAT_BURN, "minecraft:block")[..4].join(" "),
            "dark_oak_log dark_oak_wood stripped_dark_oak_log stripped_dark_oak_wood"
        );

        // Membership doesn't depend on that order, and a name finds its key.
        let fences = TagKey::lookup("minecraft:block", "minecraft:fences").unwrap();
        assert_eq!(fences, tags::block::FENCES);
        assert_eq!(fences.name(), "minecraft:fences");
        let block = |name| BlockId::from_name(name).unwrap().0;
        assert!(fences.contains(block("minecraft:nether_brick_fence")));
        assert!(fences.contains(block("minecraft:oak_fence")));
        assert!(!fences.contains(block("minecraft:oak_fence_gate")));
        assert!(TagKey::lookup("minecraft:block", "minecraft:no_such_tag").is_none());
        // Vanilla sends its empty tags too.
        assert!(tags::block::DEFAULT_IMMUNE_TO.ids().is_empty());
    }
}
