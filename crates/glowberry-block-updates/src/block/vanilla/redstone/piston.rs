//! Pistons. A powered piston asks for a block event; the event works out
//! which blocks move, turns each into a moving block one step along and
//! leaves the game thread to carry them there over the next two ticks.
//!
//! Worked out against `tools/redstone-probe`: the order blocks are taken up
//! and set down in, quasi-connectivity, the 12 block limit and what a short
//! pulse does to a sticky piston all come from its traces.

use crate::block::Host;
use glowberry_data::{
    BlockState, PistonResponse, block,
    property::{Direction, EXTENDED, FACING, PISTON_TYPE, PistonKind, WATERLOGGED},
};
use glowberry_protocol::packets::block::BlockPos;

use super::super::set;
use crate::{
    DIRECTION_IDS, MovingBlock,
    block::{
        Behaviour, BlockWorld, DirectionExt, Effect, NEIGHBOUR_ORDER, NeighbourChange, flags,
        redstone::{POWER_ORDER, Wires, java_set_order},
        relative,
    },
};

/// The most blocks one piston moves.
const PUSH_LIMIT: usize = 12;

/// Block event types.
const EXTEND: u8 = 0;
const RETRACT: u8 = 1;
/// A retraction that began while the pushed block was still on its way out:
/// a sticky piston leaves that block behind.
const RETRACT_ALONE: u8 = 2;

impl<W: Host> Behaviour<W> {
    pub const PISTON: Self = Behaviour {
        neighbour_changed: react,
        on_write: |level, pos, state, old| {
            // A base that has just finished retracting may be powered again.
            if old.block() != state.block() && level.moving_block(pos).is_none() {
                react(level, pos, state);
            }
        },
        block_event,
        ..Self::LOOKING_AWAY
    };

    pub const PISTON_HEAD: Self = Behaviour {
        placement: |_, _| None,
        reshape: |level, change| {
            let facing = facing(change.state);
            if change.direction == facing.opposite()
                && !head_has_base(level, change.pos, change.state)
            {
                block::AIR
            } else {
                change.state
            }
        },
        // The base is the part that reads power.
        neighbour_changed: |level, pos, state| {
            if head_has_base(level, pos, state) {
                level.notify(relative(pos, facing(state).opposite()), level.source());
            }
        },
        after_replacement: |level, pos, state, _| {
            let base = relative(pos, facing(state).opposite());
            if is_base_of(state, level.block(base)) {
                level.break_unsupported(base);
            }
        },
        ..Behaviour::DEFAULT
    };
}

fn facing(state: BlockState) -> Direction {
    state.get(FACING).unwrap_or(Direction::North)
}

fn is_piston(state: BlockState) -> bool {
    state.block() == block::PISTON.block() || state.block() == block::STICKY_PISTON.block()
}

fn is_sticky_piston(state: BlockState) -> bool {
    state.block() == block::STICKY_PISTON.block()
}

fn is_moving(state: BlockState) -> bool {
    state.block() == block::MOVING_PISTON.block()
}

fn piston_type(sticky: bool) -> PistonKind {
    if sticky {
        PistonKind::Sticky
    } else {
        PistonKind::Normal
    }
}

/// Whether `base` is the extended piston this head belongs to.
fn is_base_of(head: BlockState, base: BlockState) -> bool {
    let sticky = head.get(PISTON_TYPE) == Some(PistonKind::Sticky);
    is_piston(base)
        && is_sticky_piston(base) == sticky
        && base.get(EXTENDED) == Some(true)
        && facing(base) == facing(head)
}

fn head_has_base<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, head: BlockState) -> bool {
    let behind = level.block(relative(pos, facing(head).opposite()));
    is_base_of(head, behind) || (is_moving(behind) && facing(behind) == facing(head))
}

fn offset(pos: BlockPos, direction: Direction, steps: i32) -> BlockPos {
    let [x, y, z] = direction.step();
    BlockPos::new(pos.x + x * steps, pos.y + y * steps, pos.z + z * steps)
}

/// Whether anything powers the piston. Its face takes no power, and what
/// would power the block above counts too: quasi-connectivity.
fn powered<W: Host>(level: &BlockWorld<'_, W>, pos: BlockPos, facing: Direction) -> bool {
    let from = |at: BlockPos, direction: Direction| {
        level.power_from(relative(at, direction), direction.opposite(), Wires::Count) > 0
    };
    if POWER_ORDER
        .into_iter()
        .any(|direction| direction != facing && from(pos, direction))
    {
        return true;
    }
    let above = relative(pos, Direction::Up);
    POWER_ORDER
        .into_iter()
        .any(|direction| direction != Direction::Down && from(above, direction))
}

