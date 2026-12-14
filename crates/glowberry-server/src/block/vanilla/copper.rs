//! The finish is part of the block id. Weathering needs no per-position data.

use glowberry_data::{
    BlockState, block,
    property::{
        CHEST_TYPE, COPPER_GOLEM_POSE, ChestHalf, CopperGolemPose, DOUBLE_BLOCK_HALF, FACING, LIT,
        POWERED, TallHalf,
    },
    tags,
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use glowberry_terrain::random::Rng as _;

use super::{Actor, Behaviour, BlockWorld, HORIZONTAL_AWAY, UseResult, flags, set};
use crate::{block::Effect, container::resolve_chest_pair, rng::Rng};

pub(in crate::block) fn tick(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    rng: &mut Rng,
) {
    let Some(age @ 0..=2) = state.copper_finish() else {
        return;
    };
    // The other half changes with its partner through the shape update.
    if state.get(DOUBLE_BLOCK_HALF) == Some(TallHalf::Upper)
        || state.get(CHEST_TYPE) == Some(ChestHalf::Right)
    {
        return;
    }
    let mut roll = |level: &mut BlockWorld<'_>| {
        level
            .block_random()
            .map_or_else(|| rng.next_f32(), |r| r.next_float())
    };
    if roll(level) >= 0.05688889 {
        return;
    }
    // Count bare copper within four steps along the axes. A younger
    // neighbour prevents the change, including one from another family.
    let mut older = 1;
    let mut total = 1;
    for x in -4i32..=4 {
        let width = 4 - x.abs();
        for y in -width..=width {
            let depth = width - y.abs();
            for z in -depth..=depth {
                if x == 0 && y == 0 && z == 0 {
                    continue;
                }
                let at = BlockPos::new(pos.x + x, pos.y + y, pos.z + z);
                if let Some(other @ 0..=3) = level.block(at).copper_finish() {
                    if other < age {
                        return;
                    }
                    total += 1;
                    older += i32::from(other > age);
                }
            }
        }
    }
    let fraction = older as f32 / total as f32;
    let chance = fraction * fraction * if age == 0 { 0.75 } else { 1.0 };
    if roll(level) < chance {
        level.set_block(
            pos,
            state.with_copper_finish(age + 1).unwrap(),
            flags::DEFAULT,
        );
    }
}

pub(super) fn tool(
    level: &mut BlockWorld<'_>,
    actor: Option<&Actor<'_>>,
    item: &ItemStack,
    pos: BlockPos,
    state: BlockState,
) -> Option<UseResult> {
    let finish = state.copper_finish()?;
    let (next, event, axe_sound) = if item.item().name() == "minecraft:honeycomb" && finish < 4 {
        (finish + 4, 3003, None)
    } else if tags::item::AXES.contains(item.item().0) {
        if finish == 0 {
            if !tags::block::COPPER_GOLEM_STATUES.contains(state.block().0) {
                return None;
            }
            level.effects.push(Effect::CopperGolem { pos });
            return Some(UseResult::WoreTool);
        }
        if finish >= 4 {
            (finish - 4, 3004, Some("minecraft:item.axe.wax_off"))
        } else {
            (finish - 1, 3005, Some("minecraft:item.axe.scrape"))
        }
    } else {
        return None;
    };
    level.set_block(pos, state.with_copper_finish(next).unwrap(), flags::DEFAULT);
    if let Some(sound) = axe_sound {
        level.play_sound(actor.map(|a| a.entity_id), pos, sound, 1.0, 1.0);
    }
    let (right, left) = resolve_chest_pair(pos, |at| level.block(at));
    let partner = left.map(|left| if pos == right { left } else { right });
    for at in std::iter::once(pos).chain(partner) {
        if actor.is_none() {
            level.play_sound(None, pos, "minecraft:item.honeycomb.wax_on", 1.0, 1.0);
        }
        level.level_event(None, event, at, 0);
        if axe_sound.is_none() && actor.is_some() {
            // Both wax sounds originate at the clicked half.
            level.play_sound(None, pos, "minecraft:item.honeycomb.wax_on", 1.0, 1.0);
        }
    }
    Some(if axe_sound.is_some() {
        UseResult::WoreTool
    } else {
        UseResult::Consumed
    })
}

