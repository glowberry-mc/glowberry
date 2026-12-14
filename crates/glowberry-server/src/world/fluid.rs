//! Water and lava, checked against the vanilla fluid probe.

use glowberry_anvil::GameRules;
use glowberry_data::{
    BlockState, block,
    property::{Direction, LEVEL, WATERLOGGED},
};
use glowberry_protocol::packets::block::BlockPos;

use crate::block::{BlockWorld, DirectionExt, flags, relative, seals_face};

use super::{World, scheduled::Kind};

// Block notifications reach the vertical neighbours before the north and
// south ones. The separate shape-update pass uses a different order.
pub(crate) const NOTIFY_ORDER: [Direction; 6] = [
    Direction::West,
    Direction::East,
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
];

pub(crate) const LAVA_EXTINGUISH: i32 = 1501;

const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Liquid {
    Water,
    Lava,
}

impl Liquid {
    fn of(state: BlockState) -> Option<Self> {
        let fluid = state.data().fluid;
        if fluid.is_water() {
            Some(Self::Water)
        } else if fluid.is_lava() {
            Some(Self::Lava)
        } else {
            None
        }
    }

    fn block(self) -> BlockState {
        match self {
            Self::Water => block::WATER,
            Self::Lava => block::LAVA,
        }
    }

    fn state(self, amount: u8) -> BlockState {
        if amount == 0 {
            block::AIR
        } else {
            self.block().with(LEVEL, 8 - amount).expect("fluid level")
        }
    }

    fn falling(self) -> BlockState {
        self.block().with(LEVEL, 8).expect("falling fluid level")
    }
}

/// Cached with the level's game rules, including across dimension changes.
#[derive(Clone, Copy)]
pub(super) struct Sources {
    water: bool,
    lava: bool,
}

impl Sources {
    pub(super) fn from_rules(rules: &GameRules) -> Self {
        Self {
            water: rules.get_bool("minecraft:water_source_conversion", true),
            lava: rules.get_bool("minecraft:lava_source_conversion", false),
        }
    }
}

#[derive(Clone, Copy)]
struct Flow {
    liquid: Liquid,
    convert: bool,
    falloff: u8,
    slope: u8,
}

/// Snapshot once for a dimension's batch of fluid ticks.
#[derive(Clone, Copy)]
pub(crate) struct Flows {
    water: Flow,
    lava: Flow,
}

impl World {
    pub(crate) fn flows(&self) -> Flows {
        let sources = self.state().fluid_sources;
        let fast = self.dimension().settings().fast_lava;
        Flows {
            water: Flow {
                liquid: Liquid::Water,
                convert: sources.water,
                falloff: 1,
                slope: 4,
            },
            lava: Flow {
                liquid: Liquid::Lava,
                convert: sources.lava,
                falloff: if fast { 1 } else { 2 },
                slope: if fast { 4 } else { 2 },
            },
        }
    }

    pub(super) fn fluid_block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if (new.block() == block::WATER.block() || new.block() == block::LAVA.block())
            && (new.data().fluid != old.data().fluid || new.block() != old.block())
        {
            self.schedule_fluid(pos, new);
        }
        for direction in NOTIFY_ORDER {
            let neighbour = relative(pos, direction);
            let state = self.block(neighbour);
            // A sponge drains before notifying its neighbours. Its wet
            // replacement wakes any water left at the edge. Aquatic plants
            // schedule their own water from the shape update if they survive.
            if state.data().fluid.is_water()
                && (new == block::SPONGE
                    || (state.block() != block::WATER.block() && state.get(WATERLOGGED).is_none()))
            {
                continue;
            }
            self.schedule_fluid(neighbour, state);
        }
    }

    pub(crate) fn schedule_fluid(&mut self, pos: BlockPos, state: BlockState) {
        if let Some(liquid) = Liquid::of(state) {
            self.schedule_tick(
                Kind::Fluid,
                pos,
                state.data().fluid.kind().0,
                match liquid {
                    Liquid::Water => 5,
                    Liquid::Lava => self.dimension().lava_delay(),
                },
                0,
            );
        }
    }
}

