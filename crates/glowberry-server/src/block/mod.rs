//! Block behaviour: what happens when blocks are placed, broken and changed
//! next to each other.
//!
//! Each block id maps to a [`Behaviour`], a table of plain functions shared
//! by a family of blocks, registered once at startup by [`Rules::vanilla`].
//! A mod's blocks register into the same table the same way.

mod behaviour;
pub(crate) mod canvas;
pub(crate) use engine::bubble;
pub(crate) use engine::vanilla::{command, gravity, spring};
mod host;
mod interact;
#[cfg(test)]
mod tests;
mod vanilla;
use crate::world::World;
pub use engine::{
    Blocks, Changes, DirectionExt, EntityView, Felt, HORIZONTAL, HeldItemChange, NEIGHBOUR_ORDER,
    Support, flags, horizontal_facing, level, night_active, redstone, relative, shape, table_cos,
    table_sin,
};
use glowberry_block_updates::block as engine;
use glowberry_data::property::Direction;
use glowberry_protocol::packets::block::BlockPos;
pub(crate) use vanilla::egg::{crush as crush_eggs, trample as trample_eggs};
#[cfg(test)]
pub(crate) use vanilla::grow_test_tree;
pub(crate) use vanilla::wither;
pub type BlockWorld<'a> = engine::BlockWorld<'a, World>;
pub type BlockView<'a> = dyn Blocks<World> + 'a;
pub type Placing<'a, 'w> = engine::Placing<'a, 'w, World>;
pub type Behaviour = engine::Behaviour<World>;
pub type Effect = engine::Effect<Dispense>;
pub type InsideAction = engine::InsideAction<World>;
pub type InsideEffect = engine::InsideEffect<World>;
pub type Interact = engine::Interact<World>;
pub use behaviour::{LandingRule, MiningExperience, Rules};
pub use engine::{
    ItemAction, ItemPlacement, NeighbourChange, Precipitation, ProjectileHit, ProjectileKind,
};
pub(crate) use vanilla::placed;
pub(crate) use vanilla::{
    bee_growth, brushable, composter, copper, display, hive, interactions, lectern,
};

pub use interact::{Actor, UseResult, bounding_box, place_on_water, player_break, use_item_on};
pub(crate) use shape::is_full_block;
#[cfg(test)]
pub use vanilla::CAULDRON;
pub(crate) use vanilla::ice::{crack_ice, upwards_icicle_tip};
pub(crate) use vanilla::redstone::{
    Dispense, dispense_slot, dispenser, entered_tripwire, hit_target, inventory_signal,
    is_daylight_detector, is_plate, is_target, is_tripwire, stepped_on, strike_rod,
};
pub use vanilla::{CauldronExchange, burning_at, portal};
pub(crate) use vanilla::{
    bush_berries, rails, set_door_open, snow_rests_on, strip_berries, wind_burst,
};

/// Where a direction sits in vanilla's order, which level events carry.
pub(crate) fn direction_index(direction: Direction) -> i32 {
    match direction {
        Direction::Down => 0,
        Direction::Up => 1,
        Direction::North => 2,
        Direction::South => 3,
        Direction::West => 4,
        Direction::East => 5,
    }
}

/// Three columns, starting at one arm. Both built golems and Withers
/// need a solid T with air either side of its foot.
pub(crate) fn t_pattern(
    world: &World,
    centre: BlockPos,
    down: Direction,
    arm: Direction,
    material: impl Fn(glowberry_data::BlockState) -> bool,
) -> Option<[BlockPos; 9]> {
    let body = relative(centre, down);
    let feet = relative(body, down);
    if !material(world.block(body)) || !material(world.block(feet)) {
        return None;
    }
    let side = |dir| {
        let shoulder = relative(body, dir);
        let corner = relative(feet, dir);
        (material(world.block(shoulder)) && world.block(corner).data().is_air())
            .then(|| [relative(centre, dir), shoulder, corner])
    };
    let [a, b, c] = side(arm)?;
    let [d, e, f] = side(arm.opposite())?;
    Some([a, b, c, centre, body, feet, d, e, f])
}
