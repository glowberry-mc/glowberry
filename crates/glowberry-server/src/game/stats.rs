//! Tick times for the status line, and the player list footer
//! `GLOWBERRY_TAB_STATS` turns on: tick time, chunk generation and memory,
//! refreshed once a second. Worldgen runs off the game thread, so a slow
//! generator shows up as chunks waiting rather than as TPS.

use std::{collections::HashMap, time::Duration};

use glowberry_protocol::{
    Text, encode,
    packets::{
        block::BlockPos,
        play::{DebugEvent, DebugHive, DebugSubscriptions, HiveValue, TickSample},
    },
};

use super::{ConnId, Game, Player};
use crate::{
    block_entity::BlockEntityData,
    host::Instant,
    world::{World, chunk::ChunkPos},
};

struct Subscription {
    conn: ConnId,
    request: DebugSubscriptions,
    // Never send events that were queued before the subscription.
    skip: usize,
    hives: HashMap<BlockPos, HiveValue>,
}

impl Subscription {
    fn send_hives(&mut self, player: &Player, world: &World) {
        // Forget unloaded chunks silently. Only advance the cache when the
        // packet fits, so the next tick retries any outstanding changes.
        let mut budget = 512;
        self.hives.retain(|&pos, _| {
            if !player.chunks.sent.contains(&ChunkPos::of_block(pos)) {
                return false;
            }
            if !matches!(
                world.block_entity(pos).map(|be| &be.data),
                Some(BlockEntityData::Hive(_))
            ) && budget > 0
                && player.out.can_send_bulk()
            {
                player.send_bytes(encode(&DebugHive(pos, None)));
                budget -= 1;
                return false;
            }
            true
        });
        for &chunk in &player.chunks.sent {
            let Some(loaded) = world.loaded(chunk) else {
                continue;
            };
            for entry in loaded.block_entities() {
                let BlockEntityData::Hive(hive) = &entry.data else {
                    continue;
                };
                let pos = entry.pos.world_pos(chunk);
                let state = world.block(pos);
                let Some(honey) = state.get(glowberry_data::property::HONEY_LEVEL) else {
                    continue;
                };
                let value = HiveValue {
                    block: state.block().0,
                    occupants: hive.occupants().len(),
                    honey,
                    smoked: crate::block::hive::smoke_from(pos, |at| world.block(at)),
                };
                if self.hives.get(&pos) != Some(&value) {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    player.send_bytes(encode(&DebugHive(pos, Some(value))));
                    self.hives.insert(pos, value);
                    budget -= 1;
                }
            }
        }
    }
}

pub(super) struct Chart {
    viewers: Vec<Subscription>,
    last: Instant,
}

impl Game {
    pub(super) fn subscribe_chart(&mut self, index: usize, request: DebugSubscriptions) {
        let player = &self.players[index];
        let conn = player.conn;
        if request == DebugSubscriptions::default()
            || !self.shared.admin.read().unwrap().is_operator(player.uuid)
        {
            self.unsubscribe_chart(conn);
            return;
        }
        let chart = self.tick_chart.get_or_insert_with(|| {
            Box::new(Chart {
                viewers: Vec::new(),
                last: Instant::now(),
            })
        });
        let skip = self
            .world
            .debug_events
            .as_ref()
            .map_or(0, |q| q.pending.len());
        if let Some(viewer) = chart.viewers.iter_mut().find(|v| v.conn == conn) {
            if !request.hives {
                viewer.hives = HashMap::new();
            }
            viewer.request = request;
            viewer.skip = skip;
        } else {
            chart.viewers.push(Subscription {
                conn,
                request,
                skip,
                hives: HashMap::new(),
            });
        }
        self.refresh_debug_events();
    }

