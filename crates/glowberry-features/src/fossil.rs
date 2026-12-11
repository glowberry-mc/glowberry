//! Fossils: a template of bone buried under the surface, with a template of
//! ore laid over the same blocks.
//!
//! Matched against `tools/feature-probe` traces for draws, reads and final
//! blocks.

use glowberry_data::block::{LAVA, WATER};
use serde_json::Value;

use crate::{
    decoration::{FeatureWorld, Heightmap},
    feature::Registries,
    random::FeatureRandom,
    template::{Processor, Rotation, Template},
};

/// How far under the lowest floor above it a fossil starts, before up to
/// [`DEPTH_SPREAD`] more.
const DEPTH: i32 = 15;
const DEPTH_SPREAD: i32 = 10;
/// How close to the bottom of the world a fossil's lowest layer may be.
const FLOOR_MARGIN: i32 = 10;

#[derive(Debug)]
pub struct Fossil {
    /// Each fossil's bones and the ores that go over them.
    shapes: Box<[[&'static Template; 2]]>,
    /// The processors for the bones and for the ores.
    processors: [Box<[Processor]>; 2],
    max_empty_corners: usize,
}

impl Fossil {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let templates = |key: &str| {
            json[key]
                .as_array()
                .expect("a list of templates")
                .iter()
                .map(|id| Template::get(id.as_str().expect("a template id")))
        };
        let processors = |key: &str| Processor::parse_list(&json[key], registries.processors);
        Self {
            shapes: templates("fossil_structures")
                .zip(templates("overlay_structures"))
                .map(|(bones, ores)| [bones, ores])
                .collect(),
            processors: [
                processors("fossil_processors"),
                processors("overlay_processors"),
            ],
            max_empty_corners: json["max_empty_corners_allowed"]
                .as_u64()
                .expect("a corner count") as usize,
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        let rotation = Rotation::ALL[random.below(4) as usize];
        let shape = &self.shapes[random.below(self.shapes.len() as i32) as usize];
        let size = shape[0].size;
        let [width, depth] = rotation.footprint(size);
        let (west, north) = (x - width / 2, z - depth / 2);
        // It hangs from the lowest floor over its footprint, or from where
        // it was asked for if that is lower still.
        let mut floor = y;
        for x in west..west + width {
            for z in north..north + depth {
                floor = floor.min(level.height(Heightmap::OceanFloorWg, x, z));
            }
        }
        let bottom =
            (floor - DEPTH - random.below(DEPTH_SPREAD)).max(level.bounds().min_y + FLOOR_MARGIN);
        let top = bottom + i32::from(size[1]) - 1;
        // Too many of its box's corners in the open and it would show.
        let empty = [west, west + width - 1]
            .into_iter()
            .flat_map(|x| [north, north + depth - 1].map(|z| (x, z)))
            .flat_map(|(x, z)| [bottom, top].map(|y| level.block(x, y, z)))
            .filter(|state| {
                state.data().is_air()
                    || state.block() == WATER.block()
                    || state.block() == LAVA.block()
            })
            .count();
        if empty > self.max_empty_corners {
            return false;
        }
        let corner = [west, bottom, north];
        for (template, processors) in shape.iter().zip(&self.processors) {
            template.place(level, random, rotation, corner, processors);
        }
        true
    }
}
