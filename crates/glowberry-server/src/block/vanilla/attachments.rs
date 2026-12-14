//! Support and shape updates for blocks other than plants.

use glowberry_data::{
    Aabb, BlockState, TagKey, block,
    property::{
        ATTACHED, AXIS, Axis, BOTTOM, DISTANCE, Direction, EXTENDED, FACING, MOISTURE, PERSISTENT,
        PISTON_TYPE, POTENT_SULFUR_STATE, PistonKind, SulfurVentPhase, THICKNESS, Thickness,
        VERTICAL_DIRECTION, VerticalDirection, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, has,
    plants::{
        LIVE, break_unsupported, face_name, holds, reshape_unsupported, schedule_unsupported,
        schedule_water, survives,
    },
    set, unless, waterlog,
};
use crate::block::{
    DirectionExt, Effect, HORIZONTAL, NEIGHBOUR_ORDER, NeighbourChange, Precipitation, Support,
    flags, relative,
};

fn reshape_from_below(level: &BlockWorld<'_>, change: NeighbourChange) -> BlockState {
    if change.direction == Direction::Down {
        reshape_unsupported(level, change)
    } else {
        change.state
    }
}

pub(super) static PRESSURE_PLATE: Behaviour = Behaviour {
    supported: |level, pos, _| {
        holds(level, pos, Direction::Down, Support::Rim)
            || holds(level, pos, Direction::Down, Support::Centre)
    },
    reshape: reshape_from_below,
    ..LIVE
};

static CAKE: Behaviour = Behaviour {
    interact_item: super::interactions::cake,
    comparator_output: |_, _, state| {
        (7 - state.get(glowberry_data::property::BITES).unwrap_or(0)) * 2
    },
    supported: |level, pos, _| {
        level
            .block(relative(pos, Direction::Down))
            .data()
            .is_solid()
    },
    reshape: reshape_from_below,
    ..LIVE
};

pub(super) static WALL_ATTACHMENT: Behaviour = Behaviour {
    placement: |context, block| {
        context
            .look_order()
            .into_iter()
            .filter(|face| face.is_horizontal())
            .find_map(|face| {
                let state = set(block.default_state(), FACING, face.opposite());
                survives(context.level, context.pos(), state).then_some(state)
            })
    },
    supported: |level, pos, state| {
        state
            .get(FACING)
            .is_some_and(|face| holds(level, pos, face.opposite(), Support::Full))
    },
    reshape: |level, change| {
        if change.state.get(FACING) == Some(change.direction.opposite()) {
            reshape_unsupported(level, change)
        } else {
            change.state
        }
    },
    ..LIVE
};

static SHELF_MUSHROOM: Behaviour = Behaviour {
    use_item: super::plants::feed_plant,
    ..WALL_ATTACHMENT
};

fn tripwire_face(state: BlockState, face: Direction, neighbour: BlockState) -> BlockState {
    let connects = neighbour.block() == block::TRIPWIRE.block()
        || neighbour.block() == block::TRIPWIRE_HOOK.block()
            && neighbour.get(FACING) == Some(face.opposite());
    state
        .with_str(face_name(face), if connects { "true" } else { "false" })
        .unwrap()
}

pub(super) static TRIPWIRE: Behaviour = Behaviour {
    placement: |context, block| {
        Some(
            HORIZONTAL
                .into_iter()
                .fold(block.default_state(), |state, face| {
                    tripwire_face(state, face, context.block(relative(context.pos(), face)))
                }),
        )
    },
    reshape: |_, change| {
        if change.direction.is_horizontal() {
            tripwire_face(change.state, change.direction, change.neighbour)
        } else {
            change.state
        }
    },
    ..LIVE
};

pub(super) fn wire_base(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    level.block(relative(pos, Direction::Down)).block() == block::HOPPER.block()
        || holds(level, pos, Direction::Down, Support::Full)
}

/// Whether wire reaches out to `side`, which lies `direction` from it.
fn wire_connects(side: BlockState, direction: Direction) -> bool {
    if side.block() == block::REDSTONE_WIRE.block() {
        true
    } else if side.block() == block::REPEATER.block() {
        side.get(FACING)
            .is_some_and(|face| face.axis() == direction.axis())
    } else if side.block() == block::OBSERVER.block() {
        side.get(FACING) == Some(direction)
    } else {
        side.block().data().emits_redstone()
    }
}

fn full_conductor(state: BlockState) -> bool {
    state.data().conducts_redstone()
}

/// The name of a wire's side property.
pub(super) fn face_side(face: Direction) -> &'static str {
    face_name(face)
}

