//! Plants that grow in one direction and keep their support across segments.

use glowberry_data::{
    BlockState, block,
    property::{AGE, Direction, LEAVES, Leaves, STAGE},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{Behaviour, BlockWorld, flags, meal_used, set, survives};
use crate::{
    block::{UseResult, relative},
    rng::Rng,
};
fn height(level: &BlockWorld<'_>, mut pos: BlockPos, cap: u8) -> u8 {
    let kind = level.block(pos).block();
    for n in 1..cap {
        pos.y -= 1;
        if level.block(pos).block() != kind {
            return n;
        }
    }
    cap
}

fn cane_or_cactus(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, rng: &mut Rng) {
    let above = relative(pos, Direction::Up);
    if above.y > level.max_y() || !level.block(above).data().is_air() {
        return;
    }
    let tall = height(level, pos, 3) == 3;
    let cactus = state.block() == block::CACTUS.block();
    if tall && !cactus {
        return;
    }
    match state.get(AGE).unwrap() {
        15 => {
            let fresh = state.block().default_state();
            if !tall && level.set_block(above, fresh, flags::DEFAULT) {
                level.set_block(pos, fresh, flags::SEND);
                if cactus && !survives(level, above, fresh) {
                    level.schedule_tick(above, 1);
                }
            }
        }
        age => {
            // A three-block cactus can still age and flower.
            if cactus && age == 8 && rng.below(if tall { 4 } else { 10 }) == 0 {
                level.set_block(above, block::CACTUS_FLOWER, flags::DEFAULT);
            }
            super::grow_one(level, pos, state);
        }
    }
}

fn bamboo_tick(level: &mut BlockWorld<'_>, pos: BlockPos, _: BlockState, rng: &mut Rng) {
    let next = relative(pos, Direction::Up);
    if rng.below(3) == 0 && level.block(next).data().is_air() && level.brightness(next) >= 9 {
        let size = height(level, pos, 16);
        extend_bamboo(level, pos, size, size >= 11 && rng.below(4) == 0);
    }
}

fn bamboo_meal(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" {
        return None;
    }
    let mut tip = pos;
    while tip.y - pos.y < 16
        && level.block(relative(tip, Direction::Up)).block() == block::BAMBOO.block()
    {
        tip.y += 1;
    }
    let size = height(level, tip, 16);
    let gain = if state == block::BAMBOO_SAPLING {
        1
    } else {
        1 + level.world_mut()?.rng.below(2) as u8
    };
    for n in size..size + gain {
        let stop = n >= 11 && level.world_mut()?.rng.below(4) == 0;
        if !extend_bamboo(level, tip, n, stop) {
            if n == size {
                return None;
            }
            break;
        }
        tip.y += 1;
    }
    Some(meal_used(level, pos))
}

fn extend_bamboo(level: &mut BlockWorld<'_>, tip: BlockPos, size: u8, stop: bool) -> bool {
    let state = level.block(tip);
    let next = relative(tip, Direction::Up);
    if size >= 16
        || state.get(STAGE) == Some(1)
        || next.y > level.max_y()
        || !level.block(next).data().is_air()
    {
        return false;
    }
    let below_tip = relative(tip, Direction::Down);
    let previous = level.block(below_tip);
    let lush = previous
        .get(LEAVES)
        .is_some_and(|leaves| leaves != Leaves::None);
    let thick = size >= 3 || state.get(AGE) == Some(1);
    let stalk = set(block::BAMBOO, AGE, u8::from(thick));
    let leafy = set(
        stalk,
        LEAVES,
        if lush { Leaves::Large } else { Leaves::Small },
    );
    let top = set(leafy, STAGE, u8::from(stop || size == 15));
    if !level.set_block(next, top, flags::DEFAULT) {
        return false;
    }
    // As the crown moves up, the former top keeps its leaves, then
    // one layer of small leaves follows and the rest of the stalk is bare.
    if lush && size >= 3 {
        for (at, leaves) in [
            (below_tip, Leaves::Small),
            (relative(below_tip, Direction::Down), Leaves::None),
        ] {
            let segment = level.block(at);
            if segment.get(LEAVES) != Some(leaves) {
                level.set_block(at, set(segment, LEAVES, leaves), flags::DEFAULT);
            }
        }
    }
    true
}

