//! Blocks that react to a right click. Levers and buttons switch, and a few
//! blocks cycle a setting. Containers, workstations and the rest whose
//! behaviour isn't built yet still take the click, so the held block isn't
//! placed against them, as in vanilla.

use glowberry_data::{
    BlockId, BlockState,
    property::{CHARGES, LEVEL},
};
use glowberry_protocol::packets::block::{BlockHit, BlockPos, Hand};

use crate::block::{Effect, HeldItemChange};

use super::{Actor, Behaviour, BlockWorld, Rules, flags, set};

fn use_respawn_block(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    _: BlockState,
    actor: &Actor<'_>,
) -> bool {
    level.effects.push(Effect::UseRespawnBlock {
        entity_id: actor.entity_id,
        pos,
    });
    true
}

pub(super) fn charge(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    let Some(charges @ 0..=3) = state.get(CHARGES) else {
        return false;
    };
    let charged = set(state, CHARGES, charges + 1);
    level.set_block(pos, charged, flags::DEFAULT);
    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, charged);
    level.play_sound(None, pos, "minecraft:block.respawn_anchor.charge", 1.0, 1.0);
    true
}

pub(super) static ANCHOR: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Anchor,
    interact_item: |level, hit, state, actor, hand, item| {
        let pos = hit.pos;
        let charges = state.get(CHARGES).unwrap();
        if item.item().name() == "minecraft:glowstone" && charge(level, pos, state) {
            if !actor.creative {
                level.effects.push(Effect::ChangeHeldItem {
                    entity_id: actor.entity_id,
                    hand,
                    change: HeldItemChange::Replace(item.with_count(item.count() - 1)),
                });
            }
            return true;
        }
        if hand == Hand::Off || actor.off_hand.item().name() == "minecraft:glowstone" && charges < 4
        {
            return false;
        }
        charges > 0 && use_respawn_block(level, pos, state, actor)
    },
    ..Behaviour::DEFAULT
};

/// Opens a container screen for the clicking player.
fn open_menu(level: &mut BlockWorld<'_>, pos: BlockPos, _: BlockState, actor: &Actor<'_>) -> bool {
    level.open_menu(actor.entity_id, pos);
    true
}

pub(super) fn sign_item(
    level: &mut BlockWorld<'_>,
    BlockHit { pos, .. }: BlockHit,
    state: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    item: &glowberry_protocol::item::ItemStack,
) -> bool {
    if !level
        .world()
        .is_some_and(|world| crate::game::can_treat_sign(world, pos, state, actor, item))
    {
        return false;
    }
    level.effects.push(Effect::UseSign {
        entity_id: actor.entity_id,
        pos,
        hand,
    });
    true
}

pub(super) fn sign_default(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    _: BlockState,
    actor: &Actor<'_>,
) -> bool {
    level.effects.push(Effect::UseSign {
        entity_id: actor.entity_id,
        pos,
        hand: Hand::Main,
    });
    true
}

pub use super::redstone::{press_button, pull_lever};

/// Gives every vanilla block that reacts to a click its reaction.
pub fn register(rules: &mut Rules, block: BlockId, name: &str) {
    let ends = |suffix: &str| name.ends_with(suffix);
    let interact: super::super::Interact = match name {
        "light" => |level, pos, state, actor| {
            if actor.operator {
                let next = (state.get(LEVEL).unwrap() + 1) % 16;
                level.set_block(pos, set(state, LEVEL, next), flags::DEFAULT);
            }
            true
        },
        "crafting_table" | "chest" | "trapped_chest" | "barrel" | "furnace" | "blast_furnace"
        | "smoker" | "enchanting_table" | "anvil" | "chipped_anvil" | "damaged_anvil"
        | "grindstone" | "stonecutter" | "loom" | "cartography_table" | "smithing_table"
        | "dispenser" | "dropper" | "hopper" | "crafter" | "ender_chest" | "shulker_box"
        | "brewing_stand" | "beacon" => open_menu,
        _ if ends("copper_chest") || ends("_shulker_box") => open_menu,
        _ if ends("_bed") => use_respawn_block,
        _ => return,
    };
    rules.set_interact(block, interact);
}
