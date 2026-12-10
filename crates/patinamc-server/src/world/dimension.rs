//! The dimensions a world holds, and what differs between them.

use std::path::{Path, PathBuf};

use patinamc_data::SyncedRegistry;
use patinamc_light::Height;

/// A dimension PatinaMC runs. The End isn't here yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dimension {
    Overworld,
    Nether,
}

impl Dimension {
    /// Every dimension, in the order vanilla ticks its levels.
    pub const ALL: [Self; 2] = [Self::Overworld, Self::Nether];

    /// The dimension's id, which is also its dimension type's.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|dimension| dimension.id() == id)
    }

    /// Where vanilla 26.3 keeps the dimension's regions under the world folder.
    pub fn folder(self, world: &Path) -> PathBuf {
        world.join(match self {
            Self::Overworld => "dimensions/minecraft/overworld",
            Self::Nether => "dimensions/minecraft/the_nether",
        })
    }

    /// The dimension type's `min_y`, `height` and `has_skylight`.
    pub const fn height(self) -> Height {
        match self {
            Self::Overworld => Height::OVERWORLD,
            Self::Nether => Height::new(0, 16).without_sky(),
        }
    }

    /// The dimension type's `coordinate_scale`: one block here is this many
    /// in a dimension of scale one.
    pub const fn coordinate_scale(self) -> f64 {
        match self {
            Self::Overworld => 1.0,
            Self::Nether => 8.0,
        }
    }

    /// The dimension type's `logical_height`: portals aren't made above
    /// it, which keeps them under the Nether's roof.
    pub const fn logical_height(self) -> i32 {
        match self {
            Self::Overworld => 384,
            Self::Nether => 128,
        }
    }

    /// The dimension type's water evaporation attribute.
    pub const fn water_evaporates(self) -> bool {
        matches!(self, Self::Nether)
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

    /// The hard-coded extents against the data generator's dimension types.
    #[test]
    fn extents_match_the_dimension_types() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/generated/data/minecraft/dimension_type");
        for dimension in Dimension::ALL {
            let name = dimension.id().split_once(':').unwrap().1;
            let Ok(text) = std::fs::read_to_string(dir.join(format!("{name}.json"))) else {
                eprintln!("no generated data: dimension types not checked");
                return;
            };
            let json: serde_json::Value = serde_json::from_str(&text).unwrap();
            let height = dimension.height();
            assert_eq!(json["min_y"], height.min_y, "{name}");
            assert_eq!(json["height"], height.sections * 16, "{name}");
            assert_eq!(json["has_skylight"], height.sky, "{name}");
            assert_eq!(json["coordinate_scale"], dimension.coordinate_scale());
            assert_eq!(json["logical_height"], dimension.logical_height());
        }
    }
}