/// Lava solidifies on contact with water beside or above it. When the lava
/// instead reaches water underneath, the spreading tick makes stone there.
pub(crate) fn quenched(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
) -> Option<BlockState> {
    if state.block() != block::LAVA.block() {
        return None;
    }

    if [
        Direction::Up,
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ]
    .into_iter()
    .any(|side| Liquid::of(level.block(relative(pos, side))) == Some(Liquid::Water))
    {
        Some(if state.data().fluid.is_source() {
            block::OBSIDIAN
        } else {
            block::COBBLESTONE
        })
    } else {
        None
    }
}

fn solidify(level: &mut BlockWorld<'_>, pos: BlockPos, solid: BlockState) {
    level.set_block(pos, solid, flags::DEFAULT);
    level.level_event(None, LAVA_EXTINGUISH, pos, 0);
}

pub fn tick(level: &mut BlockWorld<'_>, pos: BlockPos, kind: u16, flows: Flows) {
    let mut state = level.block(pos);
    let Some(liquid) = Liquid::of(state).filter(|_| state.data().fluid.kind().0 == kind) else {
        return;
    };
    if let Some(solid) = quenched(level, pos, state) {
        solidify(level, pos, solid);
        return;
    }
    let flow = match liquid {
        Liquid::Water => flows.water,
        Liquid::Lava => flows.lava,
    };
    if !state.data().fluid.is_source() {
        let next = supplied_state(level, pos, state, flow);
        if state != next {
            level.set_block(pos, next, flags::DEFAULT);
            state = level.block(pos);
            if Liquid::of(state) != Some(liquid) {
                return;
            }
        }
    }

    let below = relative(pos, Direction::Down);
    let bottom = level.block(below);
    if !seals_face(state, bottom, Direction::Down) {
        if liquid == Liquid::Lava && bottom.block() == block::WATER.block() {
            solidify(level, below, block::STONE);
            return;
        }
        if can_receive(bottom, liquid) && Liquid::of(bottom) != Some(liquid) {
            let next = supplied_state(level, below, bottom, flow);
            if !next.data().is_air()
                && fill(level, below, bottom, next)
                && source_neighbours(level, pos, state, liquid) < 3
            {
                return;
            }
        } else if !state.data().fluid.is_source() && Liquid::of(bottom) == Some(liquid) {
            return;
        }
    }

    if !state.data().fluid.is_falling() && state.data().fluid.amount() <= flow.falloff {
        return;
    }
    spread_sideways(level, pos, state, flow);
}

fn same_source(state: BlockState, liquid: Liquid) -> bool {
    state.data().fluid.is_source() && Liquid::of(state) == Some(liquid)
}

fn source_neighbours(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    liquid: Liquid,
) -> usize {
    SIDES
        .into_iter()
        .filter(|&side| {
            let neighbour = level.block(relative(pos, side));
            same_source(neighbour, liquid) && !seals_face(state, neighbour, side)
        })
        .count()
}

/// How much of a liquid the adjoining blocks can supply to this position.
fn supplied_state(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    flow: Flow,
) -> BlockState {
    let liquid = flow.liquid;
    let mut sources = 0;
    let mut amount = 0;
    for side in SIDES {
        let other = level.block(relative(pos, side));
        if Liquid::of(other) == Some(liquid) && !seals_face(state, other, side) {
            let fluid = other.data().fluid;
            sources += u8::from(fluid.is_source());
            amount = amount.max(fluid.amount());
        }
    }

    if flow.convert && sources >= 2 {
        let below = level.block(relative(pos, Direction::Down));
        if level.rules.counts_as_solid(below) || same_source(below, liquid) {
            return liquid.block();
        }
    }

    let above = level.block(relative(pos, Direction::Up));
    if Liquid::of(above) == Some(liquid) && !seals_face(state, above, Direction::Up) {
        return liquid.falling();
    }
    liquid.state(amount.saturating_sub(flow.falloff))
}

