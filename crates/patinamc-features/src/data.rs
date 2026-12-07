//! The vanilla worldgen data the build script embeds.

use serde_json::Value;

const FEATURES: &str = include_str!(concat!(env!("OUT_DIR"), "/features.json"));

include!(concat!(env!("OUT_DIR"), "/block_tag_order.rs"));

/// Biomes' carvers and features, and the carvers and features they name.
/// Parsed afresh on each call: callers build what they need from it once.
pub fn worldgen() -> Value {
    let mut data: Value =
        serde_json::from_str(FEATURES).expect("the build script writes valid JSON");
    // In 26.3 the registered cherry crowns drop small corners at 0.5. Their
    // exported JSON gives 0.25, which vanilla does use for an inline crown.
    for name in ["minecraft:cherry", "minecraft:cherry_bees_005"] {
        if let Some(corner) = data.pointer_mut(&format!(
            "/feature/{name}/foliage_placer/corner_hole_chance"
        )) && corner.as_f64() == Some(0.25)
        {
            *corner = Value::from(0.5);
        }
    }
    data
}
