use crate::block::{Behaviour, BlockWorld, Support, flags, relative};
pub use glowberry_block_updates::block::vanilla::gravity::{falls_through, hardened};
use glowberry_data::{BlockState, block, property::Direction};
use glowberry_protocol::packets::block::BlockPos;
pub static GRAVITY: Behaviour = Behaviour::GRAVITY;
pub static CONCRETE_POWDER: Behaviour = Behaviour::CONCRETE_POWDER;

/// The egg needs somewhere to rest. An occupied destination, including
/// one chosen on a previous click, sends the search on to the next roll.
fn move_egg(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    use glowberry_terrain::random::Rng;
    for _ in 0..1000 {
        let Some(rng) = level.block_random() else {
            return;
        };
        let mut offset = |n| rng.next_int_below(n) - rng.next_int_below(n);
        let (x, y, z) = (offset(16), offset(8), offset(16));
        let to = BlockPos::new(pos.x + x, pos.y + y, pos.z + z);
        if !(level.min_y()..=level.max_y()).contains(&to.y)
            || !level.block(to).data().is_air()
            || !level.rules.face_supports(
                level.block(relative(to, Direction::Down)),
                Direction::Up,
                Support::Full,
            )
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

pub static DRAGON_EGG: Behaviour = Behaviour {
    attack: move_egg,
    interact: |level, pos, state, _| {
        move_egg(level, pos, state);
        true
    },
    on_write: |level, pos, _, _| level.schedule_tick(pos, 5),
    schedule_neighbour_ticks: |level, change| level.schedule_tick(change.pos, 5),
    ..GRAVITY
};
