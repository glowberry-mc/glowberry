//! Plant growth, harvesting and support checks.

use crate::block::Host;
use glowberry_data::{
    BlockId, BlockState, FluidId, Property, block,
    property::{
        AGE, BOTTOM, DOUBLE_BLOCK_HALF, Direction, EGGS, FACING, FLOWER_AMOUNT, HANGING, PICKLES,
        SEGMENT_AMOUNT, TallHalf, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, BlockWorld, Placing, has, set, unless, waterlog};
use crate::block::{
    DirectionExt, Effect, HORIZONTAL, NEIGHBOUR_ORDER, NeighbourChange, Support, flags, relative,
};

fn below<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> BlockState {
    level.block(relative(pos, Direction::Down))
}

pub(super) use crate::block::vanilla::{face_name, holds, reshape_unsupported, survives};
pub(super) fn schedule_unsupported<W: Host>(
    level: &mut BlockWorld<'_, W>,
    change: NeighbourChange,
) {
    if !survives(level, change.pos, change.state) {
        level.schedule_shape_tick(change, 1);
    }
}

pub(super) fn break_unsupported<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
) {
    if !survives(level, pos, state) {
        level.break_unsupported(pos);
    }
}

pub(super) use crate::block::vanilla::schedule_water;

macro_rules! tag {
    ($name:ident, $state:expr) => {
        has(glowberry_data::tags::block::$name, $state)
    };
}

pub mod chorus;
pub mod columns;
mod dripleaf;
pub mod faces;
macro_rules! plants_on {
    ($($family:ident: $tag:ident),+ $(,)?) => {
        impl<W:Host> Behaviour<W> { $(pub const $family: Self = Behaviour {
            supported: |level, pos, _| tag!($tag, below(level, pos)),
            reshape: reshape_unsupported,
            ..Behaviour::LIVE
        };)+ }
    };
}

plants_on! {
    DRY_PLANT: SUPPORTS_DRY_VEGETATION,
    CRIMSON_ROOTS: SUPPORTS_CRIMSON_ROOTS,
    WARPED_ROOTS: SUPPORTS_WARPED_ROOTS,
    NETHER_SPROUTS: SUPPORTS_NETHER_SPROUTS,
}

