//! Families whose placement reads only the click and the look.

use crate::block::Host;
use glowberry_data::{
    BlockState, TagKey, block,
    property::{
        AXIS, CANDLES, Direction, FACING, LAYERS, LIT, SIGNAL_FIRE, SLAB_TYPE,
        SNOWY as SNOWY_PROPERTY, SlabLayer, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, has, set, unless, waterlog};
use crate::block::behaviour::default_replaceable;
use crate::block::{
    BlockWorld, DirectionExt, NeighbourChange, Placing, Support, relative, shape::face_supports,
};

/// Blocks that only fill with water: lanterns' and chains' plainer cousins.
impl<W: Host> Behaviour<W> {
    pub const WATERLOGGABLE: Self = Behaviour {
        placement: |context, block| Some(waterlog(context, block.default_state())),
        ..Behaviour::DEFAULT
    };
}

/// Logs, pillars and chains: lie along the clicked face's axis.
impl<W: Host> Behaviour<W> {
    pub const PILLAR: Self = Behaviour {
        placement: |context, block| {
            let axis = context.face().axis();
            Some(waterlog(context, set(block.default_state(), AXIS, axis)))
        },
        ..Behaviour::DEFAULT
    };
}

/// The upper half of a block is where a slab, stair or trapdoor goes when
/// the click lands on a side's upper half or under a block.
pub(super) fn upper_half<W: Host>(context: &Placing<'_, '_, W>) -> bool {
    let face = context.face();
    face == Direction::Down || face != Direction::Up && context.click_height() > 0.5
}

/// Slabs: a bottom or top half, or a double slab when placed into
/// a matching half slab.
impl<W: Host> Behaviour<W> {
    pub const SLAB: Self = Behaviour {
        placement: |context, block| {
            let existing = context.block(context.pos());
            if existing.block() == block {
                let double = set(existing, SLAB_TYPE, SlabLayer::Double);
                return Some(set(double, WATERLOGGED, false));
            }
            let half = if upper_half(context) {
                SlabLayer::Top
            } else {
                SlabLayer::Bottom
            };
            Some(waterlog(
                context,
                set(block.default_state(), SLAB_TYPE, half),
            ))
        },
        replaceable: |context, state| {
            let kind = state.get(SLAB_TYPE);
            if kind == Some(SlabLayer::Double) || context.item.item() != state.block().as_item() {
                return false;
            }
            if !context.into_clicked {
                return true;
            }
            // Clicking the open half of a slab fills it in.
            let above = context.click_height() > 0.5;
            let face = context.face();
            if kind == Some(SlabLayer::Bottom) {
                face == Direction::Up || above && face.is_horizontal()
            } else {
                face == Direction::Down || !above && face.is_horizontal()
            }
        },
        ..Behaviour::DEFAULT
    };
}

/// Furnaces, carved pumpkins, looms and the like: face the player.
impl<W: Host> Behaviour<W> {
    pub const HORIZONTAL_AWAY: Self = Behaviour {
        placement: |context, block| {
            let facing = context.look_horizontal().opposite();
            Some(waterlog(
                context,
                set(block.default_state(), FACING, facing),
            ))
        },
        ..Behaviour::DEFAULT
    };
}

/// Carpets: anything but air below.
impl<W: Host> Behaviour<W> {
    pub const CARPET: Self = Behaviour {
        supported: |level, pos, _| !level.block(relative(pos, Direction::Down)).data().is_air(),
        reshape: |level, update| {
            let survives = (Behaviour::<W>::CARPET.supported)(level, update.pos, update.state);
            unless(survives, update.state)
        },
        ..Behaviour::DEFAULT
    };
}

/// Whether the block below `pos` is in the soil tag `soil`.
fn on_soil<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, soil: TagKey) -> bool {
    has(soil, level.block(relative(pos, Direction::Down)))
}

/// Plants come away (to air, in creative) once their soil goes.
fn wilt<W: Host>(level: &BlockWorld<'_, W>, update: NeighbourChange) -> BlockState {
    let survives = (level.rules.behaviour(update.state).supported)(level, update.pos, update.state);
    unless(survives, update.state)
}

/// Flowers and grass need soil below.
impl<W: Host> Behaviour<W> {
    pub const VEGETATION: Self = Behaviour {
        supported: |level, pos, _| on_soil(level, pos, tags::block::SUPPORTS_VEGETATION),
        reshape: wilt,
        ..Behaviour::DEFAULT
    };
}

/// Azaleas grow on a wider soil list, clay and moss included.
impl<W: Host> Behaviour<W> {
    pub const AZALEA: Self = Behaviour {
        supported: |level, pos, _| on_soil(level, pos, tags::block::SUPPORTS_AZALEA),
        reshape: wilt,
        ..Behaviour::DEFAULT
    };
}

/// Wither roses also take to netherrack and soul soil.
impl<W: Host> Behaviour<W> {
    pub const WITHER_ROSE: Self = Behaviour {
        supported: |level, pos, _| on_soil(level, pos, tags::block::SUPPORTS_WITHER_ROSE),
        reshape: wilt,
        ..Behaviour::DEFAULT
    };
}

