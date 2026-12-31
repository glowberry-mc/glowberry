//! `pause-when-empty-seconds`: with nobody online the world stands still and,
//! once nothing is left to finish, the game thread sleeps until something
//! arrives. A join, a command, a request or a signal wakes it at once.

use std::time::Duration;

use tracing::info;

use super::{Game, pace};
use crate::host::Instant;

/// How long a command given during a pause can go without being saved, the
/// same as between two autosaves.
const UNSAVED: Duration = Duration::from_secs(super::AUTOSAVE_SECONDS as u64);

#[derive(Default)]
pub(super) struct Pause {
    /// Ticks since anybody was online.
    empty: u32,
    /// The first command since the last save, during a pause.
    unsaved: Option<Instant>,
    /// The next tick has light to settle or chunks to ask for.
    changed: bool,
}

impl Game {
    /// Decides whether the tick about to start stands still. As in vanilla
    /// the wait is counted in ticks, whether or not they are frozen, and a
    /// sprint starts it again.
    pub(super) fn consider_pause(&mut self) {
        if self.pace.sprinting() || self.online() > 0 {
            self.pause.empty = 0;
        } else {
            self.pause.empty = self.pause.empty.saturating_add(1);
        }
        let seconds = self.shared.config.pause_when_empty_seconds.get();
        let limit = u32::try_from(seconds).unwrap_or(0);
        let limit = limit.saturating_mul(pace::NORMAL as u32);
        let paused = limit > 0 && self.pause.empty >= limit;
        let began = paused && !self.pace.paused();
        self.pace.set_paused(paused);
        if !paused {
            self.pause.unsaved = None;
            return;
        }
        if began {
            // The saved aftermath resumes when the End wakes. A forced
            // chunk can keep the dimension open while the arena unloads.
            for world in self.open_worlds() {
                if let Some(fight) = &mut world.fight {
                    fight.held = None;
                    fight.settled = false;
                    fight.ticks = 0;
                    fight.viewers.clear();
                }
            }
            info!("nobody has been online for {seconds} seconds, pausing");
        }
        let unsaved = self.pause.unsaved;
        if (began || unsaved.is_some_and(|since| since.elapsed() >= UNSAVED)) && self.autosave {
            self.next_autosave = self.ticks + self.autosave_ticks();
            self.save();
        }
    }

    /// Someone who isn't playing may have changed the world, or something
    /// begun before the pause did so just now.
    pub(super) fn note_command(&mut self) {
        if self.pace.paused() {
            self.pause.unsaved.get_or_insert_with(Instant::now);
            self.pause.changed = true;
        }
    }

    pub(super) fn saved_in_pause(&mut self) {
        self.pause.unsaved = None;
    }

    /// How long the game thread can sleep if nothing arrives. `None` while
    /// there is anything to do.
    pub(super) fn rest(&mut self) -> Option<Duration> {
        let changed = std::mem::take(&mut self.pause.changed);
        if self.online() > 0 {
            // They joined during the tick, after it was decided to pause.
            self.pause.empty = 0;
            return None;
        }
        if !self.pace.paused() || self.pace.sprinting() || changed || self.is_busy() {
            return None;
        }
        // The last players' chunks go now rather than on the next pass.
        let mut partials = Duration::MAX;
        let here = self.dimension();
        for &dimension in self.levels {
            if self.is_open(dimension) {
                self.enter(dimension);
                self.unload_chunks();
                self.world.release_idle_light();
                if let Some(wake) = self.world.partial_wake() {
                    partials = partials.min(wake);
                }
            }
        }
        self.enter(here);
        self.close_dimensions_empty_for(0);
        if partials.is_zero() || self.is_busy() {
            return None;
        }
        let save = self.pause.unsaved.filter(|_| self.autosave);
        let save = save.map(|since| UNSAVED.saturating_sub(since.elapsed()));
        let wake = save
            .into_iter()
            .chain(super::commands::remote::wanted_report(self));
        Some(wake.min().unwrap_or(Duration::MAX).min(partials))
    }

    /// Whether something was started that only ticks can finish. Each of
    /// these ends by itself, even in a world that stands still.
    fn is_busy(&self) -> bool {
        #[cfg(feature = "plugins")]
        if self.plugin_reload.is_some() {
            return true;
        }
        let parked = self.parked.iter().map(|parked| parked.views_changed);
        let views_changed = parked.chain([self.views_changed]).any(|changed| changed);
        !self.joining.is_empty()
            || !self.later.is_empty()
            || self.game_tests.is_some()
            || self.reloads.is_some()
            || self.profiles.is_busy()
            || self.diagnostics.running_perf()
            || self.saving && self.notices.are_heard()
            || self.is_saving()
            || views_changed
            || self.trade_draws.iter().any(|d| self.is_open(d.dimension))
            || self.entity_worlds().any(|(world, entities)| {
                world.waiting_chunks() > 0
                    || world.forced.is_stale()
                    || world.awaits_chest_maps()
                    // A dimension only closes once these are through.
                    || world.homes().is_writing()
                    || !entities.portal_exits.is_empty()
            })
    }
}