impl<W: Host> Behaviour<W> {
    pub const CROP: Self = Behaviour {
        supported: |level, pos, _| {
            tag!(SUPPORTS_CROPS, below(level, pos)) && level.brightness(pos) >= 8
        },
        reshape: reshape_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const STEM: Self = Behaviour {
        supported: Behaviour::<W>::ATTACHED_STEM.supported,
        reshape: reshape_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const ATTACHED_STEM: Self = Behaviour {
        supported: |level, pos, state| {
            let base = below(level, pos);
            if state.block() == block::ATTACHED_MELON_STEM.block()
                || state.block() == block::MELON_STEM.block()
            {
                tag!(SUPPORTS_MELON_STEM, base)
            } else {
                tag!(SUPPORTS_PUMPKIN_STEM, base)
            }
        },
        reshape: |level, change| {
            if change.state.get(FACING) == Some(change.direction) {
                let (fruit, stem) = if change.state.block() == block::ATTACHED_MELON_STEM.block() {
                    (block::MELON, block::MELON_STEM)
                } else {
                    (block::PUMPKIN, block::PUMPKIN_STEM)
                };
                if change.neighbour.block() != fruit.block() {
                    return set(stem, AGE, 7);
                }
            }
            reshape_unsupported(level, change)
        },
        ..Behaviour::LIVE
    };
}

pub fn upper(state: BlockState) -> bool {
    state.get(DOUBLE_BLOCK_HALF) == Some(TallHalf::Upper)
}

fn lower_half<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, state: BlockState) -> bool {
    let base = below(level, pos);
    base.block() == state.block() && !upper(base)
}

fn reshape_two_halves<W: Host>(level: &BlockWorld<'_, W>, change: NeighbourChange) -> BlockState {
    let state = change.state;
    let above = if upper(state) {
        Direction::Down
    } else {
        Direction::Up
    };
    let paired = change.direction != above
        || change.neighbour.block() == state.block() && upper(state) != upper(change.neighbour);
    let valid = paired && survives(level, change.pos, state);
    unless(valid, state)
}

impl<W: Host> Behaviour<W> {
    pub const PITCHER_CROP: Self = Behaviour {
        supported: |level, pos, state| {
            if upper(state) {
                lower_half(level, pos, state)
            } else {
                (Behaviour::<W>::CROP.supported)(level, pos, state)
            }
        },
        reshape: |level, change| {
            if change.state.get(AGE).is_some_and(|age| age >= 3) {
                reshape_two_halves(level, change)
            } else {
                reshape_unsupported(level, change)
            }
        },
        before_break: Behaviour::<W>::DOUBLE_PLANT.before_break,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const FUNGUS: Self = Behaviour {
        supported: |level, pos, state| {
            if state.block() == block::CRIMSON_FUNGUS.block() {
                tag!(SUPPORTS_CRIMSON_FUNGUS, below(level, pos))
            } else {
                tag!(SUPPORTS_WARPED_FUNGUS, below(level, pos))
            }
        },
        reshape: reshape_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const MUSHROOM: Self = Behaviour {
        supported: |level, pos, _| {
            below(level, pos) == block::HONEY_BLOCK
                || holds(level, pos, Direction::Down, Support::Full)
        },
        reshape: reshape_unsupported,
        ..Behaviour::DEFAULT
    };
}

impl<W: Host> Behaviour<W> {
    pub const NETHER_WART: Self = Behaviour {
        supported: |level, pos, _| tag!(SUPPORTS_NETHER_WART, below(level, pos)),
        reshape: reshape_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const COCOA: Self = Behaviour {
        placement: |context, block| {
            context
                .look_order()
                .into_iter()
                .filter(|face| face.is_horizontal())
                .find_map(|face| {
                    let state = set(block.default_state(), FACING, face);
                    survives(context.level, context.pos(), state).then_some(state)
                })
        },
        supported: |level, pos, state| {
            state
                .get(FACING)
                .is_some_and(|face| tag!(SUPPORTS_COCOA, level.block(relative(pos, face))))
        },
        reshape: |level, change| {
            if change.state.get(FACING) == Some(change.direction) {
                reshape_unsupported(level, change)
            } else {
                change.state
            }
        },
        ..Behaviour::LIVE
    };
}

fn stack_petals<W: Host>(
    context: &Placing<'_, '_, W>,
    block: BlockId,
    amount: Property<u8>,
) -> Option<BlockState> {
    let current = context.block(context.pos());
    if current.block() == block {
        current.with(amount, (current.get(amount)? + 1).min(4))
    } else {
        Some(set(
            block.default_state(),
            FACING,
            context.look_horizontal().opposite(),
        ))
    }
}

fn can_stack_petals<W: Host>(
    context: &Placing<'_, '_, W>,
    state: BlockState,
    amount: Property<u8>,
) -> bool {
    !context.sneaking()
        && context.item.item() == state.block().as_item()
        && state.get(amount).is_some_and(|count| count < 4)
        || crate::block::behaviour::default_replaceable(context, state)
}

impl<W: Host> Behaviour<W> {
    pub const FLOWER_BED: Self = Behaviour {
        placement: |context, block| stack_petals(context, block, FLOWER_AMOUNT),
        replaceable: |context, state| can_stack_petals(context, state, FLOWER_AMOUNT),
        ..Behaviour::VEGETATION
    };
}

impl<W: Host> Behaviour<W> {
    pub const LEAF_LITTER: Self = Behaviour {
        placement: |context, block| stack_petals(context, block, SEGMENT_AMOUNT),
        replaceable: |context, state| can_stack_petals(context, state, SEGMENT_AMOUNT),
        supported: |level, pos, _| holds(level, pos, Direction::Down, Support::Full),
        reshape: reshape_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const MANGROVE_PROPAGULE: Self = Behaviour {
        placement: |context, block| Some(waterlog(context, set(block.default_state(), AGE, 4))),
        supported: |level, pos, state| {
            if state.get(HANGING) == Some(true) {
                tag!(
                    SUPPORTS_HANGING_MANGROVE_PROPAGULE,
                    level.block(relative(pos, Direction::Up))
                )
            } else {
                tag!(SUPPORTS_MANGROVE_PROPAGULE, below(level, pos))
            }
        },
        reshape: reshape_unsupported,
        schedule_neighbour_ticks: schedule_water,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const SPORE_BLOSSOM: Self = Behaviour {
        supported: |level, pos, _| {
            !tag!(
                UNSTABLE_BOTTOM_CENTER,
                level.block(relative(pos, Direction::Up))
            ) && holds(level, pos, Direction::Up, Support::Centre)
                && !level.is_water(pos)
        },
        reshape: |level, change| {
            if change.direction == Direction::Up {
                reshape_unsupported(level, change)
            } else {
                change.state
            }
        },
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const HANGING_ROOTS: Self = Behaviour {
        placement: Behaviour::<W>::WATERLOGGABLE.placement,
        supported: |level, pos, _| holds(level, pos, Direction::Up, Support::Full),
        reshape: |level, change| {
            if change.direction == Direction::Up {
                reshape_unsupported(level, change)
            } else {
                change.state
            }
        },
        schedule_neighbour_ticks: |level, change| {
            if change.direction != Direction::Up || survives(level, change.pos, change.state) {
                schedule_water(level, change);
            }
        },
        ..Behaviour::LIVE
    };
}

fn seagrass_base<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos) -> bool {
    holds(level, pos, Direction::Down, Support::Full)
        && !tag!(CANNOT_SUPPORT_SEAGRASS, below(level, pos))
}

impl<W: Host> Behaviour<W> {
    pub const SEAGRASS: Self = Behaviour {
        placement: |context, block| {
            let pos = context.pos();
            (context.level.is_water(pos) && context.block(pos).data().fluid.amount() == 8)
                .then(|| block.default_state())
        },
        supported: |level, pos, _| seagrass_base(level, pos),
        reshape: reshape_unsupported,
        schedule_neighbour_ticks: |level, change| {
            if seagrass_base(level, change.pos) {
                level.schedule_fluid(change.pos, FluidId::WATER, 5);
            }
        },
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const TALL_SEAGRASS: Self = Behaviour {
        supported: |level, pos, state| {
            if upper(state) {
                lower_half(level, pos, state)
            } else {
                seagrass_base(level, pos)
                    && level.is_water(pos)
                    && level.block(pos).data().fluid.amount() == 8
            }
        },
        reshape: reshape_two_halves,
        before_break: Behaviour::<W>::DOUBLE_PLANT.before_break,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    /// Up to four eggs share a block. The host hatches and tramples them.
    pub const TURTLE_EGG: Self = Behaviour {
        placement: |context, block| {
            let current = context.block(context.pos());
            if current.block() == block {
                current.with(EGGS, (current.get(EGGS)? + 1).min(4))
            } else {
                Some(block.default_state())
            }
        },
        replaceable: |context, state| {
            !context.sneaking()
                && context.item.item() == state.block().as_item()
                && state.get(EGGS) != Some(4)
        },
        after_break: |level, pos, state, _| {
            crack_egg(level, pos, state);
        },
        ..Behaviour::LIVE
    };
}

/// Takes one egg from a clutch and leaves the rest where they were.
fn crack_egg<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    if let Some(left) = state.get(EGGS).filter(|&eggs| eggs > 1)
        && let Some(state) = state.with(EGGS, left - 1)
    {
        level.set_block(pos, state, flags::SEND);
    }
}

impl<W: Host> Behaviour<W> {
    pub const SEA_PICKLE: Self = Behaviour {
        placement: |context, block| {
            let current = context.block(context.pos());
            if current.block() == block {
                let count = current.get(PICKLES)?;
                current.with(PICKLES, (count + 1).min(4))
            } else {
                Some(waterlog(context, block.default_state()))
            }
        },
        replaceable: |context, state| {
            !context.sneaking()
                && context.item.item() == state.block().as_item()
                && state.get(PICKLES) != Some(4)
        },
        supported: |level, pos, _| {
            below(level, pos)
                .data()
                .collision
                .boxes()
                .iter()
                .any(|shape| shape.max[1] >= 1.0 && shape.min[1] < 1.0)
                || holds(level, pos, Direction::Down, Support::Full)
        },
        reshape: reshape_unsupported,
        schedule_neighbour_ticks: |level, change| {
            if survives(level, change.pos, change.state) {
                schedule_water(level, change);
            }
        },
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const LILY_PAD: Self = Behaviour {
        supported: |level, pos, _| {
            let base = relative(pos, Direction::Down);
            let support = level.block(base);
            let fluid = support.data().fluid;
            (fluid.is_source() && tags::fluid::SUPPORTS_LILY_PAD.contains(fluid.kind().0)
                || tag!(SUPPORTS_LILY_PAD, support))
                && level.block(pos).data().fluid.is_empty()
        },
        reshape: reshape_unsupported,
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const FROGSPAWN: Self = Behaviour {
        supported: |level, pos, _| {
            let base = relative(pos, Direction::Down);
            let support = level.block(base);
            let fluid = support.data().fluid;
            (fluid.is_source() && tags::fluid::SUPPORTS_FROGSPAWN.contains(fluid.kind().0)
                || tag!(SUPPORTS_FROGSPAWN, support))
                && level.block(pos).data().fluid.is_empty()
        },
        reshape: reshape_unsupported,
        on_write: |level, pos, _, _| {
            if let Some(rng) = level.block_random() {
                let delay = 3600 + W::block_roll(rng, 8400) as u32;
                level.schedule_tick(pos, delay);
            }
        },
        scheduled_tick: |level, pos, state| {
            let count = (level.behaviour(state).supported)(level, pos, state).then(|| {
                level
                    .block_random()
                    .map_or(0, |rng| 2 + W::block_roll(rng, 4)) as u8
            });
            level.set_block(pos, block::AIR, flags::DEFAULT);
            level.emit_game_event(pos, glowberry_data::game_event::BLOCK_DESTROY, state);
            let Some(count) = count else { return };
            level.play_sound(None, pos, "minecraft:block.frogspawn.hatch", 1.0, 1.0);
            level.emit(Effect::Hatch {
                pos,
                young: "minecraft:tadpole",
                count,
                yaw: None,
            });
        },
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const SMALL_DRIPLEAF: Self = Behaviour {
        placement: |context, block| {
            super::tall::room_above(context).then(|| {
                waterlog(
                    context,
                    set(
                        block.default_state(),
                        FACING,
                        context.look_horizontal().opposite(),
                    ),
                )
            })
        },
        supported: |level, pos, state| {
            if upper(state) {
                lower_half(level, pos, state)
            } else {
                let base = below(level, pos);
                tag!(SUPPORTS_SMALL_DRIPLEAF, base)
                    || level.is_water_source(pos) && has(tags::block::SUPPORTS_VEGETATION, base)
            }
        },
        reshape: reshape_two_halves,
        after_place: |level, pos, state| {
            let above = relative(pos, Direction::Up);
            let top = set(state, DOUBLE_BLOCK_HALF, TallHalf::Upper);
            level.set_block(
                above,
                set(top, WATERLOGGED, level.is_water(above)),
                flags::DEFAULT,
            );
        },
        before_break: Behaviour::<W>::DOUBLE_PLANT.before_break,
        schedule_neighbour_ticks: schedule_water,
        ..Behaviour::LIVE
    };
}

fn big_dripleaf(state: BlockState) -> bool {
    [
        block::BIG_DRIPLEAF.block(),
        block::BIG_DRIPLEAF_STEM.block(),
    ]
    .contains(&state.block())
}

impl<W: Host> Behaviour<W> {
    pub const BIG_DRIPLEAF: Self = Behaviour {
        scheduled_tick: dripleaf::tick,
        neighbour_changed: dripleaf::power,
        stood_on: Some(dripleaf::stand),
        projectile_hit: Some(dripleaf::hit),
        placement: |context, block| {
            let base = below(context.level, context.pos());
            let facing = if big_dripleaf(base) {
                base.get(FACING).unwrap()
            } else {
                context.look_horizontal().opposite()
            };
            Some(waterlog(
                context,
                set(block.default_state(), FACING, facing),
            ))
        },
        supported: |level, pos, _| {
            let base = below(level, pos);
            big_dripleaf(base) || tag!(SUPPORTS_BIG_DRIPLEAF, base)
        },
        reshape: |level, change| match change.direction {
            Direction::Down => reshape_unsupported(level, change),
            Direction::Up if change.neighbour.block() == change.state.block() => set(
                set(
                    block::BIG_DRIPLEAF_STEM,
                    FACING,
                    change.state.get(FACING).unwrap(),
                ),
                WATERLOGGED,
                change.state.get(WATERLOGGED).unwrap(),
            ),
            _ => change.state,
        },
        schedule_neighbour_ticks: |level, change| {
            if change.direction != Direction::Down || survives(level, change.pos, change.state) {
                schedule_water(level, change);
            }
        },
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const BIG_DRIPLEAF_STEM: Self = Behaviour {
        supported: |level, pos, state| {
            let base = below(level, pos);
            (base.block() == state.block() || tag!(SUPPORTS_BIG_DRIPLEAF, base))
                && big_dripleaf(level.block(relative(pos, Direction::Up)))
        },
        schedule_neighbour_ticks: |level, change| {
            if !change.direction.is_horizontal() {
                schedule_unsupported(level, change);
            }
            schedule_water(level, change);
        },
        scheduled_tick: break_unsupported,
        ..Behaviour::LIVE
    };
}

fn moss_sides<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    mut state: BlockState,
) -> BlockState {
    let base = state.get(BOTTOM) == Some(true);
    let below = below(level, pos);
    let above = level.block(relative(pos, Direction::Up));
    let mut any = base;
    for face in HORIZONTAL {
        let name = face_name(face);
        let side = if !faces::wall_attaches(level, pos, face) {
            "none"
        } else if base {
            if above.block() == state.block()
                && above.get(BOTTOM) == Some(false)
                && above.get_str(name) != Some("none")
            {
                "tall"
            } else {
                "low"
            }
        } else if below.get_str(name) == Some("none") {
            "none"
        } else {
            state.get_str(name).unwrap()
        };
        any |= side != "none";
        state = state.with_str(name, side).unwrap();
    }
    unless(any, state)
}

impl<W: Host> Behaviour<W> {
    pub const PALE_MOSS_CARPET: Self = Behaviour {
        placement: |context, block| {
            Some(moss_sides(
                context.level,
                context.pos(),
                block.default_state(),
            ))
        },
        supported: |level, pos, state| {
            let base = below(level, pos);
            if state.get(BOTTOM) == Some(true) {
                !base.data().is_air()
            } else {
                base.block() == state.block() && base.get(BOTTOM) == Some(true)
            }
        },
        reshape: |level, change| {
            if survives(level, change.pos, change.state) {
                moss_sides(level, change.pos, change.state)
            } else {
                block::AIR
            }
        },
        ..Behaviour::LIVE
    };
}

impl<W: Host> Behaviour<W> {
    pub const DRY_GRASS: Self = Self::DRY_PLANT;
}
