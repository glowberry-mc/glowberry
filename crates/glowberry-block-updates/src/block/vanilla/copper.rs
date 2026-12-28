use super::{Behaviour, flags, set};
use crate::block::Host;
use glowberry_data::property::{COPPER_GOLEM_POSE, CopperGolemPose};
impl<W: Host> Behaviour<W> {
    pub const STATUE: Self = Behaviour {
        interact: |level, pos, state, actor| {
            // Leave scraping, revival and waxing to the tool.
            let item = actor.main_hand.item();
            if !actor.may_build
                || glowberry_data::tags::item::AXES.contains(item.0)
                || item.name() == "minecraft:honeycomb"
                    && matches!(state.copper_finish(), Some(0..=3))
            {
                return false;
            }
            let pose = match state.get(COPPER_GOLEM_POSE).unwrap() {
                CopperGolemPose::Standing => CopperGolemPose::Sitting,
                CopperGolemPose::Sitting => CopperGolemPose::Running,
                CopperGolemPose::Running => CopperGolemPose::Star,
                CopperGolemPose::Star => CopperGolemPose::Standing,
            };
            let next = set(state, COPPER_GOLEM_POSE, pose);
            level.set_block(pos, next, flags::DEFAULT);
            level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, next);
            true
        },
        comparator_output: |_, _, state, _| state.get(COPPER_GOLEM_POSE).unwrap() as u8 + 1,
        ..Behaviour::HORIZONTAL_AWAY
    };
}
