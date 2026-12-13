//! Picking berries leaves the plant in place. Bone meal gets the click only
//! while there is still something to grow.

use glowberry_data::{
    Aabb, ItemId, block,
    property::{AGE, BERRIES, Direction},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{Behaviour, BlockWorld, fertilise_one, flags, grow_one, meal_used, relative, set};
use crate::block::{Effect, InsideAction, InsideEffect};

pub(in crate::block) static BUSH: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| {
        if rng.below(5) == 0 && level.brightness(relative(pos, Direction::Up)) >= 9 {
            grow_one(level, pos, state);
        }
    },
    use_item: fertilise_one,
    interact_item: |level, pos, state, _, _, item| {
        let age = state.get(AGE).unwrap();
        if age < 2 || (age == 2 && item.item().name() == "minecraft:bone_meal") {
            return false;
        }
        if age == 3 {
            drop_berries(level, pos, "sweet_berries", 1);
        }
        let count = level.world_mut().map_or(1, |w| 1 + w.rng.below(2) as i32);
        drop_berries(level, pos, "sweet_berries", count);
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

fn drop_berries(level: &mut BlockWorld<'_>, pos: BlockPos, item: &str, count: i32) {
    if level
        .world()
        .is_some_and(|w| !w.game_rules().get_bool("minecraft:block_drops", true))
    {
        return;
    }
    level.effects.push(Effect::DropItem {
        pos,
        stack: ItemStack::new(ItemId::from_name(item).unwrap(), count, None),
    });
}

pub(super) static VINE: Behaviour = Behaviour {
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

pub(super) static VINE_BODY: Behaviour = Behaviour {
    interact: |level, pos, state, _| {
        if state.get(BERRIES) != Some(true) {
            return false;
        }
        drop_berries(level, pos, "glow_berries", 1);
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
    ..super::columns::GROWING_COLUMN
};
