//! Only chunks with pressure plates, tripwire or standing hooks need an entry.

use std::{collections::HashMap, hash::BuildHasherDefault, ops::RangeInclusive, sync::Arc};

use glowberry_data::{BlockState, block};

use super::{Chunk, ChunkHasher, ChunkPos, World};
use crate::block::{Rules, is_plate, is_tripwire};

#[derive(Default)]
pub(super) struct Triggers(HashMap<ChunkPos, u32, BuildHasherDefault<ChunkHasher>>);

// All three checks depend only on the block id. A power change keeps the count.
fn triggers(rules: &Rules, state: BlockState) -> bool {
    rules.behaviour(state).stood_on.is_some() || is_tripwire(state) || is_plate(state)
}

impl Triggers {
    pub fn load(&mut self, rules: &Rules, pos: ChunkPos, chunk: &Chunk) {
        let mut count = 0;
        for section in &chunk.sections {
            section
                .blocks
                .for_each_nonzero(|state| u8::from(triggers(rules, state)), |_, _| count += 1);
        }
        if count == 0 {
            self.unload(pos);
        } else {
            self.0.insert(pos, count);
        }
    }

    pub fn changed(&mut self, rules: &Rules, pos: ChunkPos, old: BlockState, new: BlockState) {
        match (triggers(rules, old), triggers(rules, new)) {
            (false, true) => *self.0.entry(pos).or_default() += 1,
            (true, false) => {
                // Flow can edit a decorated chunk before its final count.
                if let Some(count) = self.0.get_mut(&pos) {
                    *count -= 1;
                    if *count == 0 {
                        self.unload(pos);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn unload(&mut self, pos: ChunkPos) {
        self.0.remove(&pos);
    }
}

impl World {
    /// Whether any loaded block could react to an entity standing in it.
    pub(crate) fn has_step_triggers(&self, rules: &Arc<Rules>) -> bool {
        !self.step_triggers.0.is_empty() || self.step_triggers_anywhere(rules)
    }

    /// The same for the chunks under these blocks alone.
    pub(crate) fn has_step_triggers_in(
        &self,
        rules: &Arc<Rules>,
        x: RangeInclusive<i32>,
        z: RangeInclusive<i32>,
    ) -> bool {
        let chunks = |blocks: RangeInclusive<i32>| blocks.start() >> 4..=blocks.end() >> 4;
        chunks(x).any(|x| {
            chunks(z.clone()).any(|z| self.step_triggers.0.contains_key(&ChunkPos { x, z }))
        }) || self.step_triggers_anywhere(rules)
    }

    /// Only the indexed rules can use the counts. Outside loaded chunks the
    /// scan reads void air, which can itself have a standing hook.
    fn step_triggers_anywhere(&self, rules: &Arc<Rules>) -> bool {
        !Arc::ptr_eq(rules, &self.block_rules)
            || rules.behaviour(block::VOID_AIR).stood_on.is_some()
    }
}
