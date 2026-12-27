//! Support and shape updates for blocks other than plants.

use glowberry_data::{
    BlockState, block,
    property::{
        DISTANCE, Direction, MOISTURE, PERSISTENT, THICKNESS, Thickness, VERTICAL_DIRECTION,
        VerticalDirection, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, has, set};
use crate::block::{BlockWorld, Precipitation, ProjectileHit, ProjectileKind, flags, relative};
use glowberry_block_updates::block::vanilla::attachments::{
    drop_spike, spike, spike_direction, spike_start, turn_to_dirt,
};

/// Only a trident breaks a spike.
fn shatter(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, hit: ProjectileHit) {
    if hit.kind == ProjectileKind::Trident && super::break_by_projectile(level, pos, state, hit) {
        level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_DESTROY);
    }
}

pub(in crate::block::vanilla) static CAKE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Cake,
    interact_item: super::interactions::cake,
    ..Behaviour::CAKE
};
pub(in crate::block::vanilla) static SHELF_MUSHROOM: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::ShelfMushroom,
    use_item: super::plants::feed_plant,
    ..Behaviour::SHELF_MUSHROOM
};
pub(in crate::block::vanilla) static POINTED_DRIPSTONE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::PointedDripstone,
    random_tick: |level, pos, state, rng| {
        super::dripstone::tick(level, pos, state, rng.next_u64() as i64)
    },
    projectile_hit: Some(shatter),
    ..Behaviour::POINTED_DRIPSTONE
};
pub(in crate::block::vanilla) static SPIKE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Spike,
    projectile_hit: Some(shatter),
    ..Behaviour::SPIKE
};
pub(in crate::block::vanilla) static ICICLE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Icicle,
    random_tick: |level, pos, state, rng| {
        let starts = spike_start(level, pos, state);
        let down = spike_direction(state) == Direction::Down;
        let below = relative(pos, Direction::Down);
        let warm = level.blocks().water_evaporates()
            || level
                .blocks()
                .world()
                .is_some_and(|world| world.block_light(pos) > 4)
            || [below, relative(below, Direction::Down)]
                .into_iter()
                .any(|at| has(tags::block::MELTS_ICICLE_ABOVE, level.block(at)));
        if warm && !starts {
            if down
                && (state.get(THICKNESS) != Some(Thickness::Tip)
                    || level.block(below).data().is_air())
            {
                drop_spike(level, pos, state);
            } else {
                level.break_unsupported(pos);
            }
        } else if rng.next_f32() < 0.011_377_778
            && starts
            && down
            && !warm
            && level.block(relative(pos, Direction::Up)) == block::PACKED_ICE
        {
            for offset in 0..4 {
                let at = BlockPos::new(pos.x, pos.y - offset, pos.z);
                let current = level.block(at);
                if !spike(current, Direction::Down) {
                    break;
                }
                if current.get(THICKNESS) == Some(Thickness::Tip) {
                    let target = relative(at, Direction::Down);
                    if current.get(WATERLOGGED) == Some(false)
                        && level.block(target).data().is_air()
                    {
                        level.set_block(
                            target,
                            set(block::ICICLE, VERTICAL_DIRECTION, VerticalDirection::Down),
                            flags::DEFAULT,
                        );
                    }
                    break;
                }
            }
        }
    },
    projectile_hit: Some(shatter),
    ..Behaviour::ICICLE
};
pub(in crate::block::vanilla) static FARMLAND: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Farmland,
    random_tick: |level, pos, state, _| {
        let above = relative(pos, Direction::Up);
        let wet = level.world().is_some_and(|world| {
            world.rains_at(above)
                && world.precipitation_at_surface(pos) == Some(Precipitation::Rain)
        }) || (pos.y..=above.y).any(|y| {
            (pos.z - 4..=pos.z + 4)
                .any(|z| (pos.x - 4..=pos.x + 4).any(|x| level.is_water(BlockPos::new(x, y, z))))
        });
        let moisture = state.get(MOISTURE).unwrap();
        if wet && moisture != 7 {
            level.set_block(pos, set(state, MOISTURE, 7), flags::SEND);
        } else if !wet && moisture > 0 {
            level.set_block(pos, set(state, MOISTURE, moisture - 1), flags::SEND);
        } else if !wet && !has(tags::block::MAINTAINS_FARMLAND, level.block(above)) {
            turn_to_dirt(level, pos);
        }
    },
    landed: Some(|level, pos, distance, volume| {
        if volume > 0.512
            && level
                .world_mut()
                .is_some_and(|world| f64::from(world.rng.next_f32()) < distance - 0.5)
        {
            turn_to_dirt(level, pos);
        }
    }),
    ..Behaviour::FARMLAND
};
pub(in crate::block::vanilla) static MANGROVE_LEAVES: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::MangroveLeaves,
    use_item: super::plants::fertilise,
    random_tick: LEAVES.random_tick,
    ..Behaviour::MANGROVE_LEAVES
};
pub(in crate::block::vanilla) static LEAVES: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Leaves,
    random_tick: |level, pos, state, _| {
        if state.get(DISTANCE) == Some(7) && state.get(PERSISTENT) == Some(false) {
            level
                .effects
                .push(crate::block::Effect::Drops { pos, state });
            level.clear_block(pos);
        }
    },
    ..Behaviour::LEAVES
};
