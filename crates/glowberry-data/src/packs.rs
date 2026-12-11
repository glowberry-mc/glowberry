//! What a data pack may hold and which resources vanilla's own pack has, for
//! reporting on the packs a world enables. Each table is one string or one
//! array of integers: no pointers to relocate, so none of it is paged in
//! until a pack is scanned.

pub use crate::resource_hash::resource_hash;
use crate::{BAKED_RESOURCES, PACK_ELEMENT_KINDS, PACK_EXPERIMENTS, PACK_TAG_KINDS};

/// Directories under `data/<namespace>/` whose files define entries, such as
/// `recipe` or `worldgen/biome`, from the data generator's report.
pub fn element_kinds() -> impl Iterator<Item = &'static str> {
    PACK_ELEMENT_KINDS.lines()
}

/// Directories under `data/<namespace>/tags/` that hold a registry's tags.
pub fn tag_kinds() -> impl Iterator<Item = &'static str> {
    PACK_TAG_KINDS.lines()
}

/// The ids of the packs vanilla ships turned off, one per experiment. A world
/// lists them as disabled.
pub fn experiment_packs() -> impl Iterator<Item = &'static str> {
    PACK_EXPERIMENTS.lines()
}

/// Whether a built-in pack has this file. `path` is relative to
/// `data/`, as in `minecraft/recipe/tnt.json` or `minecraft/tags/block/logs.json`.
/// World generation and structure templates are left out of the table: a
/// pack that holds either is refused whatever it replaces.
pub fn is_baked_resource(path: &str) -> bool {
    BAKED_RESOURCES.binary_search(&resource_hash(path)).is_ok()
}
