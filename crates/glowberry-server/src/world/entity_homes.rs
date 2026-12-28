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
    #[cfg(not(target_arch = "wasm32"))]
    pending_players: usize,
    /// Entities the game has let go of, each with the pass that takes it to
    /// its new home, until its bytes are on disk there.
    released: HashMap<u128, u64>,
    /// Only the last snapshot queued for each player. A logout retires
    /// its own snapshot once written, unless the player has rejoined.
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
    dimensions: smallvec::SmallVec<[Counts; 3]>,
    #[cfg(test)]
    failures: [Failures; 8],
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
    /// Last pass queued here and last one attempted, even on error.
    sent: u64,
    attempted: u64,
    /// Copies left behind by entities that are stored somewhere else next.
    pub left: usize,
    /// Chunks with something they have yet to store after a failure.
    pub unwritten: usize,
}

/// Keeps the game awake until a player write runs or is superseded.
/// A disk error waits for the next save without keeping the server ticking.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PendingPlayer(Arc<Mutex<Shared>>);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PendingPlayer {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending_players -= 1;
    }
}

impl Homes {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn writing_player(&self) -> PendingPlayer {
        self.lock().pending_players += 1;
        PendingPlayer(self.shared.clone())
    }

    pub fn new(dimension: Dimension) -> Self {
        Self {
            dimension: dimension as usize,
            regions: RegionOptions::default(),
            #[cfg(not(target_arch = "wasm32"))]
            failure: tokio::sync::watch::channel(false).0,
            shared: Arc::new(Mutex::new(Shared {
                dimensions: Dimension::registered()
                    .iter()
                    .map(|_| Counts::default())
                    .collect(),
                ..Shared::default()
            })),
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
        shared.sent += 1;
        shared.dimensions[self.dimension].sent = shared.sent;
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
        let shared = self.lock();
        let counts = &shared.dimensions[self.dimension];
        shared.pending_players != 0 || counts.sent != counts.attempted
    }

    pub fn player_entities(&self, owner: u128) -> Vec<u128> {
        self.lock()
            .players
            .iter()
            .filter(|home| home.owner == owner)
            .map(|home| home.entity)
            .collect()
    }

    /// A departing player can take the last live copy of a different
    /// player's old mount. Their files may be written in either order.
    pub fn handover(
        &self,
        owner: u128,
        ids: &[u128],
        may_wait_on_logout: bool,
    ) -> (Vec<u128>, smallvec::SmallVec<[u64; 3]>) {
        let shared = self.lock();
        let trees: Vec<_> = shared
            .players
            .iter()
            .filter_map(|home| {
                let held = home.owner == owner;
                let taken = ids.contains(&home.entity);
                ((held && !taken) || (may_wait_on_logout && !held && taken)).then_some(home.entity)
            })
            .collect();
        // If an unload already queued the tree, the live pools no longer
        // say where it went. Fence the passes in flight at that point.
        let unloaded = trees.iter().any(|id| shared.released.contains_key(id));
        let waits = (0..shared.dimensions.len())
            .map(|i| {
                if unloaded && i != Dimension::Overworld as usize {
                    shared.dimensions[i].sent
                } else {
                    0
                }
            })
            .collect();
        (trees, waits)
    }

    /// Register the exact pass before the file can reach the IO thread.
    pub fn player_snapshot(&self, owner: u128, ids: &[u128], leaving: bool) -> u64 {
        let mut shared = self.lock();
        shared.sent += 1;
        let pass = shared.sent;
        shared.players.retain(|home| home.owner != owner);
        shared.players.extend(ids.iter().map(|&entity| PlayerHome {
            owner,
            entity,
            pass,
        }));
        if shared.players.is_empty() {
            shared.players.shrink_to_fit();
        }
        if leaving {
            shared.released.extend(ids.iter().map(|&id| (id, pass)));
        }
        pass
    }

    /// Whether the IO thread has no entity work left, so nothing is lost by
    /// closing the dimension.
    pub fn is_settled(&self) -> bool {
        let counts = &self.lock().dimensions[self.dimension];
        counts.sent == counts.attempted && counts.left == 0 && counts.unwritten == 0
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
    pub(super) fn report(&self, left: usize, unwritten: usize, ended: Option<u64>) {
        let counts = &mut self.lock().dimensions[self.dimension];
        if let Some(pass) = ended {
            counts.attempted = pass;
        }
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
    pub(super) fn attempted(&self, waits: &[u64]) -> bool {
        self.dimensions
            .iter()
            .zip(waits)
            .all(|(counts, &pass)| counts.attempted >= pass)
    }

    pub(super) fn logged_out(&mut self, owner: u128, pass: u64) {
        self.players
            .retain(|home| home.owner != owner || home.pass != pass);
        if self.players.is_empty() {
            self.players.shrink_to_fit();
        }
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

    /// A failed logout still owns its mount until a retry or rejoin.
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
