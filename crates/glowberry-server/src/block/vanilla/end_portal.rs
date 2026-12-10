//! Filling the frames of an End portal by hand.

use glowberry_data::{
    BlockState, block,
    property::{Direction, EYE, FACING},
};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockPos, LevelEvent},
};

use crate::block::{Behaviour, BlockWorld, DirectionExt, Effect, UseResult, flags, redstone};

pub static FRAME: Behaviour = Behaviour {
    placement: |context, _| {
        block::END_PORTAL_FRAME.with(FACING, context.look_horizontal().opposite())
    },
    use_item: fill_frame,
    comparator_output: |_, _, state| if state.get(EYE) == Some(true) { 15 } else { 0 },
    ..Behaviour::DEFAULT
};

fn fill_frame(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:ender_eye" || state.get(EYE) != Some(false) {
        return None;
    }
    if !level.set_block(pos, state.with(EYE, true)?, flags::SEND) {
        return Some(UseResult::Refused);
    }
    redstone::notify_comparators(level, pos);
    // This event tells the client to play the fill sound and smoke particles.
    level.level_event(None, LevelEvent::END_PORTAL_FRAME_FILL, pos, 0);

    if let Some(centre) = completed_ring(pos, state.get(FACING)?, |at| level.block(at)) {
        for x in -1..=1 {
            for z in -1..=1 {
                let at = BlockPos::new(centre.x + x, centre.y, centre.z + z);
                level.break_unsupported(at);
                level.set_block(at, block::END_PORTAL, flags::SEND);
            }
        }
        level.effects.push(Effect::Event {
            except: None,
            event: LevelEvent {
                event: LevelEvent::END_PORTAL_OPEN,
                pos: centre,
                data: 0,
                global: true,
            },
        });
    }
    Some(UseResult::Consumed)
}

fn completed_ring(
    filled: BlockPos,
    inward: Direction,
    mut state: impl FnMut(BlockPos) -> BlockState,
) -> Option<BlockPos> {
    let [dx, _, dz] = inward.step();
    // The filled frame can be the middle or either end of its side.
    (-1..=1)
        .map(|along| {
            BlockPos::new(
                filled.x + dx * 2 + dz * along,
                filled.y,
                filled.z + dz * 2 + dx * along,
            )
        })
        .find(|&centre| {
            [
                (0, -2, Direction::South),
                (0, 2, Direction::North),
                (-2, 0, Direction::East),
                (2, 0, Direction::West),
            ]
            .into_iter()
            .all(|(x, z, facing)| {
                (-1..=1).all(|along| {
                    let frame = state(BlockPos::new(
                        centre.x + x + if x == 0 { along } else { 0 },
                        centre.y,
                        centre.z + z + if z == 0 { along } else { 0 },
                    ));
                    frame.block() == block::END_PORTAL_FRAME.block()
                        && frame.get(EYE) == Some(true)
                        && frame.get(FACING) == Some(facing)
                })
            })
        })
}