/// Asks for the block event that brings the piston in line with its power.
fn react<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState) {
    let facing = facing(state);
    let powered = powered(level, pos, facing);
    let extended = state.get(EXTENDED) == Some(true);
    let data = direction_id(facing);
    if powered && !extended {
        let mut structure = level.take_structure();
        let moves = structure.resolve(level, pos, facing, true);
        level.keep_structure(structure);
        if moves {
            level.queue_block_event(pos, EXTEND, data);
        }
    } else if !powered && extended {
        let ahead = offset(pos, facing, 2);
        let state = level.block(ahead);
        let still_going_out = is_moving(state)
            && self::facing(state) == facing
            && level.moving_block(ahead).is_some_and(|moving| {
                moving.extending
                    && (moving.steps < 1
                        || moving.ticked == level.game_time() as u32
                        || level.world().is_some_and(|world| world.handling_tick()))
            });
        let kind = if still_going_out {
            RETRACT_ALONE
        } else {
            RETRACT
        };
        level.queue_block_event(pos, kind, data);
    }
}

fn direction_id(direction: Direction) -> u8 {
    DIRECTION_IDS
        .iter()
        .position(|&d| d == direction)
        .unwrap_or(0) as u8
}

fn block_event<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    kind: u8,
    data: u8,
) -> bool {
    let facing = facing(state);
    let powered = powered(level, pos, facing);
    if powered && kind != EXTEND {
        // Power came back before the retraction began.
        level.set_block(pos, set(state, EXTENDED, true), flags::SEND);
        return false;
    }
    if !powered && kind == EXTEND {
        return false;
    }
    let sticky = is_sticky_piston(state);
    if kind == EXTEND {
        if !shift(level, pos, facing, true) {
            return false;
        }
        let extended = set(state, EXTENDED, true);
        level.set_block(pos, extended, flags::DEFAULT | flags::MOVED);
        let pitch = level.varied(pos, 0.6, 0.25);
        level.play_sound(None, pos, "minecraft:block.piston.extend", 0.5, pitch);
        return true;
    }
    // A head still on its way out gets there first.
    let head = relative(pos, facing);
    arrive_now(level, head);
    let carrier = set(
        set(block::MOVING_PISTON, FACING, facing),
        PISTON_TYPE,
        piston_type(sticky),
    );
    level.set_block(pos, carrier, flags::NO_RESHAPE);
    let retracted = set(
        state.block().default_state(),
        FACING,
        DIRECTION_IDS[usize::from(data & 7) % 6],
    );
    level.set_moving(
        pos,
        MovingBlock {
            state: retracted,
            facing,
            extending: false,
            source: true,
            steps: 0,
            saved_steps: 0,
            ticked: 0,
        },
    );
    level.notify_neighbours(pos, carrier.block());
    level.reshape_around(pos, carrier, flags::SEND);
    let mut pulls = false;
    if sticky {
        let ahead = offset(pos, facing, 2);
        let pulled = level.block(ahead);
        let leaves = is_moving(pulled)
            && level
                .moving_block(ahead)
                .is_some_and(|moving| moving.facing == facing && moving.extending);
        if leaves {
            // The block it pushed stops where it was going and stays there.
            arrive_now(level, ahead);
            pulls = true;
        } else if kind == RETRACT
            && !pulled.data().is_air()
            && pushable(level, pulled, ahead, facing.opposite(), false, facing)
            && (pulled.block().data().piston_response() == PistonResponse::Normal
                || is_piston(pulled))
        {
            shift(level, pos, facing, false);
            pulls = true;
        }
    }
    if !pulls {
        level.set_block(head, block::AIR, flags::DEFAULT);
    }
    let pitch = level.varied(pos, 0.6, 0.15);
    level.play_sound(None, pos, "minecraft:block.piston.contract", 0.5, pitch);
    true
}

fn is_sticky(state: BlockState) -> bool {
    state.block() == block::SLIME_BLOCK.block() || state.block() == block::HONEY_BLOCK.block()
}

/// Slime and honey each hold on to everything but the other.
fn stick_together(a: BlockState, b: BlockState) -> bool {
    let slime = block::SLIME_BLOCK.block();
    let honey = block::HONEY_BLOCK.block();
    if (a.block() == slime && b.block() == honey) || (a.block() == honey && b.block() == slime) {
        return false;
    }
    is_sticky(a) || is_sticky(b)
}

