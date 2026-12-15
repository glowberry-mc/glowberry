//! Fire's age and shape are block properties. The only outstanding work
//! is the next scheduled tick, even on an eternal substrate.

use glowberry_data::{
    BiomeClimate, BlockState, block,
    property::{AGE, Direction},
    tags,
};
use glowberry_protocol::packets::block::BlockPos;
use glowberry_terrain::random::Rng;

use super::{
    Behaviour, BlockWorld, has,
    plants::{LIVE, face_name, holds, reshape_unsupported},
    portal::light_frame,
    redstone::prime,
    set,
};
use crate::block::{
    DirectionExt, HORIZONTAL, NEIGHBOUR_ORDER, NeighbourChange, Precipitation, Support, flags,
    relative,
};

const LAST_AGE: u8 = 15;
const SOUL_BASE: glowberry_data::TagKey = tags::block::SOUL_FIRE_BASE_BLOCKS;

fn flammable(state: BlockState) -> bool {
    state.fire_properties().encouragement != 0
}

fn supported(level: &BlockWorld<'_>, pos: BlockPos, _: BlockState) -> bool {
    holds(level, pos, Direction::Down, Support::Full)
        || NEIGHBOUR_ORDER
            .into_iter()
            .any(|face| flammable(level.block(relative(pos, face))))
}

fn reshape(level: &BlockWorld<'_>, change: NeighbourChange) -> BlockState {
    if !supported(level, change.pos, change.state) {
        return block::AIR;
    }
    let base = level.block(relative(change.pos, Direction::Down));
    if has(SOUL_BASE, base) {
        return block::SOUL_FIRE;
    }
    let state = set(block::FIRE, AGE, change.state.get(AGE).unwrap());
    if flammable(base) || holds(level, change.pos, Direction::Down, Support::Full) {
        return state;
    }
    NEIGHBOUR_ORDER
        .into_iter()
        .filter(|&face| face != Direction::Down)
        .fold(state, |state, face| {
            let value = flammable(level.block(relative(change.pos, face)));
            state
                .with_str(face_name(face), if value { "true" } else { "false" })
                .unwrap()
        })
}

/// The fire that would burn at `pos`, shaped to what is around it, or
/// `None` if nothing there holds a fire.
pub fn burning_at(level: &BlockWorld<'_>, pos: BlockPos) -> Option<BlockState> {
    let fire = reshape(
        level,
        NeighbourChange {
            pos,
            state: block::FIRE,
            direction: Direction::Down,
            neighbour: level.block(relative(pos, Direction::Down)),
        },
    );
    (!fire.data().is_air()).then_some(fire)
}

fn roll(level: &mut BlockWorld<'_>, bound: i32) -> i32 {
    level
        .block_random()
        .map_or(0, |random| random.next_int_below(bound))
}

fn schedule(level: &mut BlockWorld<'_>, pos: BlockPos) {
    let delay = 30 + roll(level, 10) as u32;
    level.schedule_tick_as(pos, block::FIRE.block(), delay, 0);
}

fn rain(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    level.world().is_some_and(|world| {
        world.rains_at(pos) && world.precipitation_at_surface(pos) == Some(Precipitation::Rain)
    })
}

fn exposed(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    rain(level, pos)
        || HORIZONTAL
            .into_iter()
            .any(|side| rain(level, relative(pos, side)))
}

fn kindle(level: &mut BlockWorld<'_>, pos: BlockPos, age: u8) {
    let next = (age + roll(level, 5) as u8 / 4).min(LAST_AGE);
    let fire = burning_at(level, pos).unwrap_or(block::FIRE);
    level.set_block(pos, set(fire, AGE, next), flags::DEFAULT);
}

/// These rolls interleave with placement delays, including for neighbours
/// the fire destroys completely. Changing face order changes the next fire.
fn consume(level: &mut BlockWorld<'_>, pos: BlockPos, age: u8, humid: bool) {
    use Direction::*;
    for face in [East, West, Down, Up, North, South] {
        let at = relative(pos, face);
        let fuel = level.block(at);
        let odds = if face.is_horizontal() { 300 } else { 250 };
        if roll(level, odds - if humid { 50 } else { 0 })
            >= i32::from(fuel.fire_properties().flammability)
        {
            continue;
        }
        if roll(level, i32::from(age) + 10) < 5 && !rain(level, at) {
            kindle(level, at, age);
        } else {
            level.set_block(at, block::AIR, flags::DEFAULT);
        }
        if fuel.block() == block::TNT.block() {
            prime(level, at, None);
        }
    }
}

/// Air can catch from any of its six faces. The strongest encouragement
/// counts once, with a longer shot for each layer above the first.
fn spread(level: &mut BlockWorld<'_>, pos: BlockPos, age: u8, humid: bool, difficulty: i32) {
    for x in pos.x - 1..=pos.x + 1 {
        for z in pos.z - 1..=pos.z + 1 {
            for dy in -1..=4 {
                let at = BlockPos::new(x, pos.y + dy, z);
                if at == pos || !air(level, at) {
                    continue;
                }
                let fuel = NEIGHBOUR_ORDER
                    .into_iter()
                    .map(|face| {
                        level
                            .block(relative(at, face))
                            .fire_properties()
                            .encouragement
                    })
                    .max()
                    .unwrap();
                if fuel == 0 {
                    continue;
                }
                let chance = (i32::from(fuel) + 40 + difficulty * 7) / (i32::from(age) + 30);
                let chance = if humid { chance / 2 } else { chance };
                if chance > 0 && roll(level, 100 * dy.max(1)) <= chance && !exposed(level, at) {
                    kindle(level, at, age);
                }
            }
        }
    }
}

