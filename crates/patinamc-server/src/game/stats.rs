//! The player list footer `PATINAMC_TAB_STATS` turns on: tick time, chunk
//! generation and memory, refreshed once a second. Worldgen runs off the game
//! thread, so a slow generator shows up as chunks waiting rather than as TPS.

use std::time::{Duration, Instant};

use patinamc_protocol::Text;

use crate::world::World;

pub(super) struct TabStats {
    since: Instant,
    ticks: u32,
    busy: Duration,
    worst: Duration,
    arrived: u64,
}

impl TabStats {
    pub(super) fn new(world: &World) -> Self {
        Self {
            since: Instant::now(),
            ticks: 0,
            busy: Duration::ZERO,
            worst: Duration::ZERO,
            arrived: world.arrived_chunks(),
        }
    }

    /// Records one tick's work. Once a second, returns the footer to show.
    pub(super) fn record(&mut self, took: Duration, world: &World) -> Option<Text> {
        self.ticks += 1;
        self.busy += took;
        self.worst = self.worst.max(took);
        let elapsed = self.since.elapsed();
        if elapsed < Duration::from_secs(1) {
            return None;
        }
        let seconds = elapsed.as_secs_f64();
        let tps = (f64::from(self.ticks) / seconds).min(20.0);
        let mspt = self.busy.as_secs_f64() * 1000.0 / f64::from(self.ticks);
        let worst = self.worst.as_secs_f64() * 1000.0;
        let arrived = world.arrived_chunks();
        let per_second = (arrived - self.arrived) as f64 / seconds;
        let rss = crate::rss_bytes().map_or("?".into(), |b| (b / (1024 * 1024)).to_string());
        let footer = format!(
            "TPS {tps:.1}  MSPT {mspt:.1} (max {worst:.1})\n\
             Chunks {} loaded, {} waiting, {per_second:.0}/s\n\
             RAM {rss} MiB",
            world.loaded_chunks(),
            world.waiting_chunks(),
        );
        *self = Self {
            arrived,
            ..Self::new(world)
        };
        Some(Text::plain(footer).color("gray"))
    }
}
