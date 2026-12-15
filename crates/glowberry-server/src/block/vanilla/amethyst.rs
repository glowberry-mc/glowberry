//! Each successful tick tries one face, even if that face is blocked.

use glowberry_data::{
    block,
    property::{FACING, WATERLOGGED},
};
use glowberry_features::random::FeatureRandom;
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};

use super::{Behaviour, BlockWorld, flags, relative, set};

pub(super) static BUDDING: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Budding,
    random_tick: |level, pos, _, rng| grow(level, pos, rng.next_u64() as i64),
    ..Behaviour::DEFAULT
};

pub(super) fn grow(level: &mut BlockWorld<'_>, pos: BlockPos, seed: i64) {
    let mut random = FeatureRandom::new(seed);
    if random.below(5) != 0 {
        return;
    }
    let face = DIRECTIONS_3D[random.below(6) as usize];
    let at = relative(pos, face);
    let old = level.block(at);
    let next = if old.get(FACING) == Some(face) {
        match old.block().default_state() {
            block::SMALL_AMETHYST_BUD => block::MEDIUM_AMETHYST_BUD,
            block::MEDIUM_AMETHYST_BUD => block::LARGE_AMETHYST_BUD,
            block::LARGE_AMETHYST_BUD => block::AMETHYST_CLUSTER,
            _ => return,
        }
    } else if (old.data().is_air() && old != block::VOID_AIR)
        || old.block() == block::WATER.block() && old.data().fluid.amount() == 8
    {
        block::SMALL_AMETHYST_BUD
    } else {
        return;
    };
    let bud = set(
        set(next, FACING, face),
        WATERLOGGED,
        level.is_water_source(at),
    );
    level.set_block(at, bud, flags::DEFAULT);
}
