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
pub enum Dimension {
    Overworld,
    Nether,
    End,
}

impl Dimension {
    /// Every dimension, in the order vanilla ticks its levels.
    pub const ALL: [Self; 3] = [Self::Overworld, Self::Nether, Self::End];

    /// The dimension's id, which is also its dimension type's.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|dimension| dimension.id() == id && dimension.is_available())
    }

    pub fn is_available(self) -> bool {
        self != Self::End || EXPERIMENTAL_END.load(Ordering::Relaxed)
    }

    /// Where vanilla keeps the dimension's regions under the world folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn folder(self, world: &Path) -> PathBuf {
        let (_, name) = self.id().split_once(':').unwrap();
        world.join("dimensions/minecraft").join(name)
    }

    pub(crate) const fn settings(self) -> DimensionType {
        match self {
            Self::Overworld => OVERWORLD_TYPE,
            Self::Nether => THE_NETHER_TYPE,
            Self::End => THE_END_TYPE,
        }
    }

    /// The dimension type's `min_y`, `height` and `has_skylight`.
    pub const fn height(self) -> Height {
        let settings = self.settings();
        let height = Height::new(settings.min_y, (settings.height / 16) as usize);
        if settings.has_skylight {
            height
        } else {
            height.without_sky()
        }
    }

    pub const fn has_fixed_time(self) -> bool {
        self.settings().has_fixed_time
    }

    /// The dimension type's `default_clock`, if any (the Nether has none).
    pub const fn default_clock(self) -> Option<&'static str> {
        self.settings().default_clock
    }

    /// Registry id of this dimension's default clock, if any.
    pub fn default_clock_id(self) -> Option<u32> {
        self.default_clock()
            .and_then(glowberry_data::world_clock_id)
    }

    /// The dimension type's `coordinate_scale`: one block here is this many
    /// in a dimension of scale one.
    pub const fn coordinate_scale(self) -> f64 {
        self.settings().coordinate_scale
    }

    /// The dimension type's `logical_height`: portals aren't made above
    /// it, which keeps them under the Nether's roof.
    pub const fn logical_height(self) -> i32 {
        self.settings().logical_height
    }

    /// Whether a raid omen can call a raid here.
    pub const fn can_start_raid(self) -> bool {
        self.settings().can_start_raid
    }

    /// The dimension type's water evaporation attribute.
    pub const fn water_evaporates(self) -> bool {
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
    const fn lava_delay(self) -> u32 {
        if self.settings().fast_lava { 10 } else { 30 }
    }

    /// Network id of the dimension type.
    pub fn type_id(self) -> i32 {
        SyncedRegistry::get("minecraft:dimension_type")
            .and_then(|registry| registry.id_of(self.id()))
            .expect("vanilla has this dimension type") as i32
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
