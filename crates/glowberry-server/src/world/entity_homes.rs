//! What the dimensions' IO threads have to know about each other before one
//! of them can drop a stored entity. Its new home may be another dimension's
//! chunk or a player's file, which a different thread writes.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use super::Dimension;

/// One dimension's handle on the record its world shares. An idle world
/// keeps nothing in it.
#[derive(Clone)]
pub struct Homes {
    dimension: usize,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Default)]
pub(super) struct Shared {
    /// Entities the game has let go of whose new home isn't on disk yet.
    released: HashSet<u128>,
    /// Full saves begun and the last one whose entities are all on disk.
    /// Each writes every live entity where it is, so any copy left behind
    /// earlier has a newer one by then.
    begun: u64,
    stored: u64,
    /// A bit for each dimension that has yet to finish the last one begun.
    awaiting: u8,
    dimensions: [Counts; 3],
    #[cfg(test)]
    fail_writes: [bool; 3],
}

/// What a dimension's IO thread still has to do about its entities.
#[derive(Clone, Copy, Default)]
pub(super) struct Counts {
    /// Passes sent to it.
    queued: usize,
    /// Copies left behind by entities that are stored somewhere else next.
    pub left: usize,
    /// Chunks whose last write failed.
    pub unwritten: usize,
}

/// Marks a save that couldn't store every live entity.
const INCOMPLETE: u8 = 0x80;

impl Homes {
    pub fn new(dimension: Dimension) -> Self {
        Self {
            dimension: dimension as usize,
            shared: Default::default(),
        }
    }

    pub fn in_dimension(&self, dimension: Dimension) -> Self {
        Self {
            dimension: dimension as usize,
            shared: self.shared.clone(),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Call it before sending the write that has these entities, or the
    /// write could finish first.
    pub fn release(&self, uuids: impl IntoIterator<Item = u128>) {
        self.lock().released.extend(uuids);
    }

    /// Counts a pass about to be sent and returns the full save it is part
    /// of, or the next one.
    pub(super) fn sent(&self) -> u64 {
        let mut shared = self.lock();
        shared.dimensions[self.dimension].queued += 1;
        shared.next_save()
    }

    pub fn has_left_copies(&self) -> bool {
        self.lock().dimensions[self.dimension].left > 0
    }

    /// Whether the IO thread has no entity work left, so nothing is lost by
    /// closing the dimension.
    pub fn is_settled(&self) -> bool {
        let Counts {
            queued,
            left,
            unwritten,
        } = self.lock().dimensions[self.dimension];
        queued + left + unwritten == 0
    }

    /// Begins a full save's last step once its writes are sent. Each open
    /// dimension then has to report the number this returns.
    pub fn begin(&self, open: impl Iterator<Item = Dimension>, complete: bool) -> u64 {
        let mut shared = self.lock();
        shared.awaiting = open.fold(0, |bits, dimension| bits | 1 << dimension as u8);
        if !complete {
            shared.awaiting |= INCOMPLETE;
        }
        shared.begun += 1;
        shared.begun
    }

    pub(super) fn finished(&self, save: u64) {
        let mut shared = self.lock();
        if save == shared.begun {
            shared.awaiting &= !(1 << self.dimension);
            if shared.awaiting == 0 {
                shared.stored = save;
            }
        }
    }

    /// Notes what is left after a pass, if one just ended.
    pub(super) fn report(&self, left: usize, unwritten: usize, ended_pass: bool) {
        let counts = &mut self.lock().dimensions[self.dimension];
        counts.queued -= usize::from(ended_pass);
        counts.left = left;
        counts.unwritten = unwritten;
    }

    /// Makes this dimension's entity writes fail, or lets them through again.
    #[cfg(test)]
    pub fn fail_writes(&self, fail: bool) {
        self.lock().fail_writes[self.dimension] = fail;
    }

    #[cfg(test)]
    pub(super) fn writes_fail(&self) -> bool {
        self.lock().fail_writes[self.dimension]
    }

    /// Entities let go of without a stored home, and copies left behind and
    /// failed writes in every dimension.
    #[cfg(test)]
    pub fn outstanding(&self) -> [usize; 3] {
        let shared = self.lock();
        let sum = |count: fn(&Counts) -> usize| shared.dimensions.iter().map(count).sum();
        [shared.released.len(), sum(|c| c.left), sum(|c| c.unwritten)]
    }
}

impl Shared {
    /// The full save that will next store every live entity.
    pub(super) fn next_save(&self) -> u64 {
        self.begun + 1
    }

    pub(super) fn stored(&self) -> u64 {
        self.stored
    }

    pub(super) fn is_released(&self, uuid: u128) -> bool {
        self.released.contains(&uuid)
    }

    pub(super) fn has_released(&self) -> bool {
        !self.released.is_empty()
    }

    /// These are on disk, or the game has them again.
    pub(super) fn settle(&mut self, uuids: &[u128]) {
        if self.released.is_empty() {
            return;
        }
        for uuid in uuids {
            self.released.remove(uuid);
        }
        if self.released.is_empty() {
            self.released.shrink_to_fit();
        }
    }
}