fn wire_side(level: &BlockWorld<'_>, pos: BlockPos, face: Direction) -> &'static str {
    let side = relative(pos, face);
    let neighbour = level.block(side);
    let wire = |at| level.block(at).block() == block::REDSTONE_WIRE.block();
    // The cheapest question first: there is seldom a wire up there.
    if wire(relative(side, Direction::Up))
        && !full_conductor(level.block(relative(pos, Direction::Up)))
        && (wire_base(level, relative(side, Direction::Up))
            || neighbour.block().name().ends_with("_trapdoor"))
    {
        if holds(level, pos, face, Support::Full) {
            "up"
        } else {
            "side"
        }
    } else if wire_connects(neighbour, face)
        || !full_conductor(neighbour) && wire(relative(side, Direction::Down))
    {
        "side"
    } else {
        "none"
    }
}

pub(super) fn wire_shape(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    mut state: BlockState,
    dot: bool,
) -> BlockState {
    let mut sides = HORIZONTAL.map(|face| wire_side(level, pos, face));
    // A wire with no arms stays a dot if manually set to one. A cross or
    // one-ended wire receives the decorative arms on its empty axis.
    let along_z = sides[0] != "none" || sides[2] != "none";
    let along_x = sides[1] != "none" || sides[3] != "none";
    if !dot || along_z || along_x {
        if !along_z {
            for i in [1, 3] {
                if sides[i] == "none" {
                    sides[i] = "side";
                }
            }
        }
        if !along_x {
            for i in [0, 2] {
                if sides[i] == "none" {
                    sides[i] = "side";
                }
            }
        }
    }
    for (face, side) in HORIZONTAL.into_iter().zip(sides) {
        let name = face_name(face);
        if state.get_str(name) != Some(side) {
            state = state.with_str(name, side).unwrap();
        }
    }
    state
}

pub(super) static WIRE: Behaviour = Behaviour {
    placement: |context, block| {
        Some(wire_shape(
            context.level,
            context.pos(),
            block.default_state(),
            false,
        ))
    },
    supported: |level, pos, _| wire_base(level, pos),
    neighbour_changed: |level, pos, _| {
        if !wire_base(level, pos) {
            level.remove_unsupported(pos);
        }
    },
    reshape: |level, change| {
        match change.direction {
            Direction::Down => return reshape_from_below(level, change),
            Direction::Up => {
                let dot = HORIZONTAL
                    .into_iter()
                    .all(|face| change.state.get_str(face_name(face)) == Some("none"));
                return wire_shape(level, change.pos, change.state, dot);
            }
            _ => {}
        }
        let name = face_name(change.direction);
        let side = wire_side(level, change.pos, change.direction);
        let was_connected = change.state.get_str(name) != Some("none");
        let cross = HORIZONTAL
            .into_iter()
            .all(|face| change.state.get_str(face_name(face)) != Some("none"));
        if was_connected == (side != "none") && !cross {
            change.state.with_str(name, side).unwrap()
        } else {
            wire_shape(level, change.pos, change.state, false)
        }
    },
    ..LIVE
};

fn spike_direction(state: BlockState) -> Direction {
    if state.get(VERTICAL_DIRECTION) == Some(VerticalDirection::Up) {
        Direction::Up
    } else {
        Direction::Down
    }
}

fn spike(state: BlockState, direction: Direction) -> bool {
    has(tags::block::SPELEOTHEMS, state) && spike_direction(state) == direction
}

fn spike_supported(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    let tip = spike_direction(state);
    let base = level.block(relative(pos, tip.opposite()));
    holds(level, pos, tip.opposite(), Support::Full)
        || base.block() == state.block() && spike(base, tip)
}

fn spike_shape(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    merge: bool,
) -> BlockState {
    let tip = spike_direction(state);
    let front = level.block(relative(pos, tip));
    let thickness = if front.block() == state.block() && spike(front, tip.opposite()) {
        if merge || front.get(THICKNESS) == Some(Thickness::TipMerge) {
            Thickness::TipMerge
        } else {
            Thickness::Tip
        }
    } else if !spike(front, tip) {
        Thickness::Tip
    } else if matches!(
        front.get(THICKNESS),
        Some(Thickness::Tip | Thickness::TipMerge)
    ) {
        Thickness::Frustum
    } else if spike(level.block(relative(pos, tip.opposite())), tip) {
        Thickness::Middle
    } else {
        Thickness::Base
    };
    set(state, THICKNESS, thickness)
}

static SPIKE: Behaviour = Behaviour {
    placement: |context, block| {
        let prefer_up = context.actor.pitch >= 0.0;
        [prefer_up, !prefer_up].into_iter().find_map(|up| {
            let vertical = if up {
                VerticalDirection::Up
            } else {
                VerticalDirection::Down
            };
            let state = set(block.default_state(), VERTICAL_DIRECTION, vertical);
            spike_supported(context.level, context.pos(), state).then(|| {
                let pos = context.pos();
                let state = spike_shape(context.level, pos, state, !context.sneaking());
                if state.block() == block::ICICLE.block() {
                    let attached = spike_start(context.level, pos, state);
                    set(
                        set(state, ATTACHED, attached),
                        WATERLOGGED,
                        context.level.is_water_source(pos),
                    )
                } else {
                    waterlog(context, state)
                }
            })
        })
    },
    supported: spike_supported,
    reshape: |level, change| {
        if change.direction.is_horizontal()
            || spike_direction(change.state) == Direction::Down
                && level
                    .blocks()
                    .world()
                    .is_some_and(|world| world.has_block_tick(change.pos, change.state.block()))
            || change.direction == spike_direction(change.state).opposite()
                && !spike_supported(level, change.pos, change.state)
        {
            return change.state;
        }
        spike_shape(
            level,
            change.pos,
            change.state,
            change.state.get(THICKNESS) == Some(Thickness::TipMerge),
        )
    },
    schedule_neighbour_ticks: |level, change| {
        schedule_water(level, change);
        let tip = spike_direction(change.state);
        if change.direction == tip.opposite() && !spike_supported(level, change.pos, change.state) {
            level.schedule_tick(change.pos, if tip == Direction::Down { 2 } else { 1 });
        }
    },
    scheduled_tick: |level, pos, state| {
        if spike_direction(state) == Direction::Up {
            break_unsupported(level, pos, state);
            return;
        }
        drop_spike(level, pos, state);
    },
    ..LIVE
};

static POINTED_DRIPSTONE: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| {
        super::dripstone::tick(level, pos, state, rng.next_u64() as i64)
    },
    ..SPIKE
};

