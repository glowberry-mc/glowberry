//! Picking berries leaves the plant in place. Bone meal gets the click only
//! while there is still something to grow.

use super::super::interactions::harvest;
use glowberry_data::{
    Aabb, block,
    property::{AGE, BERRIES, Direction},
};

use super::{Behaviour, fertilise_one, flags, grow_one, meal_used, relative, set};
use crate::block::{InsideAction, InsideEffect};

pub(in crate::block) static BUSH: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Bush,
    random_tick: |level, pos, state, rng| {
        if rng.below(5) == 0 && level.brightness(relative(pos, Direction::Up)) >= 9 {
            grow_one(level, pos, state);
        }
    },
    use_item: fertilise_one,
    interact_item: |level, hit, state, _, _, item| {
        let pos = hit.pos;
        let age = state.get(AGE).unwrap();
        if age < 2 || (age == 2 && item.item().name() == "minecraft:bone_meal") {
            return false;
        }
        harvest(level, pos, item, "minecraft:harvest/sweet_berry_bush", pos);
        level.play_sound(
            None,
            pos,
            "minecraft:block.sweet_berry_bush.pick_berries",
            1.0,
            1.0,
        );
        level.set_block(pos, set(state, AGE, 1), flags::SEND);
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
    interact: |level, pos, state, actor| {
        if state.get(BERRIES) != Some(true) {
            return false;
        }
        harvest(
            level,
            pos,
            actor.main_hand,
            "minecraft:harvest/cave_vine",
            pos,
        );
        level.play_sound(
            None,
            pos,
            "minecraft:block.cave_vines.pick_berries",
            1.0,
            1.0,
        );
        level.set_block(pos, set(state, BERRIES, false), flags::SEND);
        true
    },
    use_item: |level, pos, state, item| {
        if item.item().name() != "minecraft:bone_meal" || state.get(BERRIES)? {
            return None;
        }
        level.set_block(pos, set(state, BERRIES, true), flags::SEND);
        Some(meal_used(level, pos))
    },
    ..Behaviour::GROWING_COLUMN
};
