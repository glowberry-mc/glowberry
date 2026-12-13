//! Plant growth, harvesting and support checks.

use glowberry_data::{
    BlockId, BlockState, FluidId, Property, block,
    property::{
        AGE, BOTTOM, DOUBLE_BLOCK_HALF, Direction, FACING, FLOWER_AMOUNT, HANGING, PICKLES,
        SEGMENT_AMOUNT, TallHalf, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{Behaviour, BlockWorld, Placing, has, set, unless, waterlog};
use crate::block::{
    DirectionExt, HORIZONTAL, NEIGHBOUR_ORDER, NeighbourChange, Support, UseResult, flags, relative,
};

// Generation already has its own post-processing rules for these plants.
pub(super) const LIVE: Behaviour = Behaviour {
    generation: Some(&Behaviour::DEFAULT),
    ..Behaviour::DEFAULT
};

fn offset(pos: BlockPos, x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(pos.x + x, pos.y + y, pos.z + z)
}

// Mushrooms and climbing vines share the same local density limit.
fn crowded(level: &BlockWorld<'_>, pos: BlockPos, kind: BlockId) -> bool {
    let mut count = 0;
    for y in -1..=1 {
        for z in -4..=4 {
            for x in -4..=4 {
                if level.block(offset(pos, x, y, z)).block() == kind {
                    count += 1;
                    if count == 5 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn below(level: &BlockWorld<'_>, pos: BlockPos) -> BlockState {
    level.block(relative(pos, Direction::Down))
}

pub(super) fn holds(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    towards: Direction,
    support: Support,
) -> bool {
    level.rules.face_supports(
        level.block(relative(pos, towards)),
        towards.opposite(),
        support,
    )
}

pub(super) fn reshape_unsupported(level: &BlockWorld<'_>, change: NeighbourChange) -> BlockState {
    unless(survives(level, change.pos, change.state), change.state)
}

pub(super) fn survives(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    (level.rules.behaviour(state).supported)(level, pos, state)
}

pub(super) fn schedule_unsupported(level: &mut BlockWorld<'_>, change: NeighbourChange) {
    if !survives(level, change.pos, change.state) {
        level.schedule_tick(change.pos, 1);
    }
}

pub(super) fn break_unsupported(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    if !survives(level, pos, state) {
        level.break_unsupported(pos);
    }
}

pub(super) fn schedule_water(level: &mut BlockWorld<'_>, change: NeighbourChange) {
    if change.state.get(WATERLOGGED) == Some(true) {
        level.schedule_fluid(change.pos, FluidId::WATER, 5);
    }
}

macro_rules! tag {
    ($name:ident, $state:expr) => {
        has(glowberry_data::tags::block::$name, $state)
    };
}

mod berries;
mod blossom;
mod columns;
mod crops;
mod dripleaf;
mod faces;
mod plot;
mod surface;
pub(in crate::block::vanilla) use surface::fertilise as feed_plant;
#[cfg(test)]
mod tests;
mod trees;
pub(in crate::block) use trees::SAPLING;
pub(super) use trees::fertilise;

#[cfg(test)]
pub(in crate::block) use berries::BUSH;

macro_rules! plants_on {
    ($($family:ident: $tag:ident),+ $(,)?) => {
        $(static $family: Behaviour = Behaviour {
            supported: |level, pos, _| tag!($tag, below(level, pos)),
            reshape: reshape_unsupported,
            ..LIVE
        };)+
    };
}

plants_on! {
    DRY_PLANT: SUPPORTS_DRY_VEGETATION,
    CRIMSON_ROOTS: SUPPORTS_CRIMSON_ROOTS,
    WARPED_ROOTS: SUPPORTS_WARPED_ROOTS,
    NETHER_SPROUTS: SUPPORTS_NETHER_SPROUTS,
}

pub(super) fn face_name(face: Direction) -> &'static str {
    match face {
        Direction::Down => "down",
        Direction::Up => "up",
        Direction::North => "north",
        Direction::South => "south",
        Direction::West => "west",
        Direction::East => "east",
    }
}

static CROP: Behaviour = Behaviour {
    random_tick: crops::tick,
    use_item: crops::fertilise,
    supported: |level, pos, _| {
        tag!(SUPPORTS_CROPS, below(level, pos)) && level.brightness(pos) >= 8
    },
    reshape: reshape_unsupported,
    ..LIVE
};

static STEM: Behaviour = Behaviour {
    random_tick: crops::stem_tick,
    use_item: crops::fertilise,
    supported: ATTACHED_STEM.supported,
    reshape: reshape_unsupported,
    ..LIVE
};

static ATTACHED_STEM: Behaviour = Behaviour {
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
    ..LIVE
};

fn upper(state: BlockState) -> bool {
    state.get(DOUBLE_BLOCK_HALF) == Some(TallHalf::Upper)
}

fn lower_half(level: &BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    let base = below(level, pos);
    base.block() == state.block() && !upper(base)
}

fn reshape_two_halves(level: &BlockWorld<'_>, change: NeighbourChange) -> BlockState {
    let state = change.state;
    let above = if upper(state) {
        Direction::Down
    } else {
        Direction::Up
    };
    let valid = if change.direction == above {
        change.neighbour.block() == state.block() && upper(state) != upper(change.neighbour)
    } else if !upper(state) && change.direction == Direction::Down {
        survives(level, change.pos, state)
    } else {
        true
    };
    unless(valid, state)
}

static PITCHER_CROP: Behaviour = Behaviour {
    random_tick: crops::tick,
    use_item: crops::fertilise,
    supported: |level, pos, state| {
        if upper(state) {
            lower_half(level, pos, state)
        } else {
            (CROP.supported)(level, pos, state)
        }
    },
    reshape: |level, change| {
        if change.state.get(AGE).is_some_and(|age| age >= 3) {
            reshape_two_halves(level, change)
        } else {
            reshape_unsupported(level, change)
        }
    },
    before_break: super::DOUBLE_PLANT.before_break,
    ..LIVE
};

static FUNGUS: Behaviour = Behaviour {
    use_item: fertilise,
    supported: |level, pos, state| {
        if state.block() == block::CRIMSON_FUNGUS.block() {
            tag!(SUPPORTS_CRIMSON_FUNGUS, below(level, pos))
        } else {
            tag!(SUPPORTS_WARPED_FUNGUS, below(level, pos))
        }
    },
    reshape: reshape_unsupported,
    ..LIVE
};

static MUSHROOM: Behaviour = Behaviour {
    use_item: fertilise,
    random_tick: |level, pos, state, rng| trees::spread(level, pos, state, rng.next_u64() as i64),
    supported: |level, pos, _| {
        glowberry_features::block::supports_on(
            below(level, pos),
            glowberry_features::block::Direction::Up,
        )
    },
    reshape: reshape_unsupported,
    ..Behaviour::DEFAULT
};

static NETHER_WART: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| {
        if rng.below(10) == 0 {
            grow_one(level, pos, state);
        }
    },
    supported: |level, pos, _| tag!(SUPPORTS_NETHER_WART, below(level, pos)),
    reshape: reshape_unsupported,
    ..LIVE
};

fn grow_one(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) -> bool {
    state
        .get(AGE)
        .and_then(|age| state.with(AGE, age + 1))
        .is_some_and(|next| level.set_block(pos, next, flags::SEND))
}

fn fertilise_one(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    item: &ItemStack,
) -> Option<UseResult> {
    if item.item().name() != "minecraft:bone_meal" || !grow_one(level, pos, state) {
        return None;
    }
    Some(meal_used(level, pos))
}

fn meal_used(level: &mut BlockWorld<'_>, pos: BlockPos) -> UseResult {
    level.level_event(None, 1505, pos, 0);
    UseResult::Consumed
}

static COCOA: Behaviour = Behaviour {
    random_tick: |level, pos, state, rng| {
        if rng.below(5) == 0 {
            grow_one(level, pos, state);
        }
    },
    use_item: fertilise_one,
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
    ..LIVE
};

fn stack_petals(
    context: &Placing<'_, '_>,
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

fn can_stack_petals(context: &Placing<'_, '_>, state: BlockState, amount: Property<u8>) -> bool {
    !context.sneaking()
        && context.item.item() == state.block().as_item()
        && state.get(amount).is_some_and(|count| count < 4)
        || crate::block::behaviour::default_replaceable(context, state)
}

pub(in crate::block) static FLOWER_BED: Behaviour = Behaviour {
    placement: |context, block| stack_petals(context, block, FLOWER_AMOUNT),
    replaceable: |context, state| can_stack_petals(context, state, FLOWER_AMOUNT),
    ..super::VEGETATION
};

static LEAF_LITTER: Behaviour = Behaviour {
    placement: |context, block| stack_petals(context, block, SEGMENT_AMOUNT),
    replaceable: |context, state| can_stack_petals(context, state, SEGMENT_AMOUNT),
    supported: |level, pos, _| holds(level, pos, Direction::Down, Support::Full),
    reshape: reshape_unsupported,
    ..LIVE
};

static MANGROVE_PROPAGULE: Behaviour = Behaviour {
    use_item: fertilise,
    random_tick: trees::tick,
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
    ..LIVE
};

static SPORE_BLOSSOM: Behaviour = Behaviour {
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
    ..LIVE
};

static HANGING_ROOTS: Behaviour = Behaviour {
    placement: super::WATERLOGGABLE.placement,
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
    ..LIVE
};

fn seagrass_base(level: &BlockWorld<'_>, pos: BlockPos) -> bool {
    holds(level, pos, Direction::Down, Support::Full)
        && !tag!(CANNOT_SUPPORT_SEAGRASS, below(level, pos))
}

static SEAGRASS: Behaviour = Behaviour {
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
    ..LIVE
};

static TALL_SEAGRASS: Behaviour = Behaviour {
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
    before_break: super::DOUBLE_PLANT.before_break,
    ..LIVE
};

static SEA_PICKLE: Behaviour = Behaviour {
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
    ..LIVE
};

static LILY_PAD: Behaviour = Behaviour {
    supported: |level, pos, _| {
        let base = relative(pos, Direction::Down);
        (level.is_water_source(base) || tag!(SUPPORTS_LILY_PAD, level.block(base)))
            && level.block(pos).data().fluid.is_empty()
    },
    reshape: reshape_unsupported,
    ..LIVE
};

static FROGSPAWN: Behaviour = Behaviour {
    supported: |level, pos, _| {
        let base = relative(pos, Direction::Down);
        (level.is_water(base) || tag!(SUPPORTS_FROGSPAWN, level.block(base)))
            && level.block(pos).data().fluid.is_empty()
    },
    reshape: reshape_unsupported,
    ..LIVE
};

static SMALL_DRIPLEAF: Behaviour = Behaviour {
    use_item: feed_plant,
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
    before_break: super::DOUBLE_PLANT.before_break,
    schedule_neighbour_ticks: schedule_water,
    ..LIVE
};

fn big_dripleaf(state: BlockState) -> bool {
    [
        block::BIG_DRIPLEAF.block(),
        block::BIG_DRIPLEAF_STEM.block(),
    ]
    .contains(&state.block())
}

static BIG_DRIPLEAF: Behaviour = Behaviour {
    scheduled_tick: dripleaf::tick,
    neighbour_changed: dripleaf::power,
    stood_on: Some(dripleaf::stand),
    projectile_hit: Some(dripleaf::hit),
    use_item: feed_plant,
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
    ..LIVE
};

static BIG_DRIPLEAF_STEM: Behaviour = Behaviour {
    use_item: feed_plant,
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
    ..LIVE
};

static CHORUS_FLOWER: Behaviour = Behaviour {
    supported: |level, pos, _| {
        let base = below(level, pos);
        if base.block() == block::CHORUS_PLANT.block() || tag!(SUPPORTS_CHORUS_FLOWER, base) {
            return true;
        }
        if !base.data().is_air() {
            return false;
        }
        let mut branches = 0;
        for face in HORIZONTAL {
            let side = level.block(relative(pos, face));
            if side.block() == block::CHORUS_PLANT.block() {
                branches += 1;
            } else if !side.data().is_air() {
                return false;
            }
        }
        branches == 1
    },
    schedule_neighbour_ticks: |level, change| {
        if change.direction != Direction::Up {
            schedule_unsupported(level, change);
        }
    },
    scheduled_tick: break_unsupported,
    ..LIVE
};

fn chorus_base(base: BlockState) -> bool {
    base.block() == block::CHORUS_PLANT.block() || tag!(SUPPORTS_CHORUS_PLANT, base)
}

fn chorus_face(state: BlockState, face: Direction, neighbour: BlockState) -> BlockState {
    let connected = matches!(
        neighbour.block().name(),
        "minecraft:chorus_plant" | "minecraft:chorus_flower"
    ) || face == Direction::Down && chorus_base(neighbour);
    state
        .with_str(face_name(face), if connected { "true" } else { "false" })
        .unwrap()
}

static CHORUS_PLANT: Behaviour = Behaviour {
    placement: |context, block| {
        Some(
            NEIGHBOUR_ORDER
                .into_iter()
                .fold(block.default_state(), |state, face| {
                    chorus_face(state, face, context.block(relative(context.pos(), face)))
                }),
        )
    },
    supported: |level, pos, state| {
        let base = below(level, pos);
        let obstructed =
            !base.data().is_air() && !level.block(relative(pos, Direction::Up)).data().is_air();
        for face in HORIZONTAL {
            let side = relative(pos, face);
            if level.block(side).block() == state.block() {
                if obstructed {
                    return false;
                }
                if chorus_base(below(level, side)) {
                    return true;
                }
            }
        }
        chorus_base(base)
    },
    reshape: |level, change| {
        if survives(level, change.pos, change.state) {
            chorus_face(change.state, change.direction, change.neighbour)
        } else {
            change.state
        }
    },
    schedule_neighbour_ticks: schedule_unsupported,
    scheduled_tick: break_unsupported,
    ..LIVE
};

fn moss_sides(level: &BlockWorld<'_>, pos: BlockPos, mut state: BlockState) -> BlockState {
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

fn grow_carpet(level: &mut BlockWorld<'_>, pos: BlockPos, base: BlockState) -> bool {
    if base.get(BOTTOM) != Some(true) || pos.y >= level.max_y() {
        return false;
    }
    let above = relative(pos, Direction::Up);
    let old = level.block(above);
    let mut top = if old.block() == base.block() && old.get(BOTTOM) == Some(false) {
        old
    } else if old.data().is_replaceable() {
        set(block::PALE_MOSS_CARPET, BOTTOM, false)
    } else {
        return false;
    };
    // Grow all the missing faces together. The shape update below turns
    // the matching low sides into tall ones.
    let mut grew = false;
    for side in HORIZONTAL {
        let name = face_name(side);
        if base.get_str(name) == Some("low") && faces::wall_attaches(level, above, side) {
            top = top.with_str(name, "low").unwrap();
            grew = true;
        }
    }
    grew && level.set_block(above, top, flags::DEFAULT)
}

static PALE_MOSS_CARPET: Behaviour = Behaviour {
    use_item: feed_plant,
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
    ..LIVE
};

static DRY_GRASS: Behaviour = Behaviour {
    use_item: feed_plant,
    ..DRY_PLANT
};

pub(super) fn family(name: &str) -> Option<&'static Behaviour> {
    if let Some(behaviour) = columns::family(name).or_else(|| faces::family(name)) {
        return Some(behaviour);
    }
    Some(match name {
        "grass_block" | "mycelium" => &surface::TURF,
        "crimson_nylium" | "warped_nylium" => &surface::NYLIUM,
        "rooted_dirt" | "netherrack" | "moss_block" | "pale_moss_block" => &surface::GROUND,
        "open_eyeblossom" | "closed_eyeblossom" => &blossom::FLOWER,
        "potted_open_eyeblossom" | "potted_closed_eyeblossom" => &blossom::POTTED,
        "wheat" | "carrots" | "potatoes" | "beetroots" | "torchflower_crop" => &CROP,
        "melon_stem" | "pumpkin_stem" => &STEM,
        "sweet_berry_bush" => &berries::BUSH,
        "attached_melon_stem" | "attached_pumpkin_stem" => &ATTACHED_STEM,
        "pitcher_crop" => &PITCHER_CROP,
        "red_mushroom" | "brown_mushroom" => &MUSHROOM,
        "crimson_fungus" | "warped_fungus" => &FUNGUS,
        "crimson_roots" => &CRIMSON_ROOTS,
        "warped_roots" => &WARPED_ROOTS,
        "nether_sprouts" => &NETHER_SPROUTS,
        "nether_wart" => &NETHER_WART,
        "dead_bush" => &DRY_PLANT,
        "short_dry_grass" | "tall_dry_grass" => &DRY_GRASS,
        "cocoa" => &COCOA,
        "pink_petals" | "wildflowers" => &FLOWER_BED,
        "leaf_litter" => &LEAF_LITTER,
        "mangrove_propagule" => &MANGROVE_PROPAGULE,
        "spore_blossom" => &SPORE_BLOSSOM,
        "hanging_roots" => &HANGING_ROOTS,
        "seagrass" => &SEAGRASS,
        "tall_seagrass" => &TALL_SEAGRASS,
        "sea_pickle" => &SEA_PICKLE,
        "lily_pad" => &LILY_PAD,
        "frogspawn" => &FROGSPAWN,
        "small_dripleaf" => &SMALL_DRIPLEAF,
        "big_dripleaf" => &BIG_DRIPLEAF,
        "big_dripleaf_stem" => &BIG_DRIPLEAF_STEM,
        "chorus_plant" => &CHORUS_PLANT,
        "chorus_flower" => &CHORUS_FLOWER,
        "pale_moss_carpet" => &PALE_MOSS_CARPET,
        _ => return None,
    })
}
