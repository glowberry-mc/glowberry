//! The vanilla worldgen data the build script embeds.

use serde_json::Value;

const FEATURES: &str = include_str!(concat!(env!("OUT_DIR"), "/features.json"));

include!(concat!(env!("OUT_DIR"), "/block_tag_order.rs"));

/// Biomes' carvers and features, and the carvers and features they name.
/// Parsed afresh on each call: callers build what they need from it once.
pub fn worldgen() -> Value {
    serde_json::from_str(FEATURES).expect("the build script writes valid JSON")
}
