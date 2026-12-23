//! `/stopwatch`'s timers. The level owns them and saves what each one reads,
//! so the time the server is down doesn't count.

use std::{collections::BTreeMap, time::Duration};

use glowberry_nbt::{Compound, Tag};

use super::World;
use crate::host::Instant;

pub(super) const FILE: &str = "data/minecraft/stopwatches.dat";

struct Stopwatch {
    /// What it read at `since`.
    saved: Duration,
    since: Instant,
}

impl Stopwatch {
    fn starting(saved: Duration) -> Self {
        Self {
            saved,
            since: Instant::now(),
        }
    }

    fn millis(&self) -> i64 {
        (self.saved + self.since.elapsed()).as_millis() as i64
    }
}

/// Nothing limits how many there are, as in vanilla.
#[derive(Default)]
pub(crate) struct Stopwatches {
    running: BTreeMap<Box<str>, Stopwatch>,
    /// One was removed since the last save, which might leave none to save.
    removed: bool,
    /// The file couldn't be read, so it is left for repair.
    keep_file: bool,
}

impl Stopwatches {
    pub(super) fn load(data: Result<Option<Compound>, impl std::fmt::Display>) -> Self {
        let data = match data {
            Ok(data) => data,
            Err(error) => {
                tracing::warn!(%error, "cannot read stopwatches.dat, keeping new stopwatches in memory");
                return Self {
                    keep_file: true,
                    ..Self::default()
                };
            }
        };
        let saved = data.as_ref().and_then(|data| data.compound("stopwatches"));
        let running = saved
            .into_iter()
            .flat_map(|saved| saved.iter())
            .filter_map(|(id, elapsed)| {
                let elapsed = Duration::from_millis(elapsed.as_long()?.max(0) as u64);
                Some((id.into(), Stopwatch::starting(elapsed)))
            })
            .collect();
        Self {
            running,
            ..Self::default()
        }
    }

    /// The file's contents, unless there is nothing to write.
    pub(super) fn unsaved(&mut self) -> Option<Compound> {
        let removed = std::mem::take(&mut self.removed);
        if self.keep_file || (self.running.is_empty() && !removed) {
            return None;
        }
        let mut stopwatches = Compound::new();
        for (id, stopwatch) in &self.running {
            stopwatches.insert(&**id, Tag::Long(stopwatch.millis()));
        }
        Some(Compound::new().with("stopwatches", stopwatches))
    }

    /// In order.
    pub(crate) fn ids(&self) -> impl Iterator<Item = &str> {
        self.running.keys().map(|id| &**id)
    }

    /// Milliseconds.
    pub(crate) fn elapsed(&self, id: &str) -> Option<i64> {
        self.running.get(id).map(Stopwatch::millis)
    }

    pub(crate) fn create(&mut self, id: &str) -> bool {
        let free = !self.running.contains_key(id);
        if free {
            self.running
                .insert(id.into(), Stopwatch::starting(Duration::ZERO));
        }
        free
    }

    pub(crate) fn restart(&mut self, id: &str) -> bool {
        self.running
            .get_mut(id)
            .map(|stopwatch| *stopwatch = Stopwatch::starting(Duration::ZERO))
            .is_some()
    }

    #[cfg(test)]
    pub(crate) fn wind(&mut self, id: &str, seconds: f64) {
        let stopwatch = self.running.get_mut(id).unwrap();
        *stopwatch = Stopwatch::starting(Duration::from_secs_f64(seconds));
    }

    pub(crate) fn remove(&mut self, id: &str) -> bool {
        let removed = self.running.remove(id).is_some();
        self.removed |= removed;
        removed
    }
}

impl World {
    pub(crate) fn stopwatches(&self) -> &Stopwatches {
        &self.state().stopwatches
    }

    pub(crate) fn stopwatches_mut(&mut self) -> &mut Stopwatches {
        &mut self.state_mut().stopwatches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reload(stopwatches: &mut Stopwatches) -> Stopwatches {
        Stopwatches::load(Ok::<_, &str>(stopwatches.unsaved()))
    }

    #[test]
    fn a_saved_stopwatch_carries_on() {
        let mut stopwatches = Stopwatches::default();
        assert!(stopwatches.unsaved().is_none());
        assert!(stopwatches.create("a:b"));
        assert!(!stopwatches.create("a:b"));
        stopwatches.wind("a:b", 90.0);
        assert!(reload(&mut stopwatches).elapsed("a:b").unwrap() >= 90_000);
        // The last one to go still has to leave the file.
        assert!(stopwatches.remove("a:b"));
        assert_eq!(reload(&mut stopwatches).ids().count(), 0);
        assert!(stopwatches.unsaved().is_none());
    }
}