/// Whether a piston may move the block. `along` is the way the caller is
/// looking at the block from, which decides blocks that are pushed but
/// never pulled.
fn pushable<W: Host>(
    level: &BlockWorld<'_, W>,
    state: BlockState,
    pos: BlockPos,
    motion: Direction,
    may_break: bool,
    along: Direction,
) -> bool {
    let (bottom, top) = (level.min_y(), level.max_y());
    if !(bottom..=top).contains(&pos.y)
        || (motion == Direction::Down && pos.y == bottom)
        || (motion == Direction::Up && pos.y == top)
    {
        return false;
    }
    if state.data().is_air() {
        return true;
    }
    let id = state.block();
    if [
        block::OBSIDIAN,
        block::CRYING_OBSIDIAN,
        block::RESPAWN_ANCHOR,
        block::REINFORCED_DEEPSLATE,
    ]
    .iter()
    .any(|fixed| fixed.block() == id)
    {
        return false;
    }
    if is_piston(state) {
        if state.get(EXTENDED) == Some(true) {
            return false;
        }
    } else {
        if id.data().destroy_speed == -1.0 {
            return false;
        }
        match id.data().piston_response() {
            PistonResponse::Block => return false,
            PistonResponse::Destroy => return may_break,
            PistonResponse::PushOnly => return motion == along,
            PistonResponse::Normal | PistonResponse::IgnoreEntity => {}
        }
    }
    id.data().block_entity_type().is_none()
}

/// The blocks one stroke of a piston moves and breaks. Kept between
/// strokes so its storage is reused.
#[derive(Default)]
pub struct Structure {
    piston: BlockPos,
    motion: Option<Direction>,
    /// In the order vanilla finds them, which is the reverse of the order
    /// they are taken up in.
    push: Vec<BlockPos>,
    destroy: Vec<BlockPos>,
    states: Vec<BlockState>,
    broken: Vec<BlockState>,
    vacated: Vec<(BlockPos, BlockState)>,
}

impl Structure {
    /// Finds what moves. `false` means the piston is stuck.
    fn resolve<W: Host>(
        &mut self,
        level: &BlockWorld<'_, W>,
        piston: BlockPos,
        facing: Direction,
        extending: bool,
    ) -> bool {
        self.push.clear();
        self.destroy.clear();
        self.piston = piston;
        let (start, motion) = if extending {
            (relative(piston, facing), facing)
        } else {
            (offset(piston, facing, 2), facing.opposite())
        };
        self.motion = Some(motion);
        if let Some(bounds) = level.world().and_then(|world| world.bounds())
            && !bounds.contains(start)
        {
            return false;
        }
        let state = level.block(start);
        if !pushable(level, state, start, motion, false, facing) {
            // What the head would hit may give way instead.
            if extending && state.block().data().piston_response() == PistonResponse::Destroy {
                self.destroy.push(start);
                return true;
            }
            return false;
        }
        if !self.line(level, start, motion) {
            return false;
        }
        let mut index = 0;
        while index < self.push.len() {
            let pos = self.push[index];
            if is_sticky(level.block(pos)) && !self.branches(level, pos) {
                return false;
            }
            index += 1;
        }
        // Reject the whole stroke before taking up any block at the edge.
        if let Some(bounds) = level.world().and_then(|world| world.bounds()) {
            return self
                .push
                .iter()
                .all(|&pos| bounds.contains(relative(pos, motion)));
        }
        true
    }

    fn motion(&self) -> Direction {
        self.motion.unwrap_or(Direction::North)
    }

    /// Takes in the row of blocks through `origin`: those a sticky block
    /// drags behind it, then those pushed ahead. `along` is the way the
    /// row was reached.
    fn line<W: Host>(
        &mut self,
        level: &BlockWorld<'_, W>,
        origin: BlockPos,
        along: Direction,
    ) -> bool {
        let motion = self.motion();
        let mut state = level.block(origin);
        if state.data().is_air()
            || !pushable(level, state, origin, motion, false, along)
            || origin == self.piston
            || self.push.contains(&origin)
        {
            return true;
        }
        let mut length = 1;
        if length + self.push.len() > PUSH_LIMIT {
            return false;
        }
        while is_sticky(state) {
            let behind = offset(origin, motion.opposite(), length as i32);
            let before = state;
            state = level.block(behind);
            if state.data().is_air()
                || !stick_together(before, state)
                || !pushable(level, state, behind, motion, false, motion.opposite())
                || behind == self.piston
            {
                break;
            }
            length += 1;
            if length + self.push.len() > PUSH_LIMIT {
                return false;
            }
        }
        for back in (0..length).rev() {
            self.push
                .push(offset(origin, motion.opposite(), back as i32));
        }
        let mut added = length;
        let mut step = 0;
        loop {
            step += 1;
            let ahead = offset(origin, motion, step);
            if let Some(index) = self.push.iter().position(|&pos| pos == ahead) {
                // The row runs into blocks that already move: it goes
                // before them, and what it holds on to comes along.
                let tail = self.push.len() - added;
                self.push[index..].rotate_left(tail - index);
                for at in 0..=index + added {
                    let pos = self.push[at];
                    if is_sticky(level.block(pos)) && !self.branches(level, pos) {
                        return false;
                    }
                }
                return true;
            }
            let state = level.block(ahead);
            if state.data().is_air() {
                return true;
            }
            if !pushable(level, state, ahead, motion, true, motion) || ahead == self.piston {
                return false;
            }
            if state.block().data().piston_response() == PistonResponse::Destroy {
                self.destroy.push(ahead);
                return true;
            }
            if self.push.len() >= PUSH_LIMIT {
                return false;
            }
            self.push.push(ahead);
            added += 1;
        }
    }

