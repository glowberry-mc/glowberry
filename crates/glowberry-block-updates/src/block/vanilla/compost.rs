//! Composters expose their level to players, machines and comparators alike.
//! There is no inventory to save. Only the delay at level seven needs a tick.

use crate::block::Host;
use glowberry_data::{
    BlockState, ItemId,
    property::{Direction, LEVEL},
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{Behaviour, BlockWorld, flags, set};
use crate::block::{Effect, relative};
const FULL: u8 = 7;
const READY: u8 = 8;

impl<W: Host> Behaviour<W> {
    pub const COMPOSTER: Self = Behaviour {
        interact: |level, pos, state, _| empty(level, pos, state),
        on_write: |level, pos, state, old| {
            if state.get(LEVEL) == Some(FULL) && old != state {
                level.schedule_tick(pos, 20);
            }
        },
        scheduled_tick: |level, pos, state| {
            if state.get(LEVEL) == Some(FULL) {
                level.set_block(pos, set(state, LEVEL, READY), flags::DEFAULT);
                level.play_sound(None, pos, "minecraft:block.composter.ready", 1.0, 1.0);
            }
        },
        ..Behaviour::DEFAULT
    };
}

fn meal() -> ItemStack {
    ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None)
}

pub fn empty<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    if state.get(LEVEL) != Some(READY) {
        return false;
    }
    let emptied = set(state, LEVEL, 0);
    level.set_block(pos, emptied, flags::DEFAULT);
    level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, emptied);
    level.play_sound(None, pos, "minecraft:block.composter.empty", 1.0, 1.0);
    level.effects.push(Effect::DropItem {
        pos: relative(pos, Direction::Up),
        stack: meal(),
    });
    true
}
