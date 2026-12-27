use crate::block::Host;
use crate::block::{Behaviour, BlockWorld, flags, relative};
use glowberry_data::{BlockState, block, property::Direction};
use glowberry_protocol::packets::block::BlockPos;

/// The egg goes to a gap with anything at all below it, even water or a
/// flower. Any other destination sends the search on to the next roll.
fn move_egg<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    for _ in 0..1000 {
        let Some(rng) = level.block_random() else {
            return;
        };
        let mut offset = |n| W::block_roll(rng, n) - W::block_roll(rng, n);
        let (x, y, z) = (offset(16), offset(8), offset(16));
        let to = BlockPos::new(pos.x + x, pos.y + y, pos.z + z);
        if !(level.min_y()..=level.max_y()).contains(&to.y)
            || !level.block(to).data().is_air()
            || level.block(relative(to, Direction::Down)).data().is_air()
        {
            continue;
        }
        let data = ((x + 16) << 16) | ((y + 8) << 8) | (z + 16);
        level.level_event(None, 2015, pos, data);
        if level.set_block(to, state, flags::SEND) {
            level.set_block(pos, block::AIR, flags::DEFAULT);
        }
        break;
    }
}

impl<W: Host> Behaviour<W> {
    /// The event only shows a client the beam.
    pub const GATEWAY: Self = Behaviour {
        block_event: |_, _, _, kind, _| kind == 1,
        ..Behaviour::DEFAULT
    };

    pub const DRAGON_EGG: Self = Behaviour {
        attack: move_egg,
        interact: |level, pos, state, _| {
            move_egg(level, pos, state);
            true
        },
        on_write: |level, pos, _, _| level.schedule_tick(pos, 5),
        schedule_neighbour_ticks: |level, change| level.schedule_shape_tick(change, 5),
        ..Behaviour::GRAVITY
    };
}