fn spike_start(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    level
        .block(relative(pos, spike_direction(state).opposite()))
        .block()
        != state.block()
}

fn drop_spike(level: &mut BlockWorld<'_>, pos: BlockPos, mut state: BlockState) {
    let mut at = pos;
    // Only the tip deals damage. Long columns give it a larger multiplier.
    while spike(state, Direction::Down) {
        let tip = matches!(
            state.get(THICKNESS),
            Some(Thickness::Tip | Thickness::TipMerge)
        );
        level.start_fall(
            at,
            state,
            if tip {
                (pos.y - at.y + 1).max(6) as f32
            } else {
                0.0
            },
        );
        if tip {
            break;
        }
        at = relative(at, Direction::Down);
        state = level.block(at);
    }
}

static ICICLE: Behaviour = Behaviour {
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
    ..SPIKE
};

fn scaffolding_distance(level: &BlockWorld<'_>, pos: BlockPos) -> u8 {
    let distance = |state: BlockState| {
        if state.block() == block::SCAFFOLDING.block() {
            state.get(DISTANCE).unwrap_or(7)
        } else {
            7
        }
    };
    let base = level.block(relative(pos, Direction::Down));
    if base.block() != block::SCAFFOLDING.block()
        && holds(level, pos, Direction::Down, Support::Full)
    {
        return 0;
    }
    let vertical = distance(base);
    HORIZONTAL.into_iter().fold(vertical, |best, face| {
        best.min(distance(level.block(relative(pos, face))) + 1)
    })
}

fn scaffolding_shape(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    distance: u8,
) -> BlockState {
    let bottom =
        distance != 0 && level.block(relative(pos, Direction::Down)).block() != state.block();
    set(set(state, DISTANCE, distance), BOTTOM, bottom)
}

static SCAFFOLDING: Behaviour = Behaviour {
    placement: |context, block| {
        Some(waterlog(
            context,
            scaffolding_shape(
                context.level,
                context.pos(),
                block.default_state(),
                scaffolding_distance(context.level, context.pos()),
            ),
        ))
    },
    supported: |level, pos, _| scaffolding_distance(level, pos) < 7,
    on_write: |level, pos, _, _| level.schedule_tick(pos, 1),
    schedule_neighbour_ticks: |level, change| {
        schedule_water(level, change);
        level.schedule_tick(change.pos, 1);
    },
    scheduled_tick: |level, pos, state| {
        let distance = scaffolding_distance(level, pos);
        if distance == 7 {
            if state.get(DISTANCE) == Some(7) {
                level.start_fall(pos, scaffolding_shape(level, pos, state, distance), 0.0);
            } else {
                level.break_unsupported(pos);
            }
        } else {
            level.set_block(
                pos,
                scaffolding_shape(level, pos, state, distance),
                flags::DEFAULT,
            );
        }
    },
    ..LIVE
};

