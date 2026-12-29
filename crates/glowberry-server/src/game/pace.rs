//! `/tick`: how fast the game thread ticks and whether the world runs when it
//! does. None of it is saved.

use std::time::Duration;

use glowberry_protocol::packets::play;

use super::{AUTOSAVE_SECONDS, Game, Player, TICK, commands};
use crate::host::Instant;

pub(super) const NORMAL: f32 = 20.0;

pub(super) struct Pace {
    /// Ticks per second.
    rate: f32,
    interval: Duration,
    frozen: bool,
    /// Ticks a frozen world still runs. They count down whether or not it is
    /// frozen.
    steps: i32,
    /// A tick function can start a sprint while the last step runs.
    pub(super) stepping: bool,
    sprint: Option<Sprint>,
    /// Nobody is online: see `pause.rs`. Clients never hear of it.
    paused: bool,
    /// The world stands still in this tick.
    still: bool,
}

struct Sprint {
    left: i32,
    /// A stopped clock has to start before the timed ticks begin.
    starting: bool,
    ran: u32,
    began: Instant,
    /// The world was frozen, and will be again.
    refreeze: bool,
}

/// How a sprint went.
pub(super) struct Report {
    pub ticks_per_second: i32,
    pub millis_per_tick: f64,
    pub refreeze: bool,
}

impl Pace {
    pub(super) fn new(frozen: bool) -> Self {
        Self {
            rate: NORMAL,
            interval: TICK,
            frozen,
            steps: 0,
            stepping: false,
            sprint: None,
            paused: false,
            still: false,
        }
    }

    pub(super) fn rate(&self) -> f32 {
        self.rate
    }

    pub(super) fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
        self.interval = Duration::from_secs_f64(1.0 / f64::from(rate));
    }

    /// Between the starts of two ticks.
    pub(super) fn interval(&self) -> Duration {
        if self.sprint.is_some() {
            Duration::ZERO
        } else {
            self.interval
        }
    }

    pub(super) fn frozen(&self) -> bool {
        self.frozen
    }

    pub(super) fn paused(&self) -> bool {
        self.paused
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub(super) fn sprinting(&self) -> bool {
        self.sprint.is_some()
    }

    pub(super) fn is_still(&self) -> bool {
        self.still
    }

    fn sprint_is_over(&self) -> bool {
        self.sprint.as_ref().is_some_and(|sprint| sprint.left == 0)
    }

    /// Starts a tick.
    fn advance(&mut self) {
        if self.paused {
            self.still = true;
            return;
        }
        self.still = self.frozen && self.steps == 0;
        self.stepping = self.frozen && self.steps > 0;
        self.steps = (self.steps - 1).max(0);
        if let Some(sprint) = &mut self.sprint {
            if std::mem::take(&mut sprint.starting) {
                sprint.began = Instant::now();
                return;
            }
            sprint.left -= 1;
            sprint.ran += 1;
        }
    }

    fn state(&self) -> play::TickingState {
        play::TickingState {
            rate: self.rate,
            frozen: self.frozen,
        }
    }

    /// What a client is told when it enters a dimension.
    pub(super) fn send(&self, player: &Player) {
        player.send(&self.state());
        player.send(&play::TickingStep(self.steps));
    }
}

impl Game {
    /// From one autosave to the next, at the speed of the last few ticks in
    /// a sprint.
    pub(super) fn autosave_ticks(&self) -> u64 {
        let rate = if self.pace.sprinting() {
            1000.0 / self.tick_times.recent().mean.max(0.001)
        } else {
            f64::from(self.pace.rate())
        };
        (AUTOSAVE_SECONDS * rate) as u64
    }

    /// The next save was timed at the pace of the last one. At a slower pace
    /// it would come hours late. A faster pace still waits for it.
    fn bring_autosave_closer(&mut self) {
        self.next_autosave = self.next_autosave.min(self.ticks + self.autosave_ticks());
    }

    /// Starts a tick, once a sprint that has run its course has been reported.
    pub(super) fn advance_pace(&mut self) {
        if self.pace.sprint_is_over() {
            commands::tick::sprint_over(self);
        }
        self.pace.advance();
    }

    pub(super) fn set_tick_rate(&mut self, rate: f32) {
        self.pace.set_rate(rate);
        self.bring_autosave_closer();
        self.broadcast(&self.pace.state());
    }

    pub(super) fn set_frozen(&mut self, frozen: bool) {
        self.pace.frozen = frozen;
        self.broadcast(&self.pace.state());
    }

    /// Runs a frozen world for this many ticks.
    pub(super) fn step_ticks(&mut self, ticks: i32) {
        self.pace.steps = ticks;
        self.broadcast(&play::TickingStep(ticks));
    }

    /// Whether there were any steps left.
    pub(super) fn stop_stepping(&mut self) -> bool {
        let stepping = self.pace.steps > 0;
        if stepping {
            self.step_ticks(0);
        }
        stepping
    }

    /// Ticks as fast as it can, frozen or not. Says whether that replaced
    /// another sprint.
    pub(super) fn sprint(&mut self, ticks: i32) -> bool {
        let sprint = Sprint {
            left: ticks,
            starting: self.pace.sprint.as_ref().map_or(
                self.pace.frozen && self.pace.steps == 0 && !self.pace.stepping,
                |previous| previous.starting,
            ),
            ran: 0,
            began: Instant::now(),
            refreeze: self.pace.frozen,
        };
        let replaced = self.pace.sprint.replace(sprint).is_some();
        self.set_frozen(false);
        replaced
    }

    pub(super) fn stop_sprinting(&mut self) -> Option<Report> {
        let sprint = self.pace.sprint.take()?;
        self.bring_autosave_closer();
        let millis = sprint.began.elapsed().as_secs_f64() * 1000.0;
        let millis_per_tick = (millis / f64::from(sprint.ran.max(1))).max(0.001);
        Some(Report {
            ticks_per_second: (1000.0 / millis_per_tick) as i32,
            millis_per_tick,
            refreeze: sprint.refreeze,
        })
    }

    /// Faster than normal, a client could fall behind what it is sent until
    /// it is dropped. The next tick waits for it, for up to a normal tick.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn waits_for_clients(&self, since: Duration) -> bool {
        self.pace.interval() < TICK
            && since < TICK
            && self.all_players().any(|player| !player.out.can_send_bulk())
    }
}