/// The first flash cleans the contact block. Each subsequent walk removes
/// one stage per visit, and can return to a block it already cleaned.
pub(crate) fn strike(level: &mut BlockWorld<'_>, pos: BlockPos) {
    let state = level.block(pos);
    if matches!(state.copper_finish(), Some(1..=3)) {
        level.set_block(pos, state.with_copper_finish(0).unwrap(), flags::DEFAULT);
    }
    let Some(random) = level.block_random() else {
        return;
    };
    let walks = 3 + random.next_int_below(3);
    for _ in 0..walks {
        let mut from = pos;
        let steps = 1 + level.block_random().unwrap().next_int_below(8);
        for _ in 0..steps {
            let Some((at, state, age)) = (0..10).find_map(|_| {
                let random = level.block_random().unwrap();
                let mut offset = || random.next_int_below(3) - 1;
                let at = BlockPos::new(from.x + offset(), from.y + offset(), from.z + offset());
                let state = level.block(at);
                let age = state.copper_finish()?;
                (age < 4).then_some((at, state, age))
            }) else {
                break;
            };
            if age > 0 {
                level.set_block(
                    at,
                    state.with_copper_finish(age - 1).unwrap(),
                    flags::DEFAULT,
                );
            }
            level.level_event(None, 3002, at, -1);
            from = at;
        }
    }
}

pub(super) static BULB: Behaviour = Behaviour {
    on_write: |level, pos, state, old| {
        if old.block() != state.block() {
            power(level, pos, state);
        }
    },
    neighbour_changed: power,
    ..Behaviour::DEFAULT
};

fn power(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let powered = level.is_powered(pos);
    if state.get(POWERED) == Some(powered) {
        return;
    }
    let mut next = set(state, POWERED, powered);
    if powered {
        let lit = state.get(LIT) != Some(true);
        next = set(next, LIT, lit);
        let sound = if lit {
            "minecraft:block.copper_bulb.turn_on"
        } else {
            "minecraft:block.copper_bulb.turn_off"
        };
        level.play_sound(None, pos, sound, 1.0, 1.0);
    }
    level.set_block(pos, next, flags::DEFAULT);
}

pub(super) static STATUE: Behaviour = Behaviour {
    interact: |level, pos, state, actor| {
        if !actor.main_hand.is_empty() || !actor.may_build {
            return false;
        }
        let pose = match state.get(COPPER_GOLEM_POSE).unwrap() {
            CopperGolemPose::Standing => CopperGolemPose::Sitting,
            CopperGolemPose::Sitting => CopperGolemPose::Running,
            CopperGolemPose::Running => CopperGolemPose::Star,
            CopperGolemPose::Star => CopperGolemPose::Standing,
        };
        level.set_block(pos, set(state, COPPER_GOLEM_POSE, pose), flags::DEFAULT);
        true
    },
    comparator_output: |_, _, state| state.get(COPPER_GOLEM_POSE).unwrap() as u8 + 1,
    ..HORIZONTAL_AWAY
};

pub(super) static PUMPKIN: Behaviour = Behaviour {
    on_write: |level, pos, state, old| {
        if state.block() != old.block() {
            let base = BlockPos::new(pos.x, pos.y - 1, pos.z);
            if tags::block::COPPER.contains(level.block(base).block().0) {
                level.effects.push(Effect::CopperGolem { pos: base });
            }
        }
    },
    ..HORIZONTAL_AWAY
};

pub(crate) fn constructed_chest(state: BlockState, pumpkin: BlockState) -> Option<BlockState> {
    if !tags::block::COPPER.contains(state.block().0)
        || ![block::CARVED_PUMPKIN.block(), block::JACK_O_LANTERN.block()]
            .contains(&pumpkin.block())
    {
        return None;
    }
    block::COPPER_CHEST
        .with_copper_finish(state.copper_finish()?)?
        .with(FACING, pumpkin.get(FACING)?)
}