fn earth_supported(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    const FARMLAND: TagKey = tags::block::MAINTAINS_FARMLAND;
    let above = level.block(relative(pos, Direction::Up));
    !above.data().is_solid()
        || if state.block() == block::FARMLAND.block() {
            has(FARMLAND, above)
        } else {
            above.block().name().ends_with("_fence_gate")
        }
}

fn turn_to_dirt(level: &mut BlockWorld<'_>, pos: BlockPos) {
    if level.set_block(pos, block::DIRT, flags::DEFAULT) {
        let [x, y, z] = [pos.x, pos.y, pos.z].map(f64::from);
        level.effects.push(Effect::LiftEntities {
            area: Aabb {
                min: [x, y + 15.0 / 16.0, z],
                max: [x + 1.0, y + 1.0, z + 1.0],
            },
        });
    }
}

const EARTH: Behaviour = Behaviour {
    placement: |context, block| {
        let state = block.default_state();
        Some(if earth_supported(context.level, context.pos(), state) {
            state
        } else {
            block::DIRT
        })
    },
    supported: earth_supported,
    schedule_neighbour_ticks: |level, change| {
        if change.direction == Direction::Up {
            schedule_unsupported(level, change);
        }
    },
    scheduled_tick: |level, pos, state| {
        if state.block() == block::DIRT_PATH.block() || !earth_supported(level, pos, state) {
            turn_to_dirt(level, pos);
        }
    },
    ..LIVE
};

static FARMLAND: Behaviour = Behaviour {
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
    ..EARTH
};

static HUGE_MUSHROOM: Behaviour = Behaviour {
    placement: |context, block| {
        Some(
            NEIGHBOUR_ORDER
                .into_iter()
                .fold(block.default_state(), |state, face| {
                    if context.block(relative(context.pos(), face)).block() == block {
                        state.with_str(face_name(face), "false").unwrap()
                    } else {
                        state
                    }
                }),
        )
    },
    reshape: |_, change| {
        if change.neighbour.block() == change.state.block() {
            change
                .state
                .with_str(face_name(change.direction), "false")
                .unwrap()
        } else {
            change.state
        }
    },
    ..LIVE
};

fn leaf_distance(state: BlockState) -> u8 {
    const LOGS: TagKey = tags::block::LOGS;
    if has(LOGS, state) {
        return 0;
    }
    state
        .get(DISTANCE)
        .filter(|_| state.data().is_leaves())
        .unwrap_or(7)
}

