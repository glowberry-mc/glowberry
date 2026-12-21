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
        let salt = i64::from(data.int("salt").unwrap_or_default());
        let seed = if data.bool("include_world_seed") == Some(false) {
            0
        } else {
            self.seed()
        };
        let name = (data.bool("include_sequence_id") != Some(false)).then_some(id);
        Xoroshiro::named(seed ^ salt, name)
    }

    #[cfg(test)]
    pub(crate) fn clear_sequences(&mut self) {
        self.state_mut().sequences.remove("sequences");
    }

    pub(crate) fn store_sequence(&mut self, id: &str, rng: Xoroshiro) {
        let state = self.state_mut();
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