    // The client keeps its value overlays across respawn, but discards
    // everything it knew about the previous dimension.
    pub(super) fn reset_debug_view(&mut self, conn: ConnId) {
        let Some(chart) = &mut self.tick_chart else {
            return;
        };
        let Some(viewer) = chart.viewers.iter_mut().find(|v| v.conn == conn) else {
            return;
        };
        viewer.request.neighbours = false;
        viewer.request.events = false;
        viewer.request.tick_chart = false;
        if viewer.request == DebugSubscriptions::default() {
            self.unsubscribe_chart(conn);
        } else {
            viewer.hives = HashMap::new();
            self.refresh_debug_events();
        }
    }

    pub(super) fn unsubscribe_chart(&mut self, conn: ConnId) {
        let Some(chart) = &mut self.tick_chart else {
            return;
        };
        let Some(index) = chart.viewers.iter().position(|v| v.conn == conn) else {
            return;
        };
        chart.viewers.swap_remove(index);
        if chart.viewers.is_empty() {
            self.tick_chart = None;
        }
        self.refresh_debug_events();
    }

    fn refresh_debug_events(&mut self) {
        let worlds = std::iter::once((&mut self.world, &self.players))
            .chain(self.parked.iter_mut().map(|p| (&mut p.world, &p.players)));
        for (world, players) in worlds {
            let mut wanted = DebugSubscriptions::default();
            if let Some(chart) = &self.tick_chart {
                for viewer in &chart.viewers {
                    if players.iter().any(|player| player.conn == viewer.conn) {
                        wanted.neighbours |= viewer.request.neighbours;
                        wanted.events |= viewer.request.events;
                    }
                }
            }
            if wanted.neighbours || wanted.events {
                world
                    .debug_events
                    .get_or_insert_with(Default::default)
                    .subscriptions = wanted;
            } else {
                world.debug_events = None;
            }
        }
    }

    pub(super) fn send_debug_events(&mut self) {
        let Some(chart) = &mut self.tick_chart else {
            return;
        };
        for viewer in &mut chart.viewers {
            if viewer.request.hives
                && let Some(player) = self.players.iter().find(|p| p.conn == viewer.conn)
                && self.shared.admin.read().unwrap().is_operator(player.uuid)
            {
                viewer.send_hives(player, &self.world);
            }
        }
        if let Some(queue) = &mut self.world.debug_events
            && !queue.pending.is_empty()
        {
            let admin = self.shared.admin.read().unwrap();
            for (index, event) in queue.pending.drain(..).enumerate() {
                let chunk = match event {
                    DebugEvent::Neighbour(pos) => crate::world::chunk::ChunkPos::of_block(pos),
                    DebugEvent::Game(_, [x, _, z]) => {
                        crate::world::chunk::ChunkPos::containing(x, z)
                    }
                };
                let mut packet = None;
                for viewer in &chart.viewers {
                    if index >= viewer.skip
                        && viewer.request.accepts(event)
                        && let Some(player) = self.players.iter().find(|p| p.conn == viewer.conn)
                        && player.chunks.sent.contains(&chunk)
                        && admin.is_operator(player.uuid)
                        && player.out.can_send_bulk()
                    {
                        player.send_bytes(packet.get_or_insert_with(|| encode(&event)).clone());
                    }
                }
            }
            for viewer in &mut chart.viewers {
                if viewer.skip != 0 && self.players.iter().any(|p| p.conn == viewer.conn) {
                    viewer.skip = 0;
                }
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
        let mut sample = None;
        let times =
            TickSample([total, tick, tasks, total - tick - tasks].map(|d| d.as_nanos() as u64));
        let admin = self.shared.admin.read().unwrap();
        let before = chart.viewers.len();
        chart.viewers.retain(|viewer| {
            let Some(player) = self.all_players().find(|p| p.conn == viewer.conn) else {
                return false;
            };
            if !admin.is_operator(player.uuid) {
                return false;
            }
            if viewer.request.tick_chart {
                player.send_bytes(sample.get_or_insert_with(|| encode(&times)).clone());
            }
            true
        });
        let changed = before != chart.viewers.len();
        if !chart.viewers.is_empty() {
            self.tick_chart = Some(chart);
        }
        if changed {
            drop(admin);
            self.refresh_debug_events();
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
