//! The dimensions a world holds, and what differs between them.

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static EXPERIMENTAL_END: AtomicBool = AtomicBool::new(false);

/// Called at startup, before pregen or the game thread can open a world.
#[cfg(not(target_arch = "wasm32"))]
pub fn enable_experimental_end() {
    EXPERIMENTAL_END.store(true, Ordering::Relaxed);
}

use glowberry_data::{
    DimensionType, FluidId, OVERWORLD_TYPE, SyncedRegistry, THE_END_TYPE, THE_NETHER_TYPE,
};
use glowberry_light::Height;

/// A dimension Glowberry runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum Dimension {
    Overworld,
    Nether,
    End,
    // The save barrier has one bit per level.
    Pack0,
    Pack1,
    Pack2,
    Pack3,
    Pack4,
}

use super::preset::Source;
use std::sync::OnceLock;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod pack;

struct Extra {
    id: &'static str,
    kind: String,
    settings: DimensionType,
    environment: Dimension,
    ceiling: bool,
    terrain: Dimension,
    source: Source,
    border: String,
}

struct Catalogue {
    levels: Box<[Dimension]>,
    names: Box<[&'static str]>,
    extra: Box<[Extra]>,
}

// Like synced registries, dimension ids are fixed before any world opens.
static PACKS: OnceLock<Catalogue> = OnceLock::new();

impl Dimension {
    /// The fixed slots in a world preset. Use registered() for live levels.
    pub const ALL: [Self; 3] = [Self::Overworld, Self::Nether, Self::End];

    pub fn registered() -> &'static [Self] {
        PACKS.get().map_or(&Self::ALL, |pack| &pack.levels)
    }

    pub fn names() -> &'static [&'static str] {
        PACKS.get().map_or(
            &[
                "minecraft:overworld",
                "minecraft:the_nether",
                "minecraft:the_end",
            ],
            |pack| &pack.names,
        )
    }

    fn extra(self) -> &'static Extra {
        &PACKS.get().expect("registered pack dimension").extra[self as usize - Self::ALL.len()]
    }

    pub(super) fn source(self) -> &'static Source {
        &self.extra().source
    }

    pub(super) fn border_file(self) -> &'static str {
        &self.extra().border
    }

    pub fn environment(self) -> Self {
        match self {
            Self::Overworld | Self::Nether | Self::End => self,
            _ => self.extra().environment,
        }
    }

    pub fn has_ceiling(self) -> bool {
        match self {
            Self::Nether => true,
            Self::Overworld | Self::End => false,
            _ => self.extra().ceiling,
        }
    }

    pub fn terrain(self) -> Self {
        match self {
            Self::Overworld | Self::Nether | Self::End => self,
            _ => self.extra().terrain,
        }
    }

    /// Level names and dimension type names are separate registries.
    pub fn id(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
            _ => self.extra().id,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::registered()
            .iter()
            .copied()
            .find(|dimension| dimension.id() == id && dimension.is_available())
    }

    pub fn is_available(self) -> bool {
        self != Self::End || EXPERIMENTAL_END.load(Ordering::Relaxed)
    }

    /// Where vanilla keeps the dimension's regions under the world folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn folder(self, world: &Path) -> PathBuf {
        let (namespace, name) = self.id().split_once(':').unwrap();
        world.join("dimensions").join(namespace).join(name)
    }

    pub(crate) fn settings(self) -> &'static DimensionType {
        match self {
            Self::Overworld => &OVERWORLD_TYPE,
            Self::Nether => &THE_NETHER_TYPE,
            Self::End => &THE_END_TYPE,
            _ => &self.extra().settings,
        }
    }

    /// The dimension type's `min_y`, `height` and `has_skylight`.
    pub fn height(self) -> Height {
        let settings = self.settings();
        let height = Height::new(settings.min_y, (settings.height / 16) as usize);
        if settings.has_skylight {
            height
        } else {
            height.without_sky()
        }
    }

    pub fn has_fixed_time(self) -> bool {
        self.settings().has_fixed_time
    }

    /// The dimension type's `default_clock`, if any (the Nether has none).
    pub fn default_clock(self) -> Option<&'static str> {
        self.settings().default_clock
    }

    /// Registry id of this dimension's default clock, if any.
    pub fn default_clock_id(self) -> Option<u32> {
        self.default_clock()
            .and_then(glowberry_data::world_clock_id)
    }

    /// The dimension type's `coordinate_scale`: one block here is this many
    /// in a dimension of scale one.
    pub fn coordinate_scale(self) -> f64 {
        self.settings().coordinate_scale
    }

    /// The dimension type's `logical_height`: portals aren't made above
    /// it, which keeps them under the Nether's roof.
    pub fn logical_height(self) -> i32 {
        self.settings().logical_height
    }

    /// Whether a raid omen can call a raid here.
    pub fn can_start_raid(self) -> bool {
        self.settings().can_start_raid
    }

    /// The dimension type's water evaporation attribute.
    pub fn water_evaporates(self) -> bool {
        self.settings().water_evaporates
    }

    /// Tick delay for water or lava in this dimension.
    pub(crate) fn fluid_delay(self, fluid: FluidId) -> u32 {
        if glowberry_data::tags::fluid::WATER.contains(fluid.0) {
            5
        } else {
            self.lava_delay()
        }
    }

    /// Ticks between lava updates, including the shorter interval in the Nether.
    fn lava_delay(self) -> u32 {
        if self.settings().fast_lava { 10 } else { 30 }
    }

    /// Network id of the dimension type.
    pub fn type_id(self) -> i32 {
        let kind = match self {
            Self::Overworld | Self::Nether | Self::End => self.id(),
            _ => &self.extra().kind,
        };
        SyncedRegistry::get("minecraft:dimension_type")
            .and_then(|registry| registry.id_of(kind))
            .expect("validated dimension type") as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_is_disabled_by_default() {
        assert_eq!(Dimension::from_id("minecraft:the_end"), None);
        assert_eq!(
            Dimension::from_id("minecraft:the_nether"),
            Some(Dimension::Nether)
        );
    }

    #[test]
    fn heights_use_dimension_section_counts_and_skylight() {
        let heights = [(-64, 24, true), (0, 16, false), (0, 16, true)];
        for (dimension, expected) in Dimension::ALL.into_iter().zip(heights) {
            let height = dimension.height();
            assert_eq!((height.min_y, height.sections, height.sky), expected);
        }
    }
}
