//! Support and shape updates for blocks other than plants.

use crate::block::Host;
use glowberry_data::{
    Aabb, BlockState, TagKey, block,
    property::{
        ATTACHED, AXIS, Axis, BOTTOM, DISTANCE, Direction, PERSISTENT, POTENT_SULFUR_STATE,
        SulfurVentPhase, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{
    Behaviour, BlockWorld, has,
    plants::{break_unsupported, face_name, holds, schedule_unsupported, schedule_water},
    set, unless, waterlog,
};
use crate::block::{DirectionExt, Effect, HORIZONTAL, NEIGHBOUR_ORDER, Support, flags, relative};

use super::reshape_from_below;

impl<W: Host> Behaviour<W> {
    pub const CAKE: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const SHELF_MUSHROOM: Self = Self::WALL_ATTACHMENT;
}

pub fn spike_direction(state: BlockState) -> Direction {
    if state.get(VERTICAL_DIRECTION) == Some(VerticalDirection::Up) {
        Direction::Up
    } else {
        Direction::Down
    }
}

pub fn spike(state: BlockState, direction: Direction) -> bool {
    has(tags::block::SPELEOTHEMS, state) && spike_direction(state) == direction
}

fn spike_supported<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    let tip = spike_direction(state);
    let base = level.block(relative(pos, tip.opposite()));
    holds(level, pos, tip.opposite(), Support::Full)
        || base.block() == state.block() && spike(base, tip)
}

fn spike_shape<W: Host>(
    level: &BlockWorld<'_, W>,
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

impl<W: Host> Behaviour<W> {
    pub const SPIKE: Self = Behaviour {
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
            if change.direction == tip.opposite()
                && !spike_supported(level, change.pos, change.state)
            {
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
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const POINTED_DRIPSTONE: Self = Self::SPIKE;
}

pub fn spike_start<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    level
        .block(relative(pos, spike_direction(state).opposite()))
        .block()
        != state.block()
}

pub fn drop_spike<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, mut state: BlockState) {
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

impl<W: Host> Behaviour<W> {
    pub const ICICLE: Self = Self::SPIKE;
}

fn scaffolding_distance<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> u8 {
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

fn scaffolding_shape<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    distance: u8,
) -> BlockState {
    let bottom =
        distance != 0 && level.block(relative(pos, Direction::Down)).block() != state.block();
    set(set(state, DISTANCE, distance), BOTTOM, bottom)
}

impl<W: Host> Behaviour<W> {
    pub const SCAFFOLDING: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

fn earth_supported<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    const FARMLAND: TagKey = tags::block::MAINTAINS_FARMLAND;
    let above = level.block(relative(pos, Direction::Up));
    !above.data().is_solid()
        || if state.block() == block::FARMLAND.block() {
            has(FARMLAND, above)
        } else {
            above.block().name().ends_with("_fence_gate")
        }
}

pub fn turn_to_dirt<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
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

impl<W: Host> Behaviour<W> {
    pub const EARTH: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const FARMLAND: Self = Self::EARTH;
}

impl<W: Host> Behaviour<W> {
    pub const HUGE_MUSHROOM: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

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

fn leaf_shape<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> BlockState {
    let distance = NEIGHBOUR_ORDER
        .into_iter()
        .map(|face| leaf_distance(level.block(relative(pos, face))) + 1)
        .min()
        .unwrap()
        .min(7);
    set(state, DISTANCE, distance)
}

impl<W: Host> Behaviour<W> {
    pub const MANGROVE_LEAVES: Self = Self::LEAVES;
}

impl<W: Host> Behaviour<W> {
    pub const LEAVES: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

fn portal_span<W: Host>(
    level: &BlockWorld<'_, W>,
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

fn portal_supported<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, axis: Direction) -> bool {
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

impl<W: Host> Behaviour<W> {
    pub const PORTAL: Self = Behaviour {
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
        ..Behaviour::LIVE
    };
}

fn geyser_shape<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
) -> BlockState {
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

impl<W: Host> Behaviour<W> {
    pub const POTENT_SULFUR: Self = Behaviour {
        placement: |context, block| {
            Some(geyser_shape(
                context.level,
                context.pos(),
                block.default_state(),
            ))
        },
        reshape: |level, change| geyser_shape(level, change.pos, change.state),
        ..Behaviour::LIVE
    };
}
