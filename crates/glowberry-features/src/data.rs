//! The vanilla worldgen data carvers and features read.

use serde_json::Value;

/// Biomes' carvers and features, and the carvers and features they name,
/// from the features image. Parsed afresh on each call: callers build what
/// they need from it once.
pub fn worldgen() -> Value {
    serde_json::from_str(crate::bake::worldgen_json()).expect("the features image's JSON")
}
