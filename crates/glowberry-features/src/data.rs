//! The vanilla worldgen data carvers and features read.

use serde_json::Value;

use crate::feature::Registries;

/// Parsed definitions shared by carvers, decoration and structure pools.
/// Drop them once the generators have been built.
pub struct Worldgen(pub(crate) Value);

impl Worldgen {
    /// Parses the open features image once for a batch of generators.
    pub fn load() -> Self {
        Self(serde_json::from_str(crate::bake::worldgen_json()).expect("the features image's JSON"))
    }

    pub(crate) fn registries(&self) -> Registries<'_> {
        Registries {
            features: &self.0["feature"],
            placed: &self.0["placed_feature"],
            providers: &self.0["block_state_provider"],
            processors: &self.0["processor_list"],
        }
    }
}
