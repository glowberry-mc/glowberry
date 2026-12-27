//! Only chunks with something to tread on or shoot at need an entry.

use std::{collections::HashMap, hash::BuildHasherDefault, ops::RangeInclusive, sync::Arc};

use glowberry_data::{BlockState, block};

use super::{Chunk, ChunkHasher, ChunkPos, World};
use crate::block::{Rules, is_plate, is_tripwire};

/// How many blocks of a kind each chunk holds.
#[derive(Default)]
struct Counts(HashMap<ChunkPos, u32, BuildHasherDefault<ChunkHasher>>);

#[derive(Default)]
pub(super) struct Triggers {
    /// Pressure plates, tripwire and standing hooks.
    steps: Counts,
    /// Blocks an arrow can hold down.
    arrows: Counts,
}

const STEP: u8 = 1;
const ARROW: u8 = 2;

// All the checks depend only on the block id. A power change keeps the count.
fn triggers(rules: &Rules, state: BlockState) -> u8 {
    let behaviour = rules.behaviour(state);
    let step = behaviour.stood_on.is_some() || is_tripwire(state) || is_plate(state);
    let arrow = behaviour.arrow_inside.is_some();
    (u8::from(step) * STEP) | (u8::from(arrow) * ARROW)
}

impl Counts {
    fn load(&mut self, pos: ChunkPos, count: u32) {
        if count == 0 {
            self.0.remove(&pos);
        } else {
            self.0.insert(pos, count);
        }
    }

    fn changed(&mut self, pos: ChunkPos, before: bool, after: bool) {
        match (before, after) {
            (false, true) => *self.0.entry(pos).or_default() += 1,
            (true, false) => {
                // Flow can edit a decorated chunk before its final count.
                if let Some(count) = self.0.get_mut(&pos) {
                    *count -= 1;
                    if *count == 0 {
                        self.0.remove(&pos);
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether the chunks under these blocks hold any.
    fn any_in(&self, x: &RangeInclusive<i32>, z: &RangeInclusive<i32>) -> bool {
        let chunks = |blocks: &RangeInclusive<i32>| blocks.start() >> 4..=blocks.end() >> 4;
        !self.0.is_empty()
            && chunks(x).any(|x| chunks(z).any(|z| self.0.contains_key(&ChunkPos { x, z })))
    }
}

impl Triggers {
    pub fn load(&mut self, rules: &Rules, pos: ChunkPos, chunk: &Chunk) {
        let (mut steps, mut arrows) = (0, 0);
        for section in &chunk.sections {
            section.blocks.for_each_nonzero(
                |state| triggers(rules, state),
                |_, kinds| {
                    steps += u32::from(kinds & STEP != 0);
                    arrows += u32::from(kinds & ARROW != 0);
                },
            );
        }
        self.steps.load(pos, steps);
        self.arrows.load(pos, arrows);
    }

    pub fn changed(&mut self, rules: &Rules, pos: ChunkPos, old: BlockState, new: BlockState) {
        let (old, new) = (triggers(rules, old), triggers(rules, new));
        if old != new {
            self.steps.changed(pos, old & STEP != 0, new & STEP != 0);
            self.arrows.changed(pos, old & ARROW != 0, new & ARROW != 0);
        }
    }

    pub fn unload(&mut self, pos: ChunkPos) {
        self.steps.0.remove(&pos);
        self.arrows.0.remove(&pos);
    }
}

impl World {
    /// Whether any loaded block could react to an entity standing in it.
    pub(crate) fn has_step_triggers(&self, rules: &Arc<Rules>) -> bool {
        !self.step_triggers.steps.0.is_empty() || self.step_triggers_anywhere(rules)
    }

    /// The same for the chunks under these blocks alone.
    pub(crate) fn has_step_triggers_in(
        &self,
        rules: &Arc<Rules>,
        x: RangeInclusive<i32>,
        z: RangeInclusive<i32>,
    ) -> bool {
        self.step_triggers.steps.any_in(&x, &z) || self.step_triggers_anywhere(rules)
    }

    /// Whether anything in the chunks under these blocks could react to a
    /// projectile inside it. Most blocks that do only feel an arrow.
    pub(crate) fn has_flight_triggers_in(
        &self,
        rules: &Arc<Rules>,
        x: RangeInclusive<i32>,
        z: RangeInclusive<i32>,
        arrow: bool,
    ) -> bool {
        self.step_triggers.steps.any_in(&x, &z)
            || arrow && self.step_triggers.arrows.any_in(&x, &z)
            || !Arc::ptr_eq(rules, &self.block_rules)
    }

    /// Only the indexed rules can use the counts. Outside loaded chunks the
    /// scan reads void air, which can itself have a standing hook.
    fn step_triggers_anywhere(&self, rules: &Arc<Rules>) -> bool {
        !Arc::ptr_eq(rules, &self.block_rules)
            || rules.behaviour(block::VOID_AIR).stood_on.is_some()
    }
}
