//! Picking berries leaves the plant in place. Bone meal gets the click only
//! while there is still something to grow.

use super::super::interactions::{harvest, harvested};
use glowberry_data::{
    Aabb, block,
    property::{AGE, BERRIES, Direction},
};

use super::{Behaviour, fertilise_one, flags, grow_one, meal_used, relative, set};
use crate::block::{BlockWorld, InsideAction, InsideEffect};
use glowberry_data::BlockState;
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use smallvec::SmallVec;

const BUSH_TABLE: &str = "minecraft:harvest/sweet_berry_bush";

/// What an animal gets from a bush it is about to strip.
pub(crate) fn bush_berries(level: &mut BlockWorld<'_>, pos: BlockPos) -> SmallVec<[ItemStack; 2]> {
    harvested(level, pos, &ItemStack::EMPTY, BUSH_TABLE)
}

/// Strips a plant for an animal. What grew on a vine falls to the ground.
pub(crate) fn strip_berries(level: &mut BlockWorld<'_>, pos: BlockPos) {
    let state = level.block(pos);
    if state.block() == block::SWEET_BERRY_BUSH.block() {
        strip(level, pos, set(state, AGE, 1));
    } else {
        pick_vine(level, pos, state, &ItemStack::EMPTY);
    }
}

fn strip(level: &mut BlockWorld<'_>, pos: BlockPos, bare: BlockState) {
    level.set_block(pos, bare, flags::SEND);
    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, bare);
}

fn pick_vine(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    tool: &ItemStack,
) -> bool {
    if state.get(BERRIES) != Some(true) {
        return false;
    }
    harvest(level, pos, tool, "minecraft:harvest/cave_vine");
    level.play_sound(
        None,
        pos,
        "minecraft:block.cave_vines.pick_berries",
        1.0,
        1.0,
    );
    strip(level, pos, set(state, BERRIES, false));
    true
}

pub(in crate::block) static BUSH: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Bush,
    random_tick: |level, pos, state, rng| {
        if rng.below(5) == 0 && level.brightness(relative(pos, Direction::Up)) >= 9 {
            grow_one(level, pos, state);
        }
    },
    use_item: fertilise_one,
    interact: |level, pos, state, actor| {
        let item = actor.main_hand;
        let age = state.get(AGE).unwrap();
        if age < 2 || (age == 2 && item.item().name() == "minecraft:bone_meal") {
            return false;
        }
        harvest(level, pos, item, BUSH_TABLE);
        level.play_sound(
            None,
            pos,
            "minecraft:block.sweet_berry_bush.pick_berries",
            1.0,
            1.0,
        );
        strip(level, pos, set(state, AGE, 1));
        true
    },
    interior_effect: Some(|state| {
        Some(InsideEffect {
            shape: Aabb {
                min: [0.0; 3],
                max: [1.0; 3],
            },
            action: InsideAction::BerryBush {
                prickly: state.get(AGE)? > 0,
            },
        })
    }),
    ..super::super::VEGETATION
};

pub(in crate::block::vanilla) static VINE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::CaveVines,
    random_tick: |level, pos, state, rng| {
        let below = relative(pos, Direction::Down);
        let age = state.get(AGE).unwrap();
        if age < 25 && rng.below(10) == 0 && level.block(below).data().is_air() {
            let tip = set(block::CAVE_VINES, AGE, age + 1);
            level.set_block(
                below,
                set(tip, BERRIES, rng.below(100) < 11),
                flags::DEFAULT,
            );
        }
    },
    ..VINE_BODY
};

pub(in crate::block::vanilla) static VINE_BODY: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::CaveVinesBody,
    interact: |level, pos, state, actor| pick_vine(level, pos, state, actor.main_hand),
    use_item: |level, pos, state, item| {
        if item.item().name() != "minecraft:bone_meal" || state.get(BERRIES)? {
            return None;
        }
        level.set_block(pos, set(state, BERRIES, true), flags::SEND);
        Some(meal_used(level, pos))
    },
    generation: Some(&Behaviour {
        reshape: |level, change| {
            use glowberry_terrain::random::{Legacy, Rng, hash::block_seed};

            if change.direction != Direction::Down
                || change.state.block() != block::CAVE_VINES_PLANT.block()
                || change.neighbour.block() == block::CAVE_VINES.block()
                || change.neighbour.block() == block::CAVE_VINES_PLANT.block()
            {
                return change.state;
            }
            // A marked fluid can take the tip. Vanilla rolls a fresh age
            // even on the same seed. Keep the roll local to the exposed tip.
            let BlockPos { x, y, z } = change.pos;
            let seed = level.world().map_or(0, |world| world.seed());
            let age = Legacy::new(seed ^ block_seed(x, y, z)).next_int_below(25);
            let tip = set(block::CAVE_VINES, AGE, age as u8);
            set(tip, BERRIES, change.state.get(BERRIES).unwrap())
        },
        ..Behaviour::DEFAULT
    }),
    ..Behaviour::GROWING_COLUMN
};
