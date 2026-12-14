//! Families whose placement reads only the click and the look.

use glowberry_data::{
    BlockState, TagKey, block,
    property::{
        AXIS, BlockHalf, CANDLES, Direction, ENABLED, FACING, HALF, LAYERS, LIT, SIGNAL_FIRE,
        SLAB_TYPE, SNOWY as SNOWY_PROPERTY, SlabLayer, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{Behaviour, has, redstone, set, toggle_open, unless, waterlog};
use crate::block::behaviour::default_replaceable;
use crate::block::{
    BlockWorld, DirectionExt, NeighbourChange, Placing, Support, relative, shape::face_supports,
};

/// Blocks that only fill with water: lanterns' and chains' plainer cousins.
pub static WATERLOGGABLE: Behaviour = Behaviour {
    placement: |context, block| Some(waterlog(context, block.default_state())),
    ..Behaviour::DEFAULT
};

/// Logs, pillars and chains: lie along the clicked face's axis.
pub static PILLAR: Behaviour = Behaviour {
    placement: |context, block| {
        let axis = context.face().axis();
        Some(waterlog(context, set(block.default_state(), AXIS, axis)))
    },
    ..Behaviour::DEFAULT
};

/// The upper half of a block is where a slab, stair or trapdoor goes when
/// the click lands on a side's upper half or under a block.
pub(super) fn upper_half(context: &Placing<'_, '_>) -> bool {
    let face = context.face();
    face == Direction::Down || face != Direction::Up && context.click_height() > 0.5
}

/// Slabs: a bottom or top half, or a double slab when placed into
/// a matching half slab.
pub static SLAB: Behaviour = Behaviour {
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

/// Trapdoors: hinged on the clicked side, or flat against the block
/// above or below. Power opens them.
pub static TRAPDOOR: Behaviour = Behaviour {
    interact: toggle_open,
    neighbour_changed: redstone::trapdoor_changed,
    placement: |context, block| {
        let face = context.face();
        let state = block.default_state();
        let state = if !context.into_clicked && face.is_horizontal() {
            let half = if context.click_height() > 0.5 {
                BlockHalf::Top
            } else {
                BlockHalf::Bottom
            };
            set(set(state, FACING, face), HALF, half)
        } else {
            let half = if face == Direction::Up {
                BlockHalf::Bottom
            } else {
                BlockHalf::Top
            };
            let facing = context.look_horizontal().opposite();
            set(set(state, FACING, facing), HALF, half)
        };
        let powered = context.level.is_powered(context.pos());
        Some(waterlog(context, redstone::placed(state, powered)))
    },
    ..Behaviour::DEFAULT
};

/// Furnaces, carved pumpkins, looms and the like: face the player.
pub static HORIZONTAL_AWAY: Behaviour = Behaviour {
    placement: |context, block| {
        let facing = context.look_horizontal().opposite();
        Some(waterlog(
            context,
            set(block.default_state(), FACING, facing),
        ))
    },
    ..Behaviour::DEFAULT
};

/// Dispensers, droppers, pistons and barrels: face the player in 3D.
pub static LOOKING_AWAY: Behaviour = Behaviour {
    placement: |context, block| {
        let facing = context.look_nearest().opposite();
        Some(waterlog(
            context,
            set(block.default_state(), FACING, facing),
        ))
    },
    ..Behaviour::DEFAULT
};

/// Observers: face where the player looks, so its face watches the far side.
pub static LOOKING: Behaviour = Behaviour {
    placement: |context, block| {
        let facing = context.look_nearest();
        Some(set(block.default_state(), FACING, facing))
    },
    ..Behaviour::DEFAULT
};

/// Shulker boxes, end rods and lightning rods: point out of the clicked face.
/// End rods flip to stack on an end rod that points the same way.
pub static CLICKED_FACE: Behaviour = Behaviour {
    placement: |context, block| {
        let face = context.face();
        let behind = context.block(relative(context.pos(), face.opposite()));
        let facing = if behind.block() == block
            && behind.get(FACING) == Some(face)
            && block.name() == "minecraft:end_rod"
        {
            face.opposite()
        } else {
            face
        };
        Some(waterlog(
            context,
            set(block.default_state(), FACING, facing),
        ))
    },
    ..Behaviour::DEFAULT
};

/// Carpets: anything but air below.
pub static CARPET: Behaviour = Behaviour {
    supported: |level, pos, _| !level.block(relative(pos, Direction::Down)).data().is_air(),
    reshape: |level, update| {
        let survives = (CARPET.supported)(level, update.pos, update.state);
        unless(survives, update.state)
    },
    ..Behaviour::DEFAULT
};

/// Whether the block below `pos` is in the soil tag `soil`.
fn on_soil(level: &BlockWorld<'_>, pos: BlockPos, soil: TagKey) -> bool {
    has(soil, level.block(relative(pos, Direction::Down)))
}

/// Plants come away (to air, in creative) once their soil goes.
fn wilt(level: &BlockWorld<'_>, update: NeighbourChange) -> BlockState {
    let survives = (level.rules.behaviour(update.state).supported)(level, update.pos, update.state);
    unless(survives, update.state)
}

/// Flowers and grass need soil below.
pub static VEGETATION: Behaviour = Behaviour {
    use_item: super::plants::feed_plant,
    supported: |level, pos, _| on_soil(level, pos, tags::block::SUPPORTS_VEGETATION),
    reshape: wilt,
    ..Behaviour::DEFAULT
};

/// Azaleas grow on a wider soil list, clay and moss included.
pub static AZALEA: Behaviour = Behaviour {
    use_item: super::plants::fertilise,
    supported: |level, pos, _| on_soil(level, pos, tags::block::SUPPORTS_AZALEA),
    reshape: wilt,
    ..Behaviour::DEFAULT
};

/// Wither roses also take to netherrack and soul soil.
pub static WITHER_ROSE: Behaviour = Behaviour {
    supported: |level, pos, _| on_soil(level, pos, tags::block::SUPPORTS_WITHER_ROSE),
    reshape: wilt,
    ..Behaviour::DEFAULT
};

/// Candles stand on a point of the block below and gather up to four to
/// a block when placed into each other. Vanilla only checks the support
/// when placing: a candle stays put when the block under it goes.
pub static CANDLE: Behaviour = Behaviour {
    interact_item: |level, hit, state, actor, _, item| {
        item.is_empty() && actor.may_build && super::interactions::snuff(level, hit.pos, state)
    },
    schedule_neighbour_ticks: super::plants::schedule_water,
    placement: |context, block| {
        let existing = context.block(context.pos());
        match existing.get(CANDLES) {
            Some(count) if existing.block() == block => Some(set(existing, CANDLES, count % 4 + 1)),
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

/// Amethyst buds and clusters grow out of the face clicked, from a sturdy
/// face.
pub static AMETHYST: Behaviour = Behaviour {
    schedule_neighbour_ticks: super::plants::schedule_water,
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
/// Whether snow can lie on top of `below`: on full tops and full snow, never
/// on ice, always on honey, mud and soul sand.
pub(crate) fn snow_rests_on(below: BlockState) -> bool {
    if has(tags::block::CANNOT_SUPPORT_SNOW_LAYER, below) {
        return false;
    }
    has(tags::block::SUPPORT_OVERRIDE_SNOW_LAYER, below)
        || face_supports(below.data().collision.boxes(), Direction::Up, Support::Full)
        || below.block() == block::SNOW.block() && below.get(LAYERS) == Some(8)
}

/// Snow layers stack when placed into each other and melt away (to air,
/// in creative) without something to rest on.
pub static SNOW_LAYER: Behaviour = Behaviour {
    random_tick: |level, pos, _, _| {
        if level
            .world()
            .is_some_and(|world| world.block_light(pos) > 11)
        {
            level.clear_block(pos);
        }
    },
    placement: |context, block| {
        let existing = context.block(context.pos());
        Some(match existing.get(LAYERS) {
            Some(layers) if existing.block() == block => set(existing, LAYERS, (layers + 1).min(8)),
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

/// Grass, mycelium and podzol turn snowy under snow.
pub static SNOWY: Behaviour = Behaviour {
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

/// Anvils lie across the player's view.
pub static ANVIL: Behaviour = Behaviour {
    placement: |context, block| {
        Some(set(
            block.default_state(),
            FACING,
            context.look_horizontal().clockwise(),
        ))
    },
    ..super::gravity::GRAVITY
};

/// Campfires face the player, go out in water and signal over hay.
pub static CAMPFIRE: Behaviour = Behaviour {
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
    interact_item: super::interactions::cook,
    schedule_neighbour_ticks: super::plants::schedule_water,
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

/// Hoppers point into the block clicked, or down when clicked from above
/// or below.
pub static HOPPER: Behaviour = Behaviour {
    placement: |context, block| {
        let into = match context.face().opposite() {
            Direction::Up => Direction::Down,
            into => into,
        };
        let enabled = !context.level.is_powered(context.pos());
        Some(set(
            set(block.default_state(), FACING, into),
            ENABLED,
            enabled,
        ))
    },
    neighbour_changed: redstone::hopper_changed,
    on_write: |level, pos, state, old| {
        if old.block() != state.block() {
            if let Some(world) = level.world_mut() {
                use crate::block_entity::{BlockEntityData, StorageBlockEntity, StorageKind};
                world.set_block_entity(
                    pos,
                    BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::Hopper)),
                );
            }
            redstone::hopper_changed(level, pos, state);
        }
    },
    ..Behaviour::DEFAULT
};

/// Whether the block below has a top that rails and repeaters can stand on.
fn firm_below(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    let below = level.block(relative(pos, Direction::Down));
    level
        .rules
        .face_supports(below, Direction::Up, Support::Rim)
}

/// Lose the block when what is under it no longer holds it. Vanilla checks
/// on any neighbour's change, not only the block below's.
fn drop_unless_firm(level: &BlockWorld<'_>, update: NeighbourChange) -> BlockState {
    unless(firm_below(level, update.pos), update.state)
}

pub(super) static GENERATION_FIRM: Behaviour = Behaviour {
    reshape: drop_unless_firm,
    ..Behaviour::DEFAULT
};

/// Repeaters and comparators face away from the player, on a firm top.
pub static DIODE: Behaviour = Behaviour {
    placement: |context, block| {
        Some(set(
            block.default_state(),
            FACING,
            context.look_horizontal().opposite(),
        ))
    },
    supported: |level, pos, _| firm_below(level, pos),
    neighbour_changed: |level, pos, _| {
        if !firm_below(level, pos) {
            level.remove_unsupported(pos);
        }
    },
    generation: Some(&GENERATION_FIRM),
    ..Behaviour::DEFAULT
};
