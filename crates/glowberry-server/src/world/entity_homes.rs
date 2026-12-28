//! What the dimensions' IO threads have to know about each other before one
//! of them can drop a stored entity. Its new home may be another dimension's
//! chunk or a player's file, which a different thread writes.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use glowberry_anvil::RegionOptions;

use super::Dimension;

/// One dimension's handle on the record its world shares. An idle world
/// keeps nothing in it.
#[derive(Clone)]
pub struct Homes {
    dimension: usize,
    /// How every dimension writes its region files.
    pub regions: RegionOptions,
    /// The same failure signal as the game thread, even while it sleeps.
    #[cfg(not(target_arch = "wasm32"))]
    pub failure: tokio::sync::watch::Sender<bool>,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Default)]
pub(super) struct Shared {
    /// Entities the game has let go of, each with the pass that takes it to
    /// its new home, until its bytes are on disk there.
    released: HashMap<u128, u64>,
    /// A player file may be the last copy of these entities. Include
    /// queued snapshots, since the next save can overtake the disk.
    players: Vec<PlayerHome>,
    /// Numbers the passes and full saves in the order the game sends them.
    sent: u64,
    /// The last full save sent and the last one whose entities are all on
    /// disk. Each writes every live entity where it is, so any copy left
    /// behind in an earlier pass has a newer one by then.
    begun: u64,
    stored: u64,
    /// A bit for each dimension that has yet to finish the last one begun.
    awaiting: u8,
    dimensions: [Counts; 3],
    #[cfg(test)]
    failures: [Failures; 3],
    #[cfg(test)]
    pub(super) after_write: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct PlayerHome {
    owner: u128,
    entity: u128,
    pass: u64,
}

/// What a test makes go wrong.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
pub struct Failures {
    pub reads: bool,
    pub writes: bool,
}

/// What a dimension's IO thread still has to do about its entities.
#[derive(Default)]
pub(super) struct Counts {
    /// Passes sent to it.
    queued: usize,
    /// Copies left behind by entities that are stored somewhere else next.
    pub left: usize,
    /// Chunks with something they have yet to store after a failure.
    pub unwritten: usize,
}

impl Homes {
    pub fn new(dimension: Dimension) -> Self {
        Self {
            dimension: dimension as usize,
            regions: RegionOptions::default(),
            #[cfg(not(target_arch = "wasm32"))]
            failure: tokio::sync::watch::channel(false).0,
            shared: Default::default(),
        }
    }

