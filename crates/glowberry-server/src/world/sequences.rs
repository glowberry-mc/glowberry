//! Named draws belong to the whole save, including when the customer
//! trades in a different dimension. Keep unrelated sequences intact.

use glowberry_nbt::{Compound, Tag};
use glowberry_terrain::random::Xoroshiro;

use super::World;

pub(super) const FILE: &str = "data/minecraft/random_sequences.dat";

/// A bad file must not prevent login or be overwritten by the next save.
pub(super) fn load(data: Result<Option<Compound>, impl std::fmt::Display>) -> (Compound, bool) {
    match data {
        Ok(data) => (data.unwrap_or_default(), true),
        Err(error) => {
            tracing::warn!(%error, "cannot read random_sequences.dat, using temporary sequences");
            (Compound::new(), false)
        }
    }
}

/// What a sequence starts from.
#[derive(Clone, Copy)]
pub(crate) struct Start {
    pub salt: i32,
    pub world_seed: bool,
    pub sequence_id: bool,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            salt: 0,
            world_seed: true,
            sequence_id: true,
        }
    }
}

impl Start {
    /// What the file has new sequences start from.
    fn of(data: &Compound) -> Self {
        Self {
            salt: data.int("salt").unwrap_or_default(),
            world_seed: data.bool("include_world_seed") != Some(false),
            sequence_id: data.bool("include_sequence_id") != Some(false),
        }
    }
}

impl World {
    pub(crate) fn sequence(&self, id: &str) -> Xoroshiro {
        let data = &self.state().sequences;
        if let Some(&[lo, hi]) = data
            .compound("sequences")
            .and_then(|entries| entries.compound(id))
            .and_then(|entry| entry.long_array("source"))
        {
            return Xoroshiro::from_state(lo, hi);
        }
        self.starting(id, Start::of(data))
    }

    /// A copy for a draw that may take many ticks. Hand it back with
    /// [`Self::store_held_sequence`]. Only one draw may hold a sequence.
    pub(crate) fn hold_sequence(&mut self, id: &'static str) -> Xoroshiro {
        let held = &mut self.state_mut().held_sequences;
        // A draw that was given up never handed its copy back.
        if !held.contains(&id) {
            held.push(id);
        }
        self.sequence(id)
    }

    /// Stores a held copy, unless a reset or another draw came first. What
    /// they left stands.
    pub(crate) fn store_held_sequence(&mut self, id: &'static str, rng: Xoroshiro) {
        if self.state().held_sequences.contains(&id) {
            self.store_sequence(id, rng);
        }
    }

    /// Sequences start alike for the same world seed, unless `start` says to
    /// leave it out.
    fn starting(&self, id: &str, start: Start) -> Xoroshiro {
        let seed = if start.world_seed { self.seed() } else { 0 };
        let name = start.sequence_id.then_some(id);
        Xoroshiro::named(seed ^ i64::from(start.salt), name)
    }

    /// In no useful order.
    pub(crate) fn sequences(&self) -> impl Iterator<Item = &str> {
        let sequences = self.state().sequences.compound("sequences");
        sequences
            .into_iter()
            .flat_map(|entries| entries.iter())
            .map(|(id, _)| id)
    }

    /// Starts one sequence over, as new ones start unless told otherwise.
    pub(crate) fn reset_sequence(&mut self, id: &str, start: Option<Start>) {
        let start = start.unwrap_or_else(|| Start::of(&self.state().sequences));
        self.store_sequence(id, self.starting(id, start));
    }

    /// Forgets every sequence, and starts them and new ones as told from now
    /// on. Says how many there were.
    pub(crate) fn reset_sequences(&mut self, start: Start) -> usize {
        let count = self.sequences().count();
        let state = self.state_mut();
        state.held_sequences.clear();
        let data = &mut state.sequences;
        data.insert("salt", start.salt);
        for (key, include) in [
            ("include_world_seed", start.world_seed),
            ("include_sequence_id", start.sequence_id),
        ] {
            data.remove(key);
            if !include {
                data.insert(key, false);
            }
        }
        data.insert("sequences", Compound::new());
        state.sequences_changed = true;
        count
    }

    #[cfg(test)]
    pub(crate) fn clear_sequences(&mut self) {
        self.state_mut().sequences.remove("sequences");
    }

    pub(crate) fn store_sequence(&mut self, id: &str, rng: Xoroshiro) {
        let state = self.state_mut();
        state.held_sequences.retain(|held| *held != id);
        let data = &mut state.sequences;
        if data.compound("sequences").is_none() {
            if data.int("salt").is_none() {
                data.insert("salt", 0);
            }
            data.insert("sequences", Compound::new());
        }
        let entries = data.compound_mut("sequences").unwrap();
        entries.insert(
            id,
            Compound::new().with("source", Tag::long_array(rng.state())),
        );
        state.sequences_changed = true;
    }
}
