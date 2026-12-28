//! Sulphur springs: where the loaded ones are and how long each has waited.
//! `game/springs.rs` moves and sickens whoever is near.

use glowberry_data::{
    BlockState,
    property::{POTENT_SULFUR_STATE, SulfurVentPhase as Phase},
};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::BlockPos;
use glowberry_terrain::random::{Rng, Xoroshiro, hash};
use smallvec::SmallVec;

use super::{
    World,
    chunk::{Chunk, ChunkPos},
};
use crate::{
    block::{
        BlockWorld, Rules, flags,
        spring::{is_active, phase, takes_turns},
    },
    block_entity::{BlockEntityData, LocalPos},
};

pub(crate) const ID: &str = "minecraft:potent_sulfur";
/// Any more water than this smothers a spring.
const DEEPEST: u8 = 4;
/// Springs count in whole seconds of game time.
const SECOND: i64 = 20;
/// Every spring keeps a rhythm of its own, which goes by where it is and is
/// the same in every world. Fitted to the waits of 70,000 springs and the
/// eruptions of 94,000.
const RHYTHM: [i64; 2] = [0x2000_4e93_d684_bf5e, 0x2407_71e3_0003_ef56];

/// What the block keeps. It needs no allocation.
#[derive(Clone, Debug, Default)]
pub struct Spring {
    clock: Clock,
    extra: Option<Box<Compound>>,
}

#[derive(Clone, Copy, Debug)]
enum Clock {
    /// Seconds left, standing still.
    Held(i32),
    /// Running out at this second of game time. It wraps, which keeps a
    /// block entity small.
    Until(i32),
}

impl Default for Clock {
    fn default() -> Self {
        Self::Held(-1)
    }
}

fn second(time: i64) -> i32 {
    time.div_euclid(SECOND) as i32
}

impl Clock {
    fn seconds(self, now: i64) -> i32 {
        match self {
            Self::Held(seconds) => seconds,
            Self::Until(end) => end.wrapping_sub(second(now)).max(0),
        }
    }
}

impl Spring {
    pub fn extra(&self) -> Option<&Compound> {
        self.extra.as_deref()
    }

    pub fn running(&self) -> bool {
        matches!(self.clock, Clock::Until(_))
    }

    pub fn load(mut data: Compound) -> Self {
        let clock = data.int("countdown").map_or(Clock::default(), Clock::Held);
        for key in ["id", "x", "y", "z", "keepPacked", "countdown"] {
            data.remove(key);
        }
        if data.compound("components").is_some_and(Compound::is_empty) {
            data.remove("components");
        }
        let extra = (!data.is_empty()).then(|| Box::new(data));
        Self { clock, extra }
    }

    pub fn save(&self, mut data: Compound, now: i64) -> Compound {
        data.insert("components", Compound::new());
        for (key, value) in self.extra().into_iter().flat_map(Compound::iter) {
            data.insert(key, value.clone());
        }
        data.with("countdown", self.clock.seconds(now))
    }
}

/// How many seconds a spring under this much water waits, or erupts for.
fn lasts(pos: BlockPos, phase: Phase, depth: u8) -> i32 {
    let seed = hash::block_seed(pos.x, pos.y, pos.z);
    let mut rng = Xoroshiro::from_state(seed ^ RHYTHM[0], RHYTHM[1]);
    let depth = i32::from(depth);
    let wait = depth * 10 + 4 + rng.next_int_below(16);
    if phase == Phase::Erupting {
        (depth - 1 + rng.next_int_below(2)).max(0)
    } else {
        wait
    }
}

/// The loaded springs with something to do.
#[derive(Default)]
pub(crate) struct Springs {
    /// Shooting up water, which needs a look every tick.
    active: Vec<BlockPos>,
    /// Giving off gas or waiting, which needs one twice a second.
    calm: Vec<BlockPos>,
}

impl Springs {
    fn list(&mut self, state: BlockState) -> Option<&mut Vec<BlockPos>> {
        match phase(state)? {
            Phase::Dry => None,
            now if is_active(now) => Some(&mut self.active),
            _ => Some(&mut self.calm),
        }
    }

    pub fn load(&mut self, rules: &Rules, pos: ChunkPos, chunk: &Chunk) {
        for &kind in &rules.springs {
            chunk.block_positions(pos, kind, |at| {
                let state = chunk.block((at.x & 15) as usize, at.y, (at.z & 15) as usize);
                if let Some(list) = self.list(state) {
                    list.push(at);
                }
            });
        }
    }

    /// Returns whether the spring's clock has to stop.
    pub fn changed(
        &mut self,
        rules: &Rules,
        pos: BlockPos,
        old: BlockState,
        new: BlockState,
    ) -> bool {
        let counts = |state| phase(state).is_some_and(takes_turns);
        let mut stops = false;
        if rules.springs.contains(&old.block())
            && let Some(list) = self.list(old)
        {
            list.retain(|&at| at != pos);
            stops = counts(old) && !counts(new);
        }
        if rules.springs.contains(&new.block())
            && let Some(list) = self.list(new)
        {
            list.push(pos);
        }
        stops
    }