fn extend_kelp(level: &mut BlockWorld<'_>, tip: BlockPos, state: BlockState) -> bool {
    let next = relative(tip, Direction::Up);
    if level.block(next).block() != block::WATER.block() {
        return false;
    }
    let age = (state.get(AGE).unwrap() + 1).min(25);
    level.set_block(next, set(state, AGE, age), flags::DEFAULT)
}

pub(in crate::block::vanilla) static KELP: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Kelp,
    random_tick: |level, pos, state, rng| {
        if state.get(AGE).unwrap() < 25 && rng.below(100) < 14 {
            extend_kelp(level, pos, state);
        }
    },
    ..KELP_BODY
};

pub(in crate::block::vanilla) static KELP_BODY: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::KelpBody,
    use_item: |level, pos, _, item| {
        if item.item().name() != "minecraft:bone_meal" {
            return None;
        }
        let mut tip = pos;
        while level.block(tip) == block::KELP_PLANT && tip.y < level.max_y() {
            tip.y += 1;
        }
        let state = level.block(tip);
        (state.block() == block::KELP.block() && extend_kelp(level, tip, state))
            .then(|| meal_used(level, pos))
    },
    ..Behaviour::GROWING_COLUMN
};

pub(in crate::block::vanilla) static NETHER_STEM: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::NetherStem,
    use_item: super::feed_plant,
    ..Behaviour::GROWING_COLUMN
};

pub(in crate::block::vanilla) static NETHER_TIP: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::NetherTip,
    random_tick: |level, pos, state, rng| {
        if state.get(AGE).unwrap() < 25 && rng.next_f32() < 0.1 {
            extend_vine(level, pos, state, 1);
        }
    },
    ..NETHER_STEM
};

pub(super) fn grow_vine(
    level: &mut BlockWorld<'_>,
    mut pos: BlockPos,
    state: BlockState,
    random: &mut glowberry_features::random::FeatureRandom,
) -> bool {
    let column = Column::of(state);
    while level.block(pos) == column.stem {
        pos = relative(pos, column.growth());
    }
    let tip = level.block(pos);
    if tip.block() != column.tip.block() {
        return false;
    }
    let mut gain = 0;
    let mut chance = 1.0;
    while random.next_f64() < chance {
        gain += 1;
        chance *= 0.826;
    }
    extend_vine(level, pos, tip, gain)
}

fn extend_vine(
    level: &mut BlockWorld<'_>,
    mut pos: BlockPos,
    mut tip: BlockState,
    gain: usize,
) -> bool {
    let direction = Column::of(tip).growth();
    for i in 0..gain {
        pos = relative(pos, direction);
        tip = set(tip, AGE, (tip.get(AGE).unwrap() + 1).min(25));
        if !level.block(pos).data().is_air() || !level.set_block(pos, tip, flags::DEFAULT) {
            return i != 0;
        }
    }
    true
}

use glowberry_block_updates::block::vanilla::plants::columns::Column;

pub(in crate::block::vanilla) static SUGAR_CANE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::SugarCane,
    random_tick: cane_or_cactus,
    ..Behaviour::SUGAR_CANE
};
pub(in crate::block::vanilla) static CACTUS: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Cactus,
    random_tick: cane_or_cactus,
    ..Behaviour::CACTUS
};
pub(in crate::block::vanilla) static BAMBOO: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Bamboo,
    random_tick: bamboo_tick,
    use_item: bamboo_meal,
    ..Behaviour::BAMBOO
};
pub(in crate::block::vanilla) static BAMBOO_SAPLING: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::BambooSapling,
    random_tick: bamboo_tick,
    use_item: bamboo_meal,
    ..Behaviour::BAMBOO_SAPLING
};
