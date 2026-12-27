//! Tick times for the status line, and the player list footer
//! `GLOWBERRY_TAB_STATS` turns on: tick time, chunk generation and memory,
//! refreshed once a second. Worldgen runs off the game thread, so a slow
//! generator shows up as chunks waiting rather than as TPS.

use std::time::Duration;

use glowberry_protocol::{Text, encode, packets::play::TickSample};

use super::{ConnId, Game};
use crate::{host::Instant, world::World};

pub(super) struct Chart {
    viewers: Vec<ConnId>,
    last: Instant,
}

impl Game {
    pub(super) fn subscribe_chart(&mut self, index: usize, enabled: bool) {
        let player = &self.players[index];
        if enabled && self.shared.admin.read().unwrap().is_operator(player.uuid) {
            let chart = self.tick_chart.get_or_insert_with(|| {
                Box::new(Chart {
                    viewers: Vec::new(),
                    last: Instant::now(),
                })
            });
            if !chart.viewers.contains(&player.conn) {
                chart.viewers.push(player.conn);
            }
        } else if let Some(chart) = &mut self.tick_chart {
            chart.viewers.retain(|&conn| conn != player.conn);
            if chart.viewers.is_empty() {
                self.tick_chart = None;
            }
        }
    }

    pub(super) fn send_chart(&mut self, tick: Duration, tasks: Duration) {
        let Some(mut chart) = self.tick_chart.take() else {
            return;
        };
        let now = Instant::now();
        let total = (now - chart.last).max(tick + tasks);
        chart.last = now;
        let sample = encode(&TickSample(
            [total, tick, tasks, total - tick - tasks].map(|d| d.as_nanos() as u64),
        ));
        let admin = self.shared.admin.read().unwrap();
        chart.viewers.retain(|&conn| {
            let Some(player) = self.all_players().find(|p| p.conn == conn) else {
                return false;
            };
            if !admin.is_operator(player.uuid) {
                return false;
            }
            player.send_bytes(sample.clone());
            true
        });
        if !chart.viewers.is_empty() {
            self.tick_chart = Some(chart);
        }
    }
}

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
    pub(super) fn record(&mut self, took: Duration, world: &World, most: f64) -> Option<Text> {
        self.ticks += 1;
        self.busy += took;
        self.worst = self.worst.max(took);
        let elapsed = self.since.elapsed();
        if elapsed < Duration::from_secs(1) {
            return None;
        }
        let seconds = elapsed.as_secs_f64();
        let tps = (f64::from(self.ticks) / seconds).min(most);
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

/// How many ticks the status line looks back over: a minute of them.
const WINDOW: usize = 20 * 60;

/// The game thread's work in each of the last [`WINDOW`] ticks, packets
/// handled since the tick before included. One 4.8 KiB ring, written once a
/// tick and only sorted when the status line is printed.
pub(super) struct TickTimes {
    micros: Box<[u32; WINDOW]>,
    recorded: usize,
}

/// Milliseconds per tick over the window, to the microsecond.
#[derive(Default, Debug, PartialEq)]
pub(super) struct TickSummary {
    pub mean: f64,
    pub p95: f64,
    pub worst: f64,
}

/// The last [`SAMPLE`] ticks for `/tick query`, in milliseconds.
#[derive(Default)]
pub(super) struct RecentTicks {
    pub mean: f64,
    /// The 50th, 95th and 99th.
    pub percentiles: [f64; 3],
}

pub(super) const SAMPLE: usize = 100;

impl TickTimes {
    pub(super) fn new() -> Self {
        Self {
            micros: Box::new([0; WINDOW]),
            recorded: 0,
        }
    }

    pub(super) fn record(&mut self, took: Duration) {
        self.micros[self.recorded % WINDOW] = took.as_micros().try_into().unwrap_or(u32::MAX);
        self.recorded += 1;
    }

    pub(super) fn recent(&self) -> RecentTicks {
        let mut sorted: Vec<_> = (0..self.recorded.min(SAMPLE))
            .map(|back| self.micros[(self.recorded - 1 - back) % WINDOW])
            .collect();
        sorted.sort_unstable();
        if sorted.is_empty() {
            return RecentTicks::default();
        }
        let ms = |micros: u32| f64::from(micros) / 1000.0;
        let total: f64 = sorted.iter().map(|&micros| ms(micros)).sum();
        RecentTicks {
            mean: total / sorted.len() as f64,
            percentiles: [50, 95, 99]
                .map(|percent| ms(sorted[(sorted.len() * percent).div_ceil(100) - 1])),
        }
    }

    pub(super) fn summary(&self) -> TickSummary {
        let mut sorted = self.micros[..self.recorded.min(WINDOW)].to_vec();
        sorted.sort_unstable();
        let Some(&worst) = sorted.last() else {
            return TickSummary::default();
        };
        let total: u64 = sorted.iter().map(|&micros| u64::from(micros)).sum();
        let p95 = sorted[(sorted.len() * 95).div_ceil(100) - 1];
        let ms = |micros: f64| micros.round() / 1000.0;
        TickSummary {
            mean: ms(total as f64 / sorted.len() as f64),
            p95: ms(f64::from(p95)),
            worst: ms(f64::from(worst)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_covers_only_the_last_window() {
        let mut times = TickTimes::new();
        assert_eq!(times.summary(), TickSummary::default());
        // An old slow tick falls out once a full window of newer ones is in.
        times.record(Duration::from_millis(900));
        for tick in 1..=WINDOW as u64 {
            times.record(Duration::from_micros(tick * 10));
        }
        let expected = TickSummary {
            mean: 6.005,
            p95: 11.4,
            worst: 12.0,
        };
        assert_eq!(times.summary(), expected);
    }
}