    pub fn unload(&mut self, loaded: impl Fn(ChunkPos) -> bool) {
        for list in [&mut self.active, &mut self.calm] {
            list.retain(|&at| loaded(ChunkPos::of_block(at)));
        }
    }
}

/// Keeps what is left on the clock of a spring that no longer takes turns.
pub(super) fn hold(chunk: &mut Chunk, pos: BlockPos, now: i64) {
    let entity = LocalPos::from_block(pos).and_then(|at| chunk.block_entity_mut(at));
    if let Some(BlockEntityData::Spring(spring)) = entity.map(|be| &mut be.data) {
        spring.clock = Clock::Held(spring.clock.seconds(now));
    }
}

impl World {
    /// The springs to look at this tick.
    pub(crate) fn due_springs(&self) -> SmallVec<[BlockPos; 8]> {
        let Springs { active, calm } = &self.springs;
        let calm = match self.time % (SECOND / 2) {
            0 => &calm[..],
            _ => &[],
        };
        active.iter().chain(calm).copied().collect()
    }

    /// How deep the water over a spring is, unless there is too much of it or
    /// something in or on it stops the spring.
    pub(crate) fn spring_depth(&self, pos: BlockPos) -> Option<u8> {
        for depth in 0..=DEEPEST {
            let above = self.block(BlockPos::new(pos.x, pos.y + 1 + i32::from(depth), pos.z));
            let data = above.data();
            if !data.collision.boxes().is_empty() {
                return None;
            }
            if !(data.fluid.is_water() && data.fluid.is_source()) {
                return Some(depth);
            }
        }
        None
    }

    /// Counts a second down for a spring that waits or erupts. Returns
    /// whether that was the last. The time stands still without a `depth`,
    /// and only a start or a stop touches the chunk.
    pub(super) fn count_down(&mut self, pos: BlockPos, phase: Phase, depth: Option<u8>) -> bool {
        let clock = match self.block_entity(pos).map(|be| &be.data) {
            Some(BlockEntityData::Spring(spring)) => spring.clock,
            _ => Clock::default(),
        };
        let left = clock.seconds(self.time - 1);
        let running = matches!(clock, Clock::Until(_));
        let next = match depth {
            None if running => Clock::Held(left),
            None => return false,
            Some(_) if left > 1 && running => return false,
            Some(depth) => {
                let seconds = if left > 0 {
                    left - 1
                } else {
                    lasts(pos, phase, depth)
                };
                match seconds {
                    0 => Clock::Held(0),
                    _ => Clock::Until(second(self.time).wrapping_add(seconds)),
                }
            }
        };
        self.set_spring_clock(pos, next);
        depth.is_some() && matches!(next, Clock::Held(0))
    }

    fn set_spring_clock(&mut self, pos: BlockPos, clock: Clock) {
        // Older saves hold springs without data.
        if !matches!(
            self.block_entity(pos).map(|be| &be.data),
            Some(BlockEntityData::Spring(_))
        ) {
            self.set_block_entity(pos, BlockEntityData::Spring(Spring::default()));
        }
        if let Some(BlockEntityData::Spring(spring)) =
            self.block_entity_mut(pos).map(|be| &mut be.data)
        {
            spring.clock = clock;
        }
    }

    pub(crate) fn restart_spring_clock(&mut self, pos: BlockPos) {
        if let Some(BlockEntityData::Spring(spring)) = self.block_entity(pos).map(|be| &be.data)
            && !matches!(spring.clock, Clock::Held(-1))
        {
            self.set_spring_clock(pos, Clock::default());
        }
    }
}

/// Once a second, lets the time run for a spring that takes turns and has it
/// change over when it is up.
pub(crate) fn take_turn(level: &mut BlockWorld<'_>, pos: BlockPos, depth: Option<u8>) {
    let state = level.block(pos);
    let Some(now) = phase(state).filter(|&now| takes_turns(now)) else {
        return;
    };
    let Some(world) = level.world_mut() else {
        return;
    };
    if world.time % SECOND != 0 || !world.count_down(pos, now, depth) {
        return;
    }
    let next = match now {
        Phase::Dormant => Phase::Erupting,
        _ => Phase::Dormant,
    };
    if let Some(state) = state.with(POTENT_SULFUR_STATE, next)
        && level.set_block(pos, state, flags::DEFAULT)
    {
        let event = if is_active(next) {
            glowberry_data::game_event::BLOCK_ACTIVATE
        } else {
            glowberry_data::game_event::BLOCK_DEACTIVATE
        };
        level.emit_game_event(pos, event, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Timed on a vanilla server.
    #[test]
    fn each_spring_keeps_vanillas_rhythm() {
        let waits = (0..16).map(|x| lasts(BlockPos::new(x, 79, 0), Phase::Dormant, 1) - 14);
        let vanilla = [3, 6, 4, 7, 0, 14, 12, 11, 2, 11, 9, 4, 11, 11, 12, 15];
        assert!(waits.eq(vanilla));
        let here = BlockPos::new(8, 79, 8);
        assert_eq!(lasts(here, Phase::Dormant, 1), 22);
        assert_eq!(lasts(here, Phase::Dormant, 4), 52);
        assert_eq!(lasts(here, Phase::Erupting, 1), 1);
        assert_eq!(lasts(here, Phase::Erupting, 4), 4);
    }
}
