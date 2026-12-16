use super::*;
use crate::{
    block::{DirectionExt, Effect, NEIGHBOUR_ORDER, t_pattern},
    world::World,
};
use glowberry_data::block;

pub(super) static HEAD: Behaviour = Behaviour {
    after_place: placed,
    ..Behaviour::SKULL
};

pub(super) static WALL: Behaviour = Behaviour {
    after_place: placed,
    ..Behaviour::WALL_SKULL
};

fn placed(level: &mut BlockWorld<'_>, pos: BlockPos, _: BlockState) {
    level.effects.push(Effect::BuildWither { pos });
}

pub(crate) struct Pattern {
    pub parts: [BlockPos; 9],
    pub yaw: f32,
}

pub(crate) enum Check {
    Base,
    Complete,
}

pub(crate) fn find(world: &World, pos: BlockPos, check: Check) -> Option<Pattern> {
    if world.difficulty() == glowberry_anvil::Difficulty::Peaceful || pos.y < world.min_y() + 2 {
        return None;
    }
    for down in NEIGHBOUR_ORDER {
        for across in NEIGHBOUR_ORDER {
            if down.axis() == across.axis() {
                continue;
            }
            // Start at the last skull if it is on an end. For a middle
            // skull, try the positive end first.
            for centre in [relative(pos, across), pos] {
                let Some(parts) = t_pattern(world, centre, down, across.opposite(), |state| {
                    tags::block::WITHER_SUMMON_BASE_BLOCKS.contains(state.block().0)
                }) else {
                    continue;
                };
                if matches!(check, Check::Complete)
                    && ![0, 3, 6].into_iter().all(|i| {
                        [
                            block::WITHER_SKELETON_SKULL.block(),
                            block::WITHER_SKELETON_WALL_SKULL.block(),
                        ]
                        .contains(&world.block(parts[i]).block())
                    })
                {
                    continue;
                }
                // Every plane containing the X axis gives the same yaw.
                let yaw = if down.step()[0] != 0 || across.step()[0] != 0 {
                    90.
                } else {
                    0.
                };
                return Some(Pattern { parts, yaw });
            }
        }
    }
    None
}