    /// Takes in what a sticky block at `pos` holds on to at its sides.
    fn branches<W: Host>(&mut self, level: &BlockWorld<'_, W>, pos: BlockPos) -> bool {
        let state = level.block(pos);
        let motion = self.motion();
        for direction in POWER_ORDER {
            if direction.axis() == motion.axis() {
                continue;
            }
            let beside = relative(pos, direction);
            if stick_together(level.block(beside), state) && !self.line(level, beside, direction) {
                return false;
            }
        }
        true
    }
}

/// Moves what the piston at `pos` pushes, or what a sticky one pulls.
/// `false` means nothing could move.
fn shift<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    facing: Direction,
    extending: bool,
) -> bool {
    let head = relative(pos, facing);
    if !extending && level.block(head).block() == block::PISTON_HEAD.block() {
        level.set_block(head, block::AIR, flags::NO_RESHAPE);
    }
    let mut structure = level.take_structure();
    let moved = structure.resolve(level, pos, facing, extending);
    if moved {
        structure.carry(level, pos, facing, extending);
    }
    level.keep_structure(structure);
    moved
}

impl Structure {
    fn carry<W: Host>(
        &mut self,
        level: &mut BlockWorld<'_, W>,
        piston: BlockPos,
        facing: Direction,
        extending: bool,
    ) {
        let motion = self.motion();
        let head = relative(piston, facing);
        self.states.clear();
        self.states
            .extend(self.push.iter().map(|&pos| level.block(pos)));
        // Places a block leaves that nothing moves into, in the order of
        // vanilla's hash map.
        self.vacated.clear();
        for (&pos, &state) in self.push.iter().zip(&self.states) {
            let filled =
                (extending && pos == head) || self.push.contains(&relative(pos, motion.opposite()));
            if !filled {
                self.vacated.push((pos, state));
            }
        }
        java_set_order(&mut self.vacated, |entry| entry.0);

        self.broken.clear();
        for &pos in self.destroy.iter().rev() {
            let state = level.block(pos);
            self.broken.push(state);
            // Capture the inventory before the piston replaces the box.
            if let Some(drop) = level.world().map_or_else(
                || Some(Effect::Drops { pos, state }),
                |world| world.piston_drop(pos, state),
            ) {
                level.effects.push(drop);
            }
            level.set_block(pos, block::AIR, flags::SEND | flags::NO_RESHAPE);
        }
        let carrier = set(block::MOVING_PISTON, FACING, facing);
        for (&from, &state) in self.push.iter().zip(&self.states).rev() {
            let to = relative(from, motion);
            level.set_block(to, carrier, flags::MOVED);
            level.set_moving(
                to,
                MovingBlock {
                    state,
                    facing,
                    extending,
                    source: false,
                    steps: 0,
                    saved_steps: 0,
                    ticked: 0,
                },
            );
        }
        if extending {
            let sticky = is_sticky_piston(level.block(piston));
            let kind = piston_type(sticky);
            let head_state = set(set(block::PISTON_HEAD, FACING, facing), PISTON_TYPE, kind);
            level.set_block(head, set(carrier, PISTON_TYPE, kind), flags::MOVED);
            level.set_moving(
                head,
                MovingBlock {
                    state: head_state,
                    facing,
                    extending: true,
                    source: true,
                    steps: 0,
                    saved_steps: 0,
                    ticked: 0,
                },
            );
        }
        for &(pos, _) in &self.vacated {
            level.set_block(
                pos,
                block::AIR,
                flags::SEND | flags::NO_RESHAPE | flags::MOVED,
            );
        }
        for &(pos, state) in &self.vacated {
            (level.behaviour(state).reshape_diagonals)(level, pos, state, flags::SEND, 511);
            level.reshape_around(pos, block::AIR, flags::SEND);
        }
        for (&pos, &state) in self.destroy.iter().rev().zip(&self.broken) {
            (level.behaviour(state).reshape_diagonals)(level, pos, state, flags::SEND, 511);
            level.notify_neighbours(pos, state.block());
        }
        for (&pos, &state) in self.push.iter().zip(&self.states).rev() {
            level.notify_neighbours(pos, state.block());
        }
        if extending {
            level.notify_neighbours(head, block::PISTON_HEAD.block());
        }
    }
}

