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
    if world.difficulty() == glowberry_anvil::Difficulty::Peaceful {
        return None;
    }
    // The first column starts at a head within the positive 3x3x3
    // search window. The skull that triggered the search can be outside the T.
    let skull = |p| {
        let id = world.block(p).block();
        id == block::WITHER_SKELETON_SKULL.block()
            || id == block::WITHER_SKELETON_WALL_SKULL.block()
    };
    let base = |state: BlockState| tags::block::WITHER_SUMMON_BASE_BLOCKS.contains(state.block().0);
    for index in 0..27 {
        let end = BlockPos::new(pos.x + index % 3, pos.y + index / 3 % 3, pos.z + index / 9);
        if matches!(check, Check::Complete) && !skull(end) {
            continue;
        }
        for down in NEIGHBOUR_ORDER {
            if !base(world.block(relative(end, down))) {
                continue;
            }
            for across in NEIGHBOUR_ORDER {
                if down.axis() == across.axis() {
                    continue;
                }
                let centre = relative(end, across);
                let Some(parts) = t_pattern(world, centre, down, across.opposite(), base) else {
                    continue;
                };
                if matches!(check, Check::Complete) && !(skull(centre) && skull(parts[6])) {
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
