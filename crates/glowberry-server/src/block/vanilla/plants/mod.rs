//! Plant growth, harvesting and support checks.

use glowberry_data::{
    BlockId, BlockState, block,
    property::{AGE, BOTTOM, Direction},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{Behaviour, BlockWorld, has, set};
use crate::block::{HORIZONTAL, UseResult, flags, relative};

// Order used by the random horizontal direction draws.
const COMPASS: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

fn offset(pos: BlockPos, x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(pos.x + x, pos.y + y, pos.z + z)
}

// Mushrooms and climbing vines share the same local density limit.
fn crowded(level: &BlockWorld<'_>, pos: BlockPos, kind: BlockId) -> bool {
    let mut count = 0;
    for y in -1..=1 {
        for z in -4..=4 {
            for x in -4..=4 {
                if level.block(offset(pos, x, y, z)).block() == kind {
                    count += 1;
                    if count == 5 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn below(level: &BlockWorld<'_>, pos: BlockPos) -> BlockState {
    level.block(relative(pos, Direction::Down))
}

pub(super) use glowberry_block_updates::block::vanilla::{face_name, holds, survives};

macro_rules! tag {
    ($name:ident, $state:expr) => {
        has(glowberry_data::tags::block::$name, $state)
    };
}

mod aquatic;
pub(super) use aquatic::underwater;
pub(super) mod berries;
pub(super) mod blossom;
pub(super) mod chorus;
pub(super) mod columns;
mod crops;
pub(crate) use crops::bee_growth;
mod dripleaf;
pub(super) mod faces;
mod plot;
pub(super) mod surface;
pub(in crate::block::vanilla) use surface::fertilise as feed_plant;
#[cfg(test)]
mod tests;
pub(super) mod trees;

use glowberry_block_updates::block::vanilla::plants::upper;
pub(super) use trees::fertilise;

fn grow_one(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    state
        .get(AGE)
        .and_then(|age| state.with(AGE, age + 1))
        .is_some_and(|next| level.set_block(pos, next, flags::SEND))
}

fn fertilise_one(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" || !grow_one(level, pos, state) {
        return None;
    }
    Some(meal_used(level, pos))
}

fn meal_used(level: &mut BlockWorld<'_>, pos: BlockPos) -> UseResult {
    level.level_event(None, 1505, pos, if level.dispensing_meal { 15 } else { 0 });
    UseResult::Consumed
}

fn grow_carpet(level: &mut BlockWorld<'_>, pos: BlockPos, base: BlockState) -> bool {
    if base.get(BOTTOM) != Some(true) || pos.y >= level.max_y() {
        return false;
    }
    let above = relative(pos, Direction::Up);
    let old = level.block(above);
    let mut top = if old.block() == base.block() && old.get(BOTTOM) == Some(false) {
        old
    } else if old.data().is_replaceable() {
        set(block::PALE_MOSS_CARPET, BOTTOM, false)
    } else {
        return false;
    };
    // Grow all the missing faces together. The shape update below turns
    // the matching low sides into tall ones.
    let mut grew = false;
    for side in HORIZONTAL {
        let name = face_name(side);
        if base.get_str(name) == Some("low") && faces::wall_attaches(level, above, side) {
            top = top.with_str(name, "low").unwrap();
            grew = true;
        }
    }
    grew && level.set_block(above, top, flags::DEFAULT)
}

#[cfg(test)]
pub(crate) fn grow_test_tree(
    level: &mut BlockWorld<'_>,
    at: BlockPos,
    tree: &glowberry_features::feature::Feature,
    seed: i64,
) {
    plot::Plot::new(level).grow(
        tree,
        &mut glowberry_features::random::FeatureRandom::new(seed),
        &[at],
    );
}

pub(in crate::block::vanilla) static CROP: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Crop,
    random_tick: crops::tick,
    use_item: crops::fertilise,
    ..Behaviour::CROP
};
pub(in crate::block::vanilla) static STEM: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Stem,
    random_tick: crops::stem_tick,
    use_item: crops::fertilise,
    ..Behaviour::STEM
};
pub(in crate::block::vanilla) static PITCHER_CROP: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::PitcherCrop,
    random_tick: crops::tick,
    use_item: crops::fertilise,
    ..Behaviour::PITCHER_CROP
};
pub(in crate::block::vanilla) static FUNGUS: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Fungus,
    use_item: fertilise,
    ..Behaviour::FUNGUS
};
pub(in crate::block::vanilla) static MUSHROOM: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Mushroom,
    use_item: fertilise,
    random_tick: |level, pos, state, rng| trees::spread(level, pos, state, rng.next_u64() as i64),
    ..Behaviour::MUSHROOM
};
pub(in crate::block::vanilla) static NETHER_WART: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::NetherWart,
    random_tick: |level, pos, state, rng| {
        if rng.below(10) == 0 {
            grow_one(level, pos, state);
        }
    },
    ..Behaviour::NETHER_WART
};
pub(in crate::block::vanilla) static COCOA: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Cocoa,
    random_tick: |level, pos, state, rng| {
        if rng.below(5) == 0 {
            grow_one(level, pos, state);
        }
    },
    use_item: fertilise_one,
    ..Behaviour::COCOA
};
pub(in crate::block::vanilla) static MANGROVE_PROPAGULE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::MangrovePropagule,
    use_item: fertilise,
    random_tick: trees::tick,
    ..Behaviour::MANGROVE_PROPAGULE
};
pub(in crate::block::vanilla) static SEAGRASS: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Seagrass,
    use_item: aquatic::fertilise,
    ..Behaviour::SEAGRASS
};
pub(in crate::block::vanilla) static SEA_PICKLE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::SeaPickle,
    use_item: aquatic::fertilise,
    ..Behaviour::SEA_PICKLE
};
pub(in crate::block::vanilla) static SMALL_DRIPLEAF: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::SmallDripleaf,
    use_item: feed_plant,
    ..Behaviour::SMALL_DRIPLEAF
};
pub(in crate::block::vanilla) static BIG_DRIPLEAF: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::BigDripleaf,
    use_item: feed_plant,
    ..Behaviour::BIG_DRIPLEAF
};
pub(in crate::block::vanilla) static BIG_DRIPLEAF_STEM: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::BigDripleafStem,
    use_item: feed_plant,
    ..Behaviour::BIG_DRIPLEAF_STEM
};
pub(in crate::block::vanilla) static PALE_MOSS_CARPET: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::PaleMossCarpet,
    use_item: feed_plant,
    ..Behaviour::PALE_MOSS_CARPET
};
pub(in crate::block::vanilla) static DRY_GRASS: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::DryGrass,
    use_item: feed_plant,
    ..Behaviour::DRY_GRASS
};

pub(super) static FLOWER_BED: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::FlowerBed,
    use_item: feed_plant,
    ..Behaviour::FLOWER_BED
};
