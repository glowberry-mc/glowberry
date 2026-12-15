use super::{Behaviour, set};
use crate::block::Host;
use glowberry_data::property::{FACING, WATERLOGGED};
impl<W: Host> Behaviour<W> {
    pub const ICE_CRYSTAL: Self = Behaviour {
        placement: |context, block| {
            Some(set(
                set(block.default_state(), FACING, context.face()),
                WATERLOGGED,
                context.level.is_water_source(context.pos()),
            ))
        },
        schedule_neighbour_ticks: crate::block::vanilla::schedule_water,
        ..Behaviour::AMETHYST
    };
}
