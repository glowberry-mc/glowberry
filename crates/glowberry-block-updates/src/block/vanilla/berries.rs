use super::{Behaviour, flags, set};
use crate::block::Host;
use glowberry_data::property::BERRIES;
impl<W: Host> Behaviour<W> {
    pub const CAVE_VINES: Self = Behaviour {
        interact: |level, pos, state, _| {
            if state.get(BERRIES) != Some(true) {
                return false;
            }
            level.play_sound(
                None,
                pos,
                "minecraft:block.cave_vines.pick_berries",
                1.0,
                1.0,
            );
            level.set_block(pos, set(state, BERRIES, false), flags::SEND);
            true
        },
        ..Behaviour::GROWING_COLUMN
    };
}