fn leaf_shape(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> BlockState {
    let distance = NEIGHBOUR_ORDER
        .into_iter()
        .map(|face| leaf_distance(level.block(relative(pos, face))) + 1)
        .min()
        .unwrap()
        .min(7);
    set(state, DISTANCE, distance)
}

static MANGROVE_LEAVES: Behaviour = Behaviour {
    use_item: super::plants::fertilise,
    ..LEAVES
};

static LEAVES: Behaviour = Behaviour {
    placement: |context, block| {
        Some(leaf_shape(
            context.level,
            context.pos(),
            waterlog(context, set(block.default_state(), PERSISTENT, true)),
        ))
    },
    schedule_neighbour_ticks: |level, change| {
        schedule_water(level, change);
        if leaf_distance(change.neighbour) != 0 || leaf_distance(change.state) != 1 {
            level.schedule_tick(change.pos, 1);
        }
    },
    scheduled_tick: |level, pos, state| {
        level.set_block(pos, leaf_shape(level, pos, state), flags::DEFAULT);
    },
    random_tick: |level, pos, state, _| {
        if state.get(DISTANCE) == Some(7) && state.get(PERSISTENT) == Some(false) {
            level
                .effects
                .push(crate::block::Effect::Drops { pos, state });
            level.clear_block(pos);
        }
    },
    ..LIVE
};

fn portal_span(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    axis: Direction,
) -> Option<(BlockPos, usize)> {
    let mut left = pos;
    for _ in 0..21 {
        let prev = relative(left, axis.opposite());
        if level.block(prev).block() != block::NETHER_PORTAL.block() {
            break;
        }
        left = prev;
    }
    let mut bottom = left;
    for _ in 0..21 {
        let prev = relative(bottom, Direction::Down);
        if level.block(prev).block() != block::NETHER_PORTAL.block() {
            break;
        }
        bottom = prev;
    }
    let mut width = 0;
    let mut edge = bottom;
    while width <= 21 && level.block(edge).block() == block::NETHER_PORTAL.block() {
        if level.block(relative(edge, Direction::Down)).block() != block::OBSIDIAN.block() {
            return None;
        }
        width += 1;
        edge = relative(edge, axis);
    }
    (2..=21).contains(&width).then_some((bottom, width))
}

fn portal_supported(level: &BlockWorld<'_>, pos: BlockPos, axis: Direction) -> bool {
    let Some((mut row, width)) = portal_span(level, pos, axis) else {
        return false;
    };
    let obsidian = |at| level.block(at).block() == block::OBSIDIAN.block();
    for height in 0..=21 {
        let mut cell = row;
        let left = obsidian(relative(row, axis.opposite()));
        let mut portals = 0;
        let mut roof = true;
        for _ in 0..width {
            portals += usize::from(level.block(cell).block() == block::NETHER_PORTAL.block());
            roof &= obsidian(cell);
            cell = relative(cell, axis);
        }
        if roof {
            return height >= 3;
        }
        if portals != width || !left || !obsidian(cell) {
            return false;
        }
        row = relative(row, Direction::Up);
    }
    false
}

pub(in crate::block) static PORTAL: Behaviour = Behaviour {
    reshape: |level, change| {
        let axis = if change.state.get(AXIS) == Some(Axis::X) {
            Direction::East
        } else {
            Direction::South
        };
        if change.neighbour.block() != change.state.block()
            && (!change.direction.is_horizontal() || change.direction.axis() == axis.axis())
        {
            unless(portal_supported(level, change.pos, axis), change.state)
        } else {
            change.state
        }
    },
    ..LIVE
};

static PISTON_HEAD: Behaviour = Behaviour {
    supported: |level, pos, state| {
        let face = state.get(FACING).unwrap();
        let base = level.block(relative(pos, face.opposite()));
        let expected = if state.get(PISTON_TYPE) == Some(PistonKind::Sticky) {
            block::STICKY_PISTON
        } else {
            block::PISTON
        };
        base.get(FACING) == Some(face)
            && (base.block() == block::MOVING_PISTON.block()
                || base.block() == expected.block() && base.get(EXTENDED) == Some(true))
    },
    reshape: WALL_ATTACHMENT.reshape,
    ..LIVE
};

fn geyser_shape(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> BlockState {
    let base = level.block(relative(pos, Direction::Down));
    let shape = if !level.is_water_source(relative(pos, Direction::Up)) {
        SulfurVentPhase::Dry
    } else if base == block::LAVA {
        SulfurVentPhase::Continuous
    } else if base == block::MAGMA_BLOCK {
        if state.get(POTENT_SULFUR_STATE) == Some(SulfurVentPhase::Erupting) {
            SulfurVentPhase::Erupting
        } else {
            SulfurVentPhase::Dormant
        }
    } else {
        SulfurVentPhase::Wet
    };
    set(state, POTENT_SULFUR_STATE, shape)
}

static POTENT_SULFUR: Behaviour = Behaviour {
    placement: |context, block| {
        Some(geyser_shape(
            context.level,
            context.pos(),
            block.default_state(),
        ))
    },
    reshape: |level, change| geyser_shape(level, change.pos, change.state),
    ..LIVE
};

pub(super) fn family(name: &str) -> Option<&'static Behaviour> {
    Some(match name {
        "cake" => &CAKE,
        "tripwire_hook" => &WALL_ATTACHMENT,
        "shelf_mushroom" => &SHELF_MUSHROOM,
        "tripwire" => &TRIPWIRE,
        "redstone_wire" => &WIRE,
        "pointed_dripstone" => &POINTED_DRIPSTONE,
        "icicle" => &ICICLE,
        "sulfur_spike" => &SPIKE,
        "scaffolding" => &SCAFFOLDING,
        "farmland" => &FARMLAND,
        "dirt_path" => &EARTH,
        "nether_portal" => &PORTAL,
        "piston_head" => &PISTON_HEAD,
        "potent_sulfur" => &POTENT_SULFUR,
        "mushroom_stem" | "red_mushroom_block" | "brown_mushroom_block" => &HUGE_MUSHROOM,
        _ if name.ends_with("_pressure_plate") => &PRESSURE_PLATE,
        _ if name.ends_with("_candle_cake") || name == "candle_cake" => &CAKE,
        "mangrove_leaves" => &MANGROVE_LEAVES,
        _ if name.ends_with("_leaves") => &LEAVES,
        _ => return None,
    })
}
