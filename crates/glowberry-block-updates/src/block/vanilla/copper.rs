use super::{Behaviour, flags, set};
use crate::block::Host;
use glowberry_data::property::{COPPER_GOLEM_POSE, CopperGolemPose};
impl<W: Host> Behaviour<W> {
    pub const STATUE: Self = Behaviour {
        interact: |level, pos, state, actor| {
            if !actor.main_hand.is_empty() || !actor.may_build {
                return false;
            }
            let pose = match state.get(COPPER_GOLEM_POSE).unwrap() {
                CopperGolemPose::Standing => CopperGolemPose::Sitting,
                CopperGolemPose::Sitting => CopperGolemPose::Running,
                CopperGolemPose::Running => CopperGolemPose::Star,
                CopperGolemPose::Star => CopperGolemPose::Standing,
            };
            level.set_block(pos, set(state, COPPER_GOLEM_POSE, pose), flags::DEFAULT);
            true
        },
        comparator_output: |_, _, state, _| state.get(COPPER_GOLEM_POSE).unwrap() as u8 + 1,
        ..Behaviour::HORIZONTAL_AWAY
    };
}
