//! A harvest empties the block immediately. The game handles any disturbed bees.

use glowberry_data::{
    BlockState, ItemId, SoundEventId, block,
    property::{Direction, FACING, HONEY_LEVEL, LIT},
    tags,
};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos, Hand, Sound},
};

use crate::block::{
    Actor, Behaviour, BlockWorld, CauldronExchange, Effect, HeldItemChange, Rules, flags, relative,
};

pub(super) static HIVE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Hive,
    interact_item,
    ..Behaviour::HORIZONTAL_AWAY
};

pub(super) fn register(rules: &mut Rules) {
    let bottle = ItemId::from_name("minecraft:glass_bottle").unwrap();
    let honey = ItemId::from_name("minecraft:honey_bottle").unwrap();
    for block in [block::BEEHIVE, block::BEE_NEST] {
        for facing in [
            Direction::North,
            Direction::South,
            Direction::West,
            Direction::East,
        ] {
            let next = block.with(FACING, facing).unwrap();
            rules.register_cauldron_exchange(
                next.with(HONEY_LEVEL, 5).unwrap(),
                bottle,
                CauldronExchange {
                    next,
                    result: ItemStack::new(honey, 1, None),
                    sound: "minecraft:item.bottle.fill",
                    accepts: |_| true,
                    blocked_underwater: false,
                    fills_cauldron: false,
                },
            );
        }
    }
}

fn interact_item(
    level: &mut BlockWorld<'_>,
    BlockHit { pos, .. }: BlockHit,
    state: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    item: &ItemStack,
) -> bool {
    if item.is_empty() {
        return false;
    }
    let shear = item.item().name() == "minecraft:shears";
    let next = if shear && state.get(HONEY_LEVEL) == Some(5) {
        actor.used(level, item);
        level.play_sound_at(
            None,
            actor.position,
            SoundEventId::from_name("minecraft:block.beehive.shear").unwrap(),
            Sound::BLOCKS,
            1.,
            1.,
        );
        drop_combs(level, pos);
        state.with(HONEY_LEVEL, 0).unwrap()
    } else if let Some(row) = level.rules.cauldron_exchange(state, item.item())
        && (row.accepts)(item)
    {
        actor.used(level, item);
        level.effects.push(Effect::ChangeHeldItem {
            entity_id: actor.entity_id,
            hand,
            change: HeldItemChange::Exchange {
                result: row.result.clone(),
                duplicate_in_creative: true,
            },
        });
        level.play_sound_at(
            Some(actor.entity_id),
            actor.position,
            SoundEventId::from_name(row.sound).unwrap(),
            Sound::BLOCKS,
            1.,
            1.,
        );
        row.next
    } else {
        return false;
    };
    if shear {
        level.emit_game_event(pos, glowberry_data::game_event::SHEAR, state);
    } else {
        level.emit_game_event(pos, glowberry_data::game_event::FLUID_PICKUP, state);
    }
    harvest(level, pos, next, Some((actor.entity_id, hand)), shear);
    true
}

pub(super) fn harvest(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    next: BlockState,
    actor: Option<(i32, Hand)>,
    shear: bool,
) {
    let smoked = actor.is_some() && smoked(level, pos);
    level.set_block(pos, next, flags::DEFAULT);
    level.effects.push(Effect::HarvestHive {
        pos,
        actor,
        shear,
        smoked,
    });
}

pub(super) fn shear_combs(level: &mut BlockWorld<'_>, pos: BlockPos) {
    level.play_sound(None, pos, "minecraft:block.beehive.shear", 1.0, 1.0);
    drop_combs(level, pos);
}

fn drop_combs(level: &mut BlockWorld<'_>, pos: BlockPos) {
    level.effects.push(Effect::DropItem {
        pos,
        stack: ItemStack::new(ItemId::from_name("minecraft:honeycomb").unwrap(), 3, None),
    });
}

pub(crate) fn smoked(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    smoke_from(pos, |at| level.block(at))
}

pub(crate) fn smoke_from(mut pos: BlockPos, block: impl Fn(BlockPos) -> BlockState) -> bool {
    let lit = |state: BlockState| {
        tags::block::CAMPFIRES.contains(state.block().0) && state.get(LIT) == Some(true)
    };
    for _ in 0..5 {
        pos = relative(pos, Direction::Down);
        let state = block(pos);
        if lit(state) {
            return true;
        }
        // A cover directly over the fire still lets the smoke through.
        if super::blocks_centre(pos, state) {
            return lit(block(relative(pos, Direction::Down)));
        }
    }
    false
}
