//! Default save data for block entities that decoration places without configuring.

use glowberry_data::{BlockState, block};
use glowberry_nbt::{Compound, Tag};

pub fn default_data(state: BlockState) -> Option<(&'static str, Compound)> {
    let kind = state.block();
    let listener = || {
        Compound::new()
            .with("event_delay", 0)
            .with("selector", Compound::new().with("tick", -1i64))
    };
    if kind == block::SCULK_CATALYST.block() {
        Some((
            "minecraft:sculk_catalyst",
            Compound::new().with("cursors", Tag::list(Vec::new())),
        ))
    } else if kind == block::SCULK_SENSOR.block() {
        Some((
            "minecraft:sculk_sensor",
            Compound::new()
                .with("listener", listener())
                .with("last_vibration_frequency", 0),
        ))
    } else if kind == block::SCULK_SHRIEKER.block() {
        Some((
            "minecraft:sculk_shrieker",
            Compound::new()
                .with("listener", listener())
                .with("warning_level", 0),
        ))
    } else if kind == block::POTENT_SULFUR.block() {
        Some((
            "minecraft:potent_sulfur",
            Compound::new().with("countdown", -1),
        ))
    } else if kind == block::CREAKING_HEART.block() {
        Some(("minecraft:creaking_heart", Compound::new()))
    } else if kind == block::CAMPFIRE.block() || kind == block::SOUL_CAMPFIRE.block() {
        Some((
            "minecraft:campfire",
            Compound::new()
                .with("Items", Tag::list(Vec::new()))
                .with("CookingTimes", Tag::int_array(vec![0; 4]))
                .with("CookingTotalTimes", Tag::int_array(vec![0; 4])),
        ))
    } else {
        None
    }
}

/// Adds the metadata common to newly placed block entities.
pub fn with_metadata([x, y, z]: [i32; 3], id: &str, data: Compound) -> Compound {
    data.with("id", id)
        .with("x", x)
        .with("y", y)
        .with("z", z)
        .with("components", Compound::new())
}
