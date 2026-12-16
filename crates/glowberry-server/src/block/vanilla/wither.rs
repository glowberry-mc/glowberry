use super::*;
use crate::{block::Effect, world::World};
use glowberry_data::block;

pub(super) static HEAD: Behaviour = Behaviour {
    on_write: placed,
    ..Behaviour::SKULL
};

pub(super) static WALL: Behaviour = Behaviour {
    on_write: placed,
    ..Behaviour::WALL_SKULL
};

fn placed(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, old: BlockState) {
    if state.block() != old.block() {
        level.effects.push(Effect::BuildWither { pos });
    }
}

pub(crate) struct Pattern {
    pub parts: [BlockPos; 9],
    pub yaw: f32,
}

/// A dispenser checks just the T before placing even the first skull.
pub(crate) fn find(world: &World, pos: BlockPos, complete: bool) -> Option<Pattern> {
    if world.difficulty() == glowberry_anvil::Difficulty::Peaceful || pos.y < world.min_y() + 2 {
        return None;
    }
    for (dx, dz) in [(1, 0), (0, 1)] {
        for centre in -1..=1 {
            let at = |side: i32, down| {
                BlockPos::new(
                    pos.x + (centre + side) * dx,
                    pos.y - down,
                    pos.z + (centre + side) * dz,
                )
            };
            let base = [at(0, 2), at(-1, 1), at(0, 1), at(1, 1)];
            if !base
                .iter()
                .all(|&p| tags::block::WITHER_SUMMON_BASE_BLOCKS.contains(world.block(p).block().0))
                || ![-1, 1]
                    .into_iter()
                    .all(|i| world.block(at(i, 2)).data().is_air())
            {
                continue;
            }
            let heads = [at(-1, 0), at(0, 0), at(1, 0)];
            if complete
                && !heads.iter().all(|&p| {
                    [
                        block::WITHER_SKELETON_SKULL.block(),
                        block::WITHER_SKELETON_WALL_SKULL.block(),
                    ]
                    .contains(&world.block(p).block())
                })
            {
                continue;
            }
            return Some(Pattern {
                parts: [
                    heads[2],
                    base[3],
                    at(1, 2),
                    heads[1],
                    base[2],
                    base[0],
                    heads[0],
                    base[1],
                    at(-1, 2),
                ],
                yaw: if dx == 1 { 90. } else { 0. },
            });
        }
    }
    None
}
