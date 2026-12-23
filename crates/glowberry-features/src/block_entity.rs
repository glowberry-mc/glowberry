//! Default save data for block entities that decoration places without configuring.

use std::sync::LazyLock;

use glowberry_data::{BlockId, BlockState, block};
use glowberry_nbt::{Compound, Tag};

static DEFAULT_ENTITY_BLOCKS: LazyLock<[BlockId; 7]> = LazyLock::new(|| {
    [
        block::SCULK_CATALYST.block(),
        block::SCULK_SENSOR.block(),
        block::SCULK_SHRIEKER.block(),
        block::POTENT_SULFUR.block(),
        block::CREAKING_HEART.block(),
        block::CAMPFIRE.block(),
        block::SOUL_CAMPFIRE.block(),
    ]
});

#[inline]
pub fn default_data(state: BlockState) -> Option<(&'static str, Compound)> {
    let kind = state.block();
    let blocks = &*DEFAULT_ENTITY_BLOCKS;
    if blocks.contains(&kind) {
        Some(build_default_data(kind, blocks))
    } else {
        None
    }
}

#[cold]
#[inline(never)]
fn build_default_data(kind: BlockId, blocks: &[BlockId; 7]) -> (&'static str, Compound) {
    let listener = || {
        Compound::new()
            .with("event_delay", 0)
            .with("selector", Compound::new().with("tick", -1i64))
    };
    if kind == blocks[0] {
        (
            "minecraft:sculk_catalyst",
            Compound::new().with("cursors", Tag::list(Vec::new())),
        )
    } else if kind == blocks[1] {
        (
            "minecraft:sculk_sensor",
            Compound::new()
                .with("listener", listener())
                .with("last_vibration_frequency", 0),
        )
    } else if kind == blocks[2] {
        (
            "minecraft:sculk_shrieker",
            Compound::new()
                .with("listener", listener())
                .with("warning_level", 0),
        )
    } else if kind == blocks[3] {
        (
            "minecraft:potent_sulfur",
            Compound::new().with("countdown", -1),
        )
    } else if kind == blocks[4] {
        ("minecraft:creaking_heart", Compound::new())
    } else {
        (
            "minecraft:campfire",
            Compound::new()
                .with("Items", Tag::list(Vec::new()))
                .with("CookingTimes", Tag::int_array(vec![0; 4]))
                .with("CookingTotalTimes", Tag::int_array(vec![0; 4])),
        )
    }
}

/// Adds the metadata common to newly placed block entities.
pub fn with_metadata([x, y, z]: [i32; 3], id: &str, data: Compound) -> Compound {
    let mut data = data.with("id", id).with("x", x).with("y", y).with("z", z);
    // A template's banner brings the name it drops with.
    if !data.contains("components") {
        data.insert("components", Compound::new());
    }
    data
}