/// Candles stand on a point of the block below and gather up to four to
/// a block when placed into each other. Vanilla only checks the support
/// when placing: a candle stays put when the block under it goes.
impl<W: Host> Behaviour<W> {
    pub const CANDLE: Self = Behaviour {
        schedule_neighbour_ticks: crate::block::vanilla::schedule_water,
        placement: |context, block| {
            let existing = context.block(context.pos());
            match existing.get(CANDLES) {
                Some(count) if existing.block() == block => {
                    Some(set(existing, CANDLES, count % 4 + 1))
                }
                _ => Some(waterlog(context, block.default_state())),
            }
        },
        replaceable: |context, state| {
            let more = state.get(CANDLES).is_some_and(|count| count < 4);
            let same = context.item.item() == state.block().as_item();
            (more && same && !context.sneaking()) || default_replaceable(context, state)
        },
        supported: |level, pos, _| {
            let below = level.block(relative(pos, Direction::Down));
            level
                .rules
                .face_supports(below, Direction::Up, Support::Centre)
        },
        ..Behaviour::DEFAULT
    };
}

/// Amethyst buds and clusters grow out of the face clicked, from a sturdy
/// face.
impl<W: Host> Behaviour<W> {
    pub const AMETHYST: Self = Behaviour {
        schedule_neighbour_ticks: crate::block::vanilla::schedule_water,
        placement: |context, block| {
            Some(waterlog(
                context,
                set(block.default_state(), FACING, context.face()),
            ))
        },
        supported: |level, pos, state| {
            let out = state.get(FACING).unwrap_or(Direction::Up);
            let base = level.block(relative(pos, out.opposite()));
            level.rules.face_supports(base, out, Support::Full)
        },
        reshape: |level, update| {
            let out = update.state.get(FACING).unwrap_or(Direction::Up);
            let held = level
                .rules
                .face_supports(update.neighbour, out, Support::Full);
            unless(update.direction != out.opposite() || held, update.state)
        },
        ..Behaviour::DEFAULT
    };
}
/// Whether snow can lie on top of `below`: on full tops and full snow, never
/// on ice, always on honey, mud and soul sand.
pub fn snow_rests_on(below: BlockState) -> bool {
    if has(tags::block::CANNOT_SUPPORT_SNOW_LAYER, below) {
        return false;
    }
    has(tags::block::SUPPORT_OVERRIDE_SNOW_LAYER, below)
        || face_supports(below.data().collision.boxes(), Direction::Up, Support::Full)
        || below.block() == block::SNOW.block() && below.get(LAYERS) == Some(8)
}

/// Snow layers stack when placed into each other and melt away (to air,
/// in creative) without something to rest on.
impl<W: Host> Behaviour<W> {
    pub const SNOW_LAYER: Self = Behaviour {
        placement: |context, block| {
            let existing = context.block(context.pos());
            Some(match existing.get(LAYERS) {
                Some(layers) if existing.block() == block => {
                    set(existing, LAYERS, (layers + 1).min(8))
                }
                _ => block.default_state(),
            })
        },
        replaceable: |context, state| {
            let layers = state.get(LAYERS).unwrap_or(8);
            let stacking = context.item.item() == state.block().as_item() && layers < 8;
            match stacking {
                false => layers == 1,
                true => !context.into_clicked || context.face() == Direction::Up,
            }
        },
        supported: |level, pos, _| snow_rests_on(level.block(relative(pos, Direction::Down))),
        reshape: |level, update| {
            let below = level.block(relative(update.pos, Direction::Down));
            let below = match update.direction {
                Direction::Down => update.neighbour,
                _ => below,
            };
            unless(snow_rests_on(below), update.state)
        },
        ..Behaviour::DEFAULT
    };
}

/// Grass, mycelium and podzol turn snowy under snow.
impl<W: Host> Behaviour<W> {
    pub const SNOWY: Self = Behaviour {
        placement: |context, block| {
            let above = context.block(relative(context.pos(), Direction::Up));
            Some(set(
                block.default_state(),
                SNOWY_PROPERTY,
                has(tags::block::SNOW, above),
            ))
        },
        reshape: |_, update| match update.direction {
            Direction::Up => set(
                update.state,
                SNOWY_PROPERTY,
                has(tags::block::SNOW, update.neighbour),
            ),
            _ => update.state,
        },
        ..Behaviour::DEFAULT
    };
}

/// Anvils lie across the player's view.
impl<W: Host> Behaviour<W> {
    pub const ANVIL: Self = Behaviour {
        placement: |context, block| {
            Some(set(
                block.default_state(),
                FACING,
                context.look_horizontal().clockwise(),
            ))
        },
        ..Behaviour::GRAVITY
    };
}

/// Campfires face the player, go out in water and signal over hay.
impl<W: Host> Behaviour<W> {
    pub const CAMPFIRE: Self = Behaviour {
        interior_effect: Some(|state| {
            state
                .get(LIT)?
                .then_some(crate::block::InsideEffect::damage(
                    glowberry_data::DamageKind::Campfire,
                    if state.block() == block::SOUL_CAMPFIRE.block() {
                        2.
                    } else {
                        1.
                    },
                ))
        }),
        schedule_neighbour_ticks: crate::block::vanilla::schedule_water,
        placement: |context, block| {
            let wet = context.in_water();
            let below = context.block(relative(context.pos(), Direction::Down));
            let fire = set(block.default_state(), FACING, context.look_horizontal());
            let fire = set(set(fire, WATERLOGGED, wet), LIT, !wet);
            Some(set(
                fire,
                SIGNAL_FIRE,
                below.block() == block::HAY_BLOCK.block(),
            ))
        },
        reshape: |_, update| match update.direction {
            Direction::Down => {
                let hay = update.neighbour.block() == block::HAY_BLOCK.block();
                set(update.state, SIGNAL_FIRE, hay)
            }
            _ => update.state,
        },
        ..Behaviour::DEFAULT
    };
}
