//! Eyeblossoms follow the day timeline. Nearby flowers get their own turn
//! later, so a change of time can interrupt a wave of opening or closing.

use glowberry_data::{BlockState, block};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, BlockWorld, flags};
use crate::rng::Rng;

pub(in crate::block::vanilla) static FLOWER: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Eyeblossom,
    random_tick: tick,
    scheduled_tick: |level, pos, state| {
        if let Some(time) = clock(level) {
            let mut rng = Rng::seeded(level.world_mut().unwrap().rng.next_u64());
            change(level, pos, state, time, true, &mut rng);
        }
    },
    ..super::super::VEGETATION
};

pub(in crate::block::vanilla) static POTTED: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::PottedBlossom,
    random_tick: tick,
    ..super::super::interactions::POT
};

fn clock(level: &BlockWorld<'_>) -> Option<i64> {
    let world = level.world()?;
    (!world.dimension().has_fixed_time()).then(|| world.day_time())
}

fn tick(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, rng: &mut Rng) {
    if let Some(time) = clock(level) {
        change(level, pos, state, time, false, rng);
    }
}

pub(super) fn change(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    time: i64,
    scheduled: bool,
    rng: &mut Rng,
) {
    let open = crate::block::night_active(time);
    let open = level
        .world()
        .map_or(open, |world| world.eyeblossom_open(open));
    let potted = matches!(
        state,
        block::POTTED_OPEN_EYEBLOSSOM | block::POTTED_CLOSED_EYEBLOSSOM
    );
    let next = match (open, potted) {
        (true, true) => block::POTTED_OPEN_EYEBLOSSOM,
        (false, true) => block::POTTED_CLOSED_EYEBLOSSOM,
        (true, false) => block::OPEN_EYEBLOSSOM,
        (false, false) => block::CLOSED_EYEBLOSSOM,
    };
    if next == state || !level.set_block(pos, next, flags::DEFAULT) {
        return;
    }
    let sound = match (open, scheduled) {
        (true, true) => "minecraft:block.eyeblossom.open",
        (true, false) => "minecraft:block.eyeblossom.open_long",
        (false, true) => "minecraft:block.eyeblossom.close",
        (false, false) => "minecraft:block.eyeblossom.close_long",
    };
    level.play_sound(None, pos, sound, 1.0, 1.0);
    if potted {
        return;
    }
    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, next);
    for y in -2..=2 {
        for z in -3..=3 {
            for x in -3..=3 {
                let at = BlockPos::new(pos.x + x, pos.y + y, pos.z + z);
                if level.block(at) == state {
                    let distance = f64::from(x * x + y * y + z * z).sqrt();
                    let delay = rng.between((5.0 * distance) as i64, (10.0 * distance) as i64);
                    level.schedule_tick(at, delay as u32);
                }
            }
        }
    }
}
