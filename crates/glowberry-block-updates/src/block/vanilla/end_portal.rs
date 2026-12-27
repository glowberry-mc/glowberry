use super::Behaviour;
use crate::block::DirectionExt;
use crate::block::Host;
use glowberry_data::{
    block,
    property::{EYE, FACING},
};
impl<W: Host> Behaviour<W> {
    pub const FRAME: Self = Behaviour {
        placement: |context, _| {
            block::END_PORTAL_FRAME.with(FACING, context.look_horizontal().opposite())
        },

        comparator_output: |_, _, state, _| if state.get(EYE) == Some(true) { 15 } else { 0 },
        ..Behaviour::DEFAULT
    };
}