fn tick(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    schedule(level, pos);
    if !level.can_spread_fire(pos) {
        return;
    }
    let base = level.block(relative(pos, Direction::Down));
    let world = level.world().unwrap();
    let eternal = has(world.dimension().settings().infiniburn, base);
    let difficulty = world.difficulty() as i32;
    let age = state.get(AGE).unwrap();
    if !supported(level, pos, state)
        || !eternal
            && exposed(level, pos)
            && level.block_random().unwrap().next_float() < 0.2 + f32::from(age) * 0.03
    {
        level.set_block(pos, block::AIR, flags::DEFAULT);
        return;
    }
    // Spread and burnout use the age at the start of the tick.
    if roll(level, 3) == 2 && age < LAST_AGE {
        level.set_block(pos, set(state, AGE, age + 1), flags::NO_RESHAPE);
    }
    if !eternal {
        if !NEIGHBOUR_ORDER
            .into_iter()
            .any(|face| flammable(level.block(relative(pos, face))))
        {
            if age > 3 || !holds(level, pos, Direction::Down, Support::Full) {
                level.set_block(pos, block::AIR, flags::DEFAULT);
            }
            return;
        }
        if age == LAST_AGE && roll(level, 4) == 0 && !flammable(base) {
            level.set_block(pos, block::AIR, flags::DEFAULT);
            return;
        }
    }
    let humid = BiomeClimate::get(level.blocks().biome([pos.x, pos.y, pos.z]))
        .is_some_and(|climate| climate.increased_fire_burnout);
    consume(level, pos, age, humid);
    spread(level, pos, age, humid, difficulty);
}

pub(super) static FIRE: Behaviour = Behaviour {
    interior_effect: Some(|_| {
        Some(crate::block::InsideEffect::damage(
            glowberry_data::DamageKind::InFire,
            1.,
        ))
    }),
    supported,
    reshape,
    on_write: |level, pos, state, old| {
        if old.block() != state.block() && light_frame(level, pos) {
            return;
        }
        if !supported(level, pos, state) {
            level.set_block(pos, block::AIR, flags::DEFAULT);
        }
        // An age or shape write also draws a delay. The queue keeps
        // the original deadline when one is already pending.
        schedule(level, pos);
    },
    scheduled_tick: tick,
    ..LIVE
};

/// Void air also marks unloaded chunks. Never try to light them.
fn air(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    let state = level.block(pos);
    state != block::VOID_AIR && state.data().is_air()
}

fn lava(level: &mut BlockWorld<'_>, pos: BlockPos) {
    if !level.can_spread_fire(pos) {
        return;
    }
    let offset = |level: &mut BlockWorld<'_>, from: BlockPos| {
        BlockPos::new(
            from.x + roll(level, 3) - 1,
            from.y,
            from.z + roll(level, 3) - 1,
        )
    };
    let rise = roll(level, 3);
    if rise == 0 {
        // Three independent sparks. The shape comes from the fuel position,
        // even though the spark lands one block higher.
        for _ in 0..3 {
            let fuel = offset(level, pos);
            let state = level.block(fuel);
            if state == block::VOID_AIR {
                return;
            }
            let target = relative(fuel, Direction::Up);
            if state.fire_properties().lava_fuel && air(level, target) {
                let fire = burning_at(level, fuel).unwrap_or(block::FIRE);
                level.set_block(target, fire, flags::DEFAULT);
            }
        }
        return;
    }

    // One rising spark can travel up to two blocks.
    let mut at = pos;
    for _ in 0..rise {
        at = offset(level, relative(at, Direction::Up));
        let state = level.block(at);
        if state == block::VOID_AIR || has(tags::block::BLOCKS_LAVA_FIRE_SPREAD, state) {
            return;
        }
        if state.data().is_air()
            && NEIGHBOUR_ORDER
                .into_iter()
                .any(|face| level.block(relative(at, face)).fire_properties().lava_fuel)
        {
            let fire = burning_at(level, at).unwrap_or(block::FIRE);
            level.set_block(at, fire, flags::DEFAULT);
            return;
        }
    }
}

pub(super) static LAVA: Behaviour = Behaviour {
    random_tick: |level, pos, _, _| lava(level, pos),
    ..LIVE
};

pub(super) static SOUL_FIRE: Behaviour = Behaviour {
    interior_effect: Some(|_| {
        Some(crate::block::InsideEffect::damage(
            glowberry_data::DamageKind::InFire,
            2.,
        ))
    }),
    supported: |level, pos, _| has(SOUL_BASE, level.block(relative(pos, Direction::Down))),
    reshape: reshape_unsupported,
    on_write: |level, pos, state, old| {
        let lit = old.block() != state.block() && light_frame(level, pos);
        if !lit && !(SOUL_FIRE.supported)(level, pos, state) {
            level.set_block(pos, block::AIR, flags::DEFAULT);
        }
    },
    ..LIVE
};
