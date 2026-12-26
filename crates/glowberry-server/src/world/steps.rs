//! Only chunks with pressure plates, tripwire or standing hooks need an entry.

use std::{collections::HashMap, sync::Arc};

use glowberry_data::{BlockState, block};

use super::{Chunk, ChunkPos, World};
use crate::block::{Rules, is_plate, is_tripwire};

#[derive(Default)]
pub(super) struct Triggers(HashMap<ChunkPos, u32>);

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
    pub(crate) fn has_step_triggers(&self, rules: &Arc<Rules>) -> bool {
        // Only the indexed rules can use the count. Outside loaded chunks
        // the scan reads void air, which can itself have a standing hook.
        !self.step_triggers.0.is_empty()
            || !Arc::ptr_eq(rules, &self.block_rules)
            || rules.behaviour(block::VOID_AIR).stood_on.is_some()
    }
}