fn can_receive(state: BlockState, liquid: Liquid) -> bool {
    if state == block::VOID_AIR {
        return false;
    }
    if let Some(wet) = state.get(WATERLOGGED) {
        return liquid == Liquid::Water && !wet;
    }
    if let Some(existing) = Liquid::of(state) {
        // The slope search can choose shallow lava, even when the spread stops there.
        return liquid == existing || liquid == Liquid::Water && existing == Liquid::Lava;
    }
    if state.data().is_air() {
        return true;
    }
    !state.data().stops_movement()
        && !matches!(
            state.block().name(),
            "minecraft:ladder"
                | "minecraft:sugar_cane"
                | "minecraft:nether_portal"
                | "minecraft:end_portal"
                | "minecraft:end_gateway"
                | "minecraft:structure_void"
        )
}

fn fill(level: &mut BlockWorld<'_>, pos: BlockPos, old: BlockState, next: BlockState) -> bool {
    if old.block() == block::LAVA.block()
        && next.block() == block::WATER.block()
        && old.data().fluid.amount() < 4
    {
        return false;
    }
    if let Some(wet) = old.with(WATERLOGGED, true) {
        if !next.data().fluid.is_source() {
            return false;
        }
        crate::block::interactions::waterlog(level, pos, wet);
        return true;
    }
    if !old.data().is_air()
        && old.data().fluid.is_empty()
        && Liquid::of(next) == Some(Liquid::Water)
    {
        level
            .effects
            .push(crate::block::Effect::Drops { pos, state: old });
    }
    level.set_block(pos, next, flags::DEFAULT)
}

fn spread_sideways(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState, flow: Flow) {
    let liquid = flow.liquid;
    let mut choices = [None; 4];
    let mut shortest = u8::MAX;
    for (index, side) in SIDES.into_iter().enumerate() {
        let at = relative(pos, side);
        let other = level.block(at);
        if !can_receive(other, liquid)
            || same_source(other, liquid)
            || seals_face(state, other, side)
        {
            continue;
        }
        let next = supplied_state(level, at, other, flow);
        if next.data().is_air() {
            continue;
        }
        let distance = distance_to_drop(level, at, other, flow, side.opposite(), 0);
        shortest = shortest.min(distance);
        choices[index] = Some((at, other, next, distance));
    }
    for (at, old, next, distance) in choices.into_iter().flatten() {
        if distance == shortest && level.block(at) == old && Liquid::of(old) != Some(liquid) {
            fill(level, at, old, next);
        }
    }
}

/// Find the closest usable drop in this direction. Only turns within the
/// slope distance matter, so no allocation or world-wide search is needed.
fn distance_to_drop(
    level: &BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    flow: Flow,
    back: Direction,
    distance: u8,
) -> u8 {
    let liquid = flow.liquid;
    let below = level.block(relative(pos, Direction::Down));
    // A dry waterloggable block can take a source, but does not provide
    // a downward path for the falling water used in the slope search.
    if (Liquid::of(below) == Some(liquid)
        || below.get(WATERLOGGED).is_none() && can_receive(below, liquid))
        && !seals_face(state, below, Direction::Down)
    {
        return distance;
    }
    if distance == flow.slope {
        return u8::MAX;
    }

    let mut shortest = u8::MAX;
    for side in SIDES {
        if side == back {
            continue;
        }
        let at = relative(pos, side);
        let other = level.block(at);
        if can_receive(other, liquid)
            && !same_source(other, liquid)
            && !seals_face(state, other, side)
        {
            shortest = shortest.min(distance_to_drop(
                level,
                at,
                other,
                flow,
                side.opposite(),
                distance + 1,
            ));
        }
    }
    shortest
}