impl<W: Host> BlockWorld<'_, W> {
    /// Advance in launch order. The host sweeps entities before each half step.
    pub fn advance_pistons(
        &mut self,
        moving: &mut Vec<BlockPos>,
        mut sweep: impl FnMut(&mut Self, BlockPos, MovingBlock),
    ) {
        let now = self.game_time() as u32;
        moving.retain(|&pos| {
            // A second entry for a block that already moved this tick is stale.
            let Some(block) = self.moving_block(pos).filter(|b| b.ticked != now) else {
                return false;
            };
            if block.steps < 2 {
                sweep(self, pos, block);
            }
            advance(self, pos);
            self.moving_block(pos).is_some()
        });
    }

    /// The block a piston is moving into `pos`.
    pub fn moving_block(&self, pos: BlockPos) -> Option<MovingBlock> {
        self.world()?.moving_block(pos)
    }

    fn set_moving(&mut self, pos: BlockPos, moving: MovingBlock) {
        if let Some(world) = self.world_mut() {
            world.start_moving(pos, moving);
        }
    }

    /// A pitch near `base`, varied by place and time the way vanilla's
    /// random pitches vary.
    pub(super) fn varied(&self, pos: BlockPos, base: f32, spread: f32) -> f32 {
        let mix = (pos.x.wrapping_mul(73_856_093)
            ^ pos.y.wrapping_mul(19_349_663)
            ^ pos.z.wrapping_mul(83_492_791)
            ^ self.game_time() as i32) as u32;
        base + spread * (mix % 1024) as f32 / 1024.0
    }
}

/// The state `state` takes at `pos` once each neighbour has had its say,
/// with the ticks that asks for. An observer set down by a piston starts
/// its pulse here.
fn settle<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    mut state: BlockState,
) -> BlockState {
    for direction in NEIGHBOUR_ORDER {
        let change = NeighbourChange {
            pos,
            state,
            direction,
            neighbour: level.block(relative(pos, direction)),
        };
        (level.behaviour(state).schedule_neighbour_ticks)(level, change);
        state = (level.behaviour(state).reshape)(level, change);
    }
    state
}

/// One tick of the block moving into `pos`: half a block further, or its
/// arrival once it has gone the whole way.
pub fn advance<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
    let Some(mut moving) = level.moving_block(pos) else {
        return;
    };
    let now = level.game_time() as u32;
    if moving.steps < 2 {
        moving.saved_steps = moving.steps;
        moving.steps += 1;
        moving.ticked = now;
        if let Some(world) = level.world_mut() {
            world.advance_moving(pos, moving);
        }
        return;
    }
    if let Some(world) = level.world_mut() {
        world.remove_moving(pos);
    }
    if !is_moving(level.block(pos)) {
        return;
    }
    let settled = settle(level, pos, moving.state);
    if settled.data().is_air() {
        // It can't stay where it was put: it drops.
        level.set_block(pos, moving.state, flags::NO_RESHAPE | flags::MOVED);
        level.break_unsupported(pos);
    } else {
        let settled = match settled.get(WATERLOGGED) {
            Some(true) => set(settled, WATERLOGGED, false),
            _ => settled,
        };
        level.set_block(pos, settled, flags::DEFAULT | flags::MOVED);
        level.notify(pos, settled.block());
    }
}

/// Ends a move early, as a piston does to its own head and to the block
/// it was pushing when it is told to retract mid-stroke.
fn arrive_now<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos) {
    let Some(moving) = level.moving_block(pos) else {
        return;
    };
    if let Some(world) = level.world_mut() {
        world.remove_moving(pos);
    }
    if !is_moving(level.block(pos)) {
        return;
    }
    let state = if moving.source {
        block::AIR
    } else {
        settle(level, pos, moving.state)
    };
    level.set_block(pos, state, flags::DEFAULT);
    level.notify(pos, state.block());
}
