//! Water and lava, checked against the vanilla fluid probe.

use super::{World, scheduled::Kind};
use glowberry_anvil::GameRules;
pub use glowberry_block_updates::block::fluid::{Flows, tick};
use glowberry_block_updates::scheduled::TickStorage;
use glowberry_data::BlockState;
use glowberry_protocol::packets::block::BlockPos;
/// Cached with the level's game rules, including across dimension changes.
#[derive(Clone, Copy)]
pub(super) struct Sources {
    water: bool,
    lava: bool,
}

impl Sources {
    pub(super) fn from_rules(rules: &GameRules) -> Self {
        Self {
            water: rules.get_bool("minecraft:water_source_conversion", true),
            lava: rules.get_bool("minecraft:lava_source_conversion", false),
        }
    }
}

impl World {
    pub(crate) fn flows(&self) -> Flows {
        let sources = self.state().fluid_sources;
        let fast = self.dimension().settings().fast_lava;
        Flows::new(sources.water, sources.lava, fast)
    }
    pub(super) fn fluid_block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        glowberry_block_updates::block::fluid::changed(self, pos, old, new)
    }
    #[inline]
    pub(crate) fn schedule_fluid(&mut self, pos: BlockPos, state: BlockState) {
        if state.data().fluid.is_water() || state.data().fluid.is_lava() {
            let id = state.data().fluid.kind();
            self.schedule_tick(Kind::Fluid, pos, id.0, self.dimension().fluid_delay(id), 0);
        }
    }
}
