//! Occupants share one time origin. Their saved counters only change when
//! the list changes or we write a snapshot, even if the entrance is blocked.

use glowberry_nbt::{Compound, Tag};

#[derive(Clone, Debug)]
pub struct Hive {
    pub data: Compound,
    clock: Option<Clock>,
}

#[derive(Clone, Copy, Debug)]
struct Clock {
    since: i64,
    ready_at: i64,
}

impl Hive {
    pub fn new(data: Compound) -> Self {
        Self { data, clock: None }
    }

    pub fn occupants(&self) -> &[Tag] {
        self.data.list("bees").unwrap_or_default()
    }

    /// The strict minimum is tested before counting the current tick.
    pub fn remaining(occupant: &Tag) -> Option<i64> {
        let entry = occupant.as_compound()?;
        let minimum = entry.int("min_ticks_in_hive").unwrap_or(600);
        let spent = entry.int("ticks_in_hive").unwrap_or(0);
        Some(i64::from(minimum) - i64::from(spent) + 1)
    }

    pub fn activate(&mut self, now: i64) {
        self.clock = self
            .occupants()
            .iter()
            .filter_map(Self::remaining)
            .min()
            .map(|delay| Clock {
                since: now,
                ready_at: now.saturating_add(delay),
            });
    }

    pub fn ready_at(&self) -> Option<i64> {
        self.clock.map(|clock| clock.ready_at)
    }

    pub fn freeze(&mut self, now: i64) {
        let Some(clock) = self.clock.take() else {
            return;
        };
        let elapsed = now
            .saturating_sub(clock.since)
            .clamp(0, i64::from(i32::MAX)) as i32;
        if elapsed != 0
            && let Some(Tag::List(list)) = self.data.get_mut("bees")
        {
            for entry in list.iter_mut().filter_map(Tag::as_compound_mut) {
                let spent = entry.int("ticks_in_hive").unwrap_or(0);
                entry.insert("ticks_in_hive", spent.saturating_add(elapsed));
            }
        }
    }

    pub fn snapshot(&self, now: i64) -> Compound {
        let mut copy = self.clone();
        copy.freeze(now);
        copy.data
    }
}
