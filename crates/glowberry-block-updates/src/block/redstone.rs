//! Redstone power as blocks ask about it, and the tick phases redstone runs
//! in: scheduled block ticks, then block events.
//!
//! Vanilla's rules, worked out against `tools/redstone-probe`. A block offers
//! each neighbour some power, 0 to 15. A conductor (most full, opaque blocks)
//! also passes on the strong part of what its own neighbours give it.

use glowberry_data::{
    BlockId, BlockState, block,
    property::{Direction, POWER},
};
use glowberry_protocol::packets::block::BlockPos;

use super::Host;
use super::{BlockWorld, DirectionExt, Effect, relative};
use crate::scheduled::BlockEvent;

pub enum TickPause {
    Thaw(BlockPos, BlockState),
    Interaction,
}

/// The order vanilla asks a block's neighbours for power in.
pub const POWER_ORDER: [Direction; 6] = [
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

/// The order vanilla lists the horizontal directions in.
pub const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

/// Sorts positions into the order a Java `HashMap` or `HashSet` of up to
/// twelve of them iterates in: 16 buckets by the spread hash, insertion
/// order within a bucket. Vanilla walks such sets when wire tells its
/// neighbours and when a piston clears the places blocks left, and
/// redstone builds depend on the order.
pub fn java_set_order<T: Copy>(entries: &mut [T], pos: impl Fn(&T) -> BlockPos) {
    let bucket = |entry: &T| {
        let pos = pos(entry);
        let hash = pos
            .z
            .wrapping_mul(31)
            .wrapping_add(pos.y)
            .wrapping_mul(31)
            .wrapping_add(pos.x) as u32;
        (hash ^ (hash >> 16)) & 15
    };
    // A handful of entries: an insertion sort is stable and allocates nothing.
    for i in 1..entries.len() {
        let mut j = i;
        while j > 0 && bucket(&entries[j - 1]) > bucket(&entries[j]) {
            entries.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// Vanilla's scheduled tick priorities. Lower runs first among ticks due together.
pub mod priority {
    pub const EXTREMELY_HIGH: i8 = -3;
    pub const VERY_HIGH: i8 = -2;
    pub const HIGH: i8 = -1;
    pub const NORMAL: i8 = 0;
}

/// Whether to count the power redstone wire gives. Wire working out its own
/// level leaves other wire out, so a loop can't hold itself up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wires {
    Count,
    Ignore,
}

impl<W: Host> BlockWorld<'_, W> {
    pub fn game_time(&self) -> i64 {
        self.world().map_or(0, W::game_time)
    }

    /// Whether the block has a tick scheduled that hasn't been taken for
    /// this game tick's run.
    pub fn has_tick(&self, pos: BlockPos, block: BlockId) -> bool {
        self.world()
            .is_some_and(|world| world.has_block_tick(pos, block))
    }

    /// Whether the block's tick is among those still to run this game tick.
    pub fn tick_runs_now(&self, pos: BlockPos, block: BlockId) -> bool {
        self.world()
            .is_some_and(|world| world.block_tick_runs_now(pos, block))
    }

    /// Queues a block event for the block at `pos`.
    pub fn queue_block_event(&mut self, pos: BlockPos, kind: u8, data: u8) {
        let block = self.block(pos).block();
        if let Some(world) = self.world_mut() {
            world.queue_block_event(BlockEvent {
                pos,
                block,
                kind,
                data,
            });
        }
    }

    /// The power the block at `pos` itself offers the neighbour on its
    /// `towards` side.
    fn emitted(&self, pos: BlockPos, state: BlockState, towards: Direction, wires: Wires) -> u8 {
        if wires == Wires::Ignore && state.block() == block::REDSTONE_WIRE.block() {
            return 0;
        }
        (self.behaviour(state).power)(self, pos, state, towards)
    }

    /// The power arriving from `pos` at the neighbour on its `towards` side:
    /// its own, and through a conductor what its neighbours push into it.
    pub fn power_from(&self, pos: BlockPos, towards: Direction, wires: Wires) -> u8 {
        self.power_given(pos, self.block(pos), towards, wires)
    }

    /// [`power_from`](Self::power_from) for a caller that has already read
    /// the block at `pos`.
    pub fn power_given(
        &self,
        pos: BlockPos,
        state: BlockState,
        towards: Direction,
        wires: Wires,
    ) -> u8 {
        self.power_given_with(pos, state, towards, wires, |_, _| {})
    }

    /// Let the caller reuse a conductor's neighbours as we read them in `POWER_ORDER`.
    pub(super) fn power_given_with(
        &self,
        pos: BlockPos,
        state: BlockState,
        towards: Direction,
        wires: Wires,
        observe: impl FnMut(usize, BlockState),
    ) -> u8 {
        let own = self.emitted(pos, state, towards, wires);
        if own < 15 && state.data().conducts_redstone() {
            own.max(self.strong_power_into_with(pos, wires, observe))
        } else {
            own
        }
    }

    /// The strongest strong power the neighbours of `pos` push into it.
    pub fn strong_power_into(&self, pos: BlockPos, wires: Wires) -> u8 {
        self.strong_power_into_with(pos, wires, |_, _| {})
    }

    fn strong_power_into_with(
        &self,
        pos: BlockPos,
        wires: Wires,
        mut observe: impl FnMut(usize, BlockState),
    ) -> u8 {
        let mut best = 0;
        for (i, direction) in POWER_ORDER.into_iter().enumerate() {
            let at = relative(pos, direction);
            let state = self.block(at);
            observe(i, state);
            if wires == Wires::Ignore && state.block() == block::REDSTONE_WIRE.block() {
                continue;
            }
            let power = (self.behaviour(state).strong_power)(self, at, state, direction.opposite());
            best = best.max(power);
            if best >= 15 {
                break;
            }
        }
        best
    }

    /// Whether any neighbour gives `pos` power.
    pub fn is_powered(&self, pos: BlockPos) -> bool {
        POWER_ORDER.into_iter().any(|direction| {
            self.power_from(relative(pos, direction), direction.opposite(), Wires::Count) > 0
        })
    }

    /// The strong power the block at `pos` offers the neighbour on its
    /// `towards` side.
    #[inline]
    pub fn strong_power_from(&self, pos: BlockPos, towards: Direction) -> u8 {
        let state = self.block(pos);
        (self.behaviour(state).strong_power)(self, pos, state, towards)
    }

    /// Runs this game tick's scheduled block ticks, in order, after
    /// [`W::begin_block_ticks`]. Pause for the game to thaw ice or finish
    /// an entity interaction before the next scheduled tick sees its result.
    pub fn run_block_ticks(&mut self) -> Option<TickPause> {
        while let Some((pos, id)) = self.world_mut().and_then(W::next_block_tick) {
            let state = self.block(pos);
            if state.block().0 != id {
                continue;
            }
            if state.block() == block::FROSTED_ICE.block() {
                return Some(TickPause::Thaw(pos, state));
            }
            (self.behaviour(state).scheduled_tick)(self, pos, state);
            let interaction = match self.effects.last() {
                Some(Effect::Dispense { item, .. }) => W::pause(item),
                Some(Effect::Command { .. } | Effect::Structure { .. }) => true,
                _ => false,
            };
            if interaction {
                return Some(TickPause::Interaction);
            }
        }
        None
    }

    /// Runs the block events queued this tick, and those they queue in
    /// turn. Each one a block accepts goes to the players near it.
    pub fn run_block_events(&mut self) {
        while let Some(event) = self.world_mut().and_then(W::take_block_event) {
            let state = self.block(event.pos);
            // An unloaded chunk reads as void air: its events wait for it.
            if state == block::VOID_AIR {
                if let Some(world) = self.world_mut() {
                    world.defer_block_event();
                }
                continue;
            }
            if state.block() == event.block
                && (self.behaviour(state).block_event)(
                    self, event.pos, state, event.kind, event.data,
                )
            {
                self.effects.push(Effect::BlockEvent(event));
            }
        }
        if let Some(world) = self.world_mut() {
            world.finish_block_events();
        }
    }
}

/// Whether `old` and `new` are the same wire at two levels of power.
#[inline]
pub fn only_wire_level_differs(old: BlockState, new: BlockState) -> bool {
    old.block() == block::REDSTONE_WIRE.block()
        && new.block() == old.block()
        && old.with(POWER, 0) == new.with(POWER, 0)
}

/// Tells comparators reading the block at `pos` that what it holds changed:
/// those beside it, and those one conductor away.
pub fn notify_comparators<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
    let source = level.block(pos).block();
    for side in SIDES {
        let at = relative(pos, side);
        let state = level.block(at);
        if state.block() == block::COMPARATOR.block() {
            level.notify(at, source);
        } else if state.data().conducts_redstone() {
            let beyond = relative(at, side);
            if level.block(beyond).block() == block::COMPARATOR.block() {
                level.notify(beyond, source);
            }
        }
    }
}

/// What a comparator, repeater lock or similar reads from the side: the
/// strong power of the block at `pos` towards `towards`. `diodes_only`
/// leaves out everything but repeaters and comparators, as a repeater's
/// lock does.
pub fn side_input<W: Host>(
    level: &BlockWorld<'_, W>,
    pos: BlockPos,
    towards: Direction,
    diodes_only: bool,
) -> u8 {
    let state = level.block(pos);
    if diodes_only {
        return if is_diode(state) {
            level.strong_power_from(pos, towards)
        } else {
            0
        };
    }
    if state.block() == block::REDSTONE_BLOCK.block() {
        15
    } else if state.block() == block::REDSTONE_WIRE.block() {
        state.get(glowberry_data::property::POWER).unwrap_or(0)
    } else if state.block().data().emits_redstone() {
        level.strong_power_from(pos, towards)
    } else {
        0
    }
}

pub fn is_diode(state: BlockState) -> bool {
    state.block() == block::REPEATER.block() || state.block() == block::COMPARATOR.block()
}
