//! A direct click grows the plant. On a sturdy face the meal instead
//! scatters vegetation into the adjacent water and the pool around it.

use glowberry_data::{
    BlockId, BlockState, TagKey, block,
    property::{DOUBLE_BLOCK_HALF, Direction, FACING, PICKLES, TallHalf, WATERLOGGED},
    tags,
};
use glowberry_features::random::CarverRandom;
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos},
};

use super::{BlockWorld, UseResult, below, flags, has, meal_used, offset, relative, set, survives};
use crate::block::{DirectionExt, Support, is_full_block};

pub(super) fn fertilise(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" {
        return None;
    }
    let seed = level.world_mut()?.rng.next_u64() as i64;
    grow(level, pos, state, seed).then(|| meal_used(level, pos))
}

pub(super) fn grow(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    seed: i64,
) -> bool {
    if state == block::SEAGRASS {
        tall(level, pos, None)
    } else if state.block() == block::SEA_PICKLE.block()
        && state.get(WATERLOGGED) == Some(true)
        && tag!(CORAL_BLOCKS, below(level, pos))
    {
        pickles(level, pos, seed);
        true
    } else {
        false
    }
}

fn tall(level: &mut BlockWorld<'_>, pos: BlockPos, roll: Option<&mut CarverRandom>) -> bool {
    let above = relative(pos, Direction::Up);
    if level.block(above).block() != block::WATER.block()
        || roll.is_some_and(|random| random.below(10) != 0)
    {
        return false;
    }
    let upper = set(block::TALL_SEAGRASS, DOUBLE_BLOCK_HALF, TallHalf::Upper);
    level.set_block(pos, block::TALL_SEAGRASS, flags::SEND);
    level.set_block(above, upper, flags::SEND);
    true
}

fn pickles(level: &mut BlockWorld<'_>, pos: BlockPos, seed: i64) {
    let mut random = CarverRandom::new(seed);
    // The probe sees two rolls per column in a diamond, skipping the parent.
    for x in -2i32..=2 {
        let width = 2 - x.abs();
        for z in -width..=width {
            for y in [-1, 0] {
                let at = offset(pos, x, y, z);
                if at != pos
                    && random.below(6) == 0
                    && level.block(at).block() == block::WATER.block()
                    && tag!(CORAL_BLOCKS, below(level, at))
                {
                    let count = random.between(1, 4) as u8;
                    level.set_block(at, set(block::SEA_PICKLE, PICKLES, count), flags::DEFAULT);
                }
            }
        }
    }
    level.set_block(pos, set(block::SEA_PICKLE, PICKLES, 4), flags::DEFAULT);
}

pub(in crate::block::vanilla) fn underwater(
    level: &mut BlockWorld<'_>,
    hit: BlockHit,
    state: BlockState,
) -> Option<UseResult> {
    let pos = relative(hit.pos, hit.face);
    if !can_scatter(level, pos, hit.face, state) {
        return None;
    }
    let seed = level.world_mut()?.rng.next_u64() as i64;
    scatter(level, pos, hit.face, seed);
    Some(meal_used(level, pos))
}

pub(super) fn can_scatter(
    level: &BlockWorld<'_>,
    origin: BlockPos,
    face: Direction,
    support: BlockState,
) -> bool {
    full_water(level.block(origin)) && level.rules.face_supports(support, face, Support::Full)
}

fn full_water(state: BlockState) -> bool {
    state.block() == block::WATER.block() && state.data().fluid.amount() == 8
}

fn choice(tag: TagKey, random: &mut CarverRandom) -> BlockState {
    let options = tag.ids();
    if options.is_empty() {
        return block::SEAGRASS;
    }
    BlockId(options[random.below(options.len() as i32) as usize]).default_state()
}

fn candidate(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    wall: Option<Direction>,
    random: &mut CarverRandom,
) -> BlockState {
    let biome = level.blocks().biome([pos.x, pos.y, pos.z]);
    if !tags::worldgen_biome::PRODUCES_CORALS_FROM_BONEMEAL.contains(biome) {
        return block::SEAGRASS;
    }
    let mut plant = if let Some(face) = wall {
        set(choice(tags::block::WALL_CORALS, random), FACING, face)
    } else if random.below(4) == 0 {
        choice(tags::block::UNDERWATER_BONEMEALS, random)
    } else {
        block::SEAGRASS
    };
    if tag!(WALL_CORALS, plant) {
        for _ in 0..4 {
            if survives(level, pos, plant) {
                break;
            }
            let face = super::COMPASS[random.below(4) as usize];
            plant = set(plant, FACING, face);
        }
    }
    plant
}

pub(super) fn scatter(level: &mut BlockWorld<'_>, origin: BlockPos, face: Direction, seed: i64) {
    let mut random = CarverRandom::new(seed);
    'walk: for attempt in 0..128 {
        let mut pos = origin;
        for _ in 0..attempt / 16 {
            pos = offset(
                pos,
                random.between(-1, 1),
                random.between(-1, 1) * random.below(3) / 2,
                random.between(-1, 1),
            );
            let boxes = level.block(pos).data().collision.boxes();
            if is_full_block(boxes) {
                continue 'walk;
            }
        }
        let wall = (attempt == 0 && face.is_horizontal()).then_some(face);
        let plant = candidate(level, pos, wall, &mut random);
        if survives(level, pos, plant) {
            let here = level.block(pos);
            if full_water(here) {
                level.set_block(pos, plant, flags::DEFAULT);
            } else if here == block::SEAGRASS {
                tall(level, pos, Some(&mut random));
            }
        }
    }
}