    pub fn in_dimension(&self, dimension: Dimension) -> Self {
        Self {
            dimension: dimension as usize,
            regions: self.regions,
            #[cfg(not(target_arch = "wasm32"))]
            failure: self.failure.clone(),
            shared: self.shared.clone(),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Call it before sending the write that has these entities, or the
    /// write could finish first.
    pub fn release(&self, uuids: impl IntoIterator<Item = u128>) {
        let mut shared = self.lock();
        let pass = shared.sent + 1;
        let uuids = uuids.into_iter().map(|uuid| (uuid, pass));
        shared.released.extend(uuids);
    }

    /// Adds the entities the game has let go of that aren't on disk yet.
    pub fn add_released(&self, into: &mut Vec<u128>) {
        into.extend(self.lock().released.keys());
    }

    /// These are back in the game, so it answers for them again.
    pub fn returned(&self, uuids: &[u128]) {
        self.lock().settle(uuids, u64::MAX);
    }

    /// A rejoining player can bring a mount back from a pending write.
    /// Their next save may have a different mount, or none at all.
    pub fn returned_mount(&self, tree: &crate::entity::saved::EntityTree) {
        self.lock()
            .released
            .retain(|&uuid, _| !tree.contains_uuid(uuid));
    }

    /// Counts a pass about to be sent and returns its number.
    pub(super) fn sent(&self) -> u64 {
        let mut shared = self.lock();
        shared.dimensions[self.dimension].queued += 1;
        shared.sent += 1;
        shared.sent
    }

    pub(super) fn stored(&self) -> u64 {
        self.lock().stored
    }

    pub fn has_left_copies(&self) -> bool {
        self.lock().dimensions[self.dimension].left > 0
    }

    /// Whether entity writes are on their way to the IO thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_writing(&self) -> bool {
        self.lock().dimensions[self.dimension].queued > 0
    }

    pub fn has_player_entities(&self) -> bool {
        !self.lock().players.is_empty()
    }

    pub fn player_entities(&self, owner: u128) -> Vec<u128> {
        self.lock()
            .players
            .iter()
            .filter(|home| home.owner == owner)
            .map(|home| home.entity)
            .collect()
    }

    /// If another queued file already claims a mount this player is
    /// leaving behind, both writes may be waiting for each other.
    pub fn swapping(&self, owner: u128, incoming: &[u128], outgoing: &[u128]) -> bool {
        let shared = self.lock();
        let claimed = |ids: &[u128]| {
            shared
                .players
                .iter()
                .any(|home| home.owner != owner && ids.contains(&home.entity))
        };
        claimed(outgoing) && claimed(incoming)
    }

    /// Called on join and before queuing a save. A dead entity needs no
    /// replacement. An unloaded one still waiting for disk does.
    pub fn player_snapshot(&self, owner: u128, ids: &[u128], gone: &[u128]) -> u64 {
        let mut shared = self.lock();
        shared.sent += 1;
        let pass = shared.sent;
        shared.players.retain(|home| {
            home.owner != owner || (!gone.contains(&home.entity) && !ids.contains(&home.entity))
        });
        shared.players.extend(ids.iter().map(|&entity| PlayerHome {
            owner,
            entity,
            pass,
        }));
        if shared.players.is_empty() {
            shared.players.shrink_to_fit();
        }
        pass
    }

    /// Whether the IO thread has no entity work left, so nothing is lost by
    /// closing the dimension.
    pub fn is_settled(&self) -> bool {
        let Counts {
            queued,
            left,
            unwritten,
        } = &self.lock().dimensions[self.dimension];
        queued + left == 0 && *unwritten == 0
    }

    /// Begins a full save's last step once its writes are sent. Each open
    /// dimension then has to report the number this returns.
    pub fn begin(&self, open: impl Iterator<Item = Dimension>) -> u64 {
        let mut shared = self.lock();
        shared.awaiting = open.fold(0, |bits, dimension| bits | 1 << dimension as u8);
        shared.sent += 1;
        shared.begun = shared.sent;
        shared.begun
    }

    pub(super) fn finished(&self, save: u64) {
        let mut shared = self.lock();
        if save == shared.begun {
            shared.awaiting &= !(1 << self.dimension);
            // One the game let go of before the save can be in a player's
            // file that failed to write.
            if shared.awaiting == 0 && shared.released.values().all(|&pass| pass > save) {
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

    #[cfg(test)]
    pub fn observe_writes(&self, check: impl Fn() + Send + Sync + 'static) {
        self.lock().after_write = Some(Arc::new(check));
    }

    /// Makes this dimension's entity chunks fail to read or write from now on.
    #[cfg(test)]
    pub fn fail(&self, failures: Failures) {
        self.lock().failures[self.dimension] = failures;
    }

    #[cfg(test)]
    pub(super) fn failures(&self) -> Failures {
        self.lock().failures[self.dimension]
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
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn can_replace(&self, owner: u128, ids: &[u128]) -> bool {
        self.players
            .iter()
            .all(|home| home.owner != owner || ids.contains(&home.entity))
    }

    /// Only a newer write elsewhere can retire a player file's copy.
    /// On logout its own saved tree is safe until the next login.
    pub(super) fn stored_entities(&mut self, ids: &[u128], pass: u64, keep: Option<u128>) {
        self.players.retain(|home| {
            Some(home.owner) == keep || home.pass > pass || !ids.contains(&home.entity)
        });
        if self.players.is_empty() {
            self.players.shrink_to_fit();
        }
        self.settle(ids, pass);
    }

    /// These are on disk as of pass `at`. One let go of since then still has
    /// a newer write to come.
    pub(super) fn settle(&mut self, uuids: &[u128], at: u64) {
        if self.released.is_empty() {
            return;
        }
        for uuid in uuids {
            if self.released.get(uuid).is_some_and(|&pass| pass <= at) {
                self.released.remove(uuid);
            }
        }
        if self.released.is_empty() {
            self.released.shrink_to_fit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player's file that fails to write isn't tried again, so nothing else
    /// has the mount they left with.
    #[test]
    fn a_save_is_not_stored_while_an_older_release_is_not() {
        let homes = Homes::new(Dimension::Overworld);
        let save = || {
            let save = homes.begin([Dimension::Overworld].into_iter());
            homes.finished(save);
            homes.stored() == save
        };
        homes.release([1]);
        assert!(!save());
        // An older write of it doesn't count.
        homes.lock().settle(&[1], 0);
        assert!(!save());
        homes.returned(&[1]);
        assert!(save());
    }
}
