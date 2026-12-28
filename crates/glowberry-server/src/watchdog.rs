//! `max-tick-time`: ends the server when a tick never does, so that whatever
//! started it can start it again. One thread, asleep nearly all the time.
//! With the setting off there is none.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};

use tracing::error;

/// The game thread sleeps and so does the watchdog.
const RESTING: u64 = 0;

/// The game thread's side.
pub(crate) struct Watched {
    /// Odd while the game thread works, even between two pieces of work.
    turn: Arc<AtomicU64>,
    count: u64,
    watchdog: Thread,
}

impl Watched {
    #[cfg(test)]
    pub(crate) fn probe() -> (Self, impl Fn() -> bool) {
        let turn = Arc::new(AtomicU64::new(2));
        let watched = Self {
            turn: turn.clone(),
            count: 2,
            watchdog: thread::current(),
        };
        (watched, move || turn.load(Relaxed) == RESTING)
    }

    pub fn new(limit: Duration) -> Self {
        let turn = Arc::new(AtomicU64::new(2));
        let watched = turn.clone();
        let thread = thread::Builder::new()
            .name("watchdog".into())
            .spawn(move || {
                let mut dog = Watchdog {
                    limit,
                    turn: watched,
                    sleep: |time| {
                        let began = Instant::now();
                        thread::sleep(time);
                        began.elapsed()
                    },
                };
                loop {
                    if dog.turn.load(Relaxed) == RESTING {
                        thread::park();
                    } else if let Some(took) = dog.look() {
                        bite(took, limit);
                    }
                }
            })
            .expect("starting the watchdog");
        Self {
            turn,
            count: 2,
            watchdog: thread.thread().clone(),
        }
    }

    pub fn on_duty(&self) -> bool {
        self.turn.load(Relaxed) & 1 != 0
    }

    /// The game thread starts on something that has to end.
    pub fn begin(&mut self) {
        let rested = self.turn.load(Relaxed) == RESTING;
        self.count = (self.count + 1) | 1;
        self.turn.store(self.count, Relaxed);
        if rested {
            self.watchdog.unpark();
        }
    }

    /// It is done, or about to wait for as long as it takes.
    pub fn end(&mut self) {
        self.count = (self.count | 1) + 1;
        self.turn.store(self.count, Relaxed);
    }

    /// Nothing more until the next `begin`, however long that is.
    pub fn rest(&mut self) {
        self.turn.store(RESTING, Relaxed);
    }
}

struct Watchdog<S> {
    limit: Duration,
    turn: Arc<AtomicU64>,
    /// Sleeps for about this long and says how long it really was.
    sleep: S,
}

impl<S: FnMut(Duration) -> Duration> Watchdog<S> {
    /// Sleeps for a while, then follows any work it finds under way to its
    /// end. Returns how long that has taken once it is over the limit.
    ///
    /// Only time this thread was awake to see counts, in slices no longer
    /// than asked for. A debugger, a stopped process or a machine that slept
    /// holds both threads up, so none of them looks like a long tick.
    fn look(&mut self) -> Option<Duration> {
        (self.sleep)(self.limit.max(Duration::from_millis(50)));
        let turn = self.turn.load(Relaxed);
        if turn.is_multiple_of(2) {
            return None;
        }
        let slice = self.limit / 10;
        let slice = slice.clamp(Duration::from_millis(1), Duration::from_secs(1));
        let mut seen = Duration::ZERO;
        while seen <= self.limit {
            seen += (self.sleep)(slice).min(slice);
            if self.turn.load(Relaxed) != turn {
                return None;
            }
        }
        Some(seen)
    }
}

/// Reports the tick and ends the process, which leaves the world on disk as
/// a kill would. Nothing is saved: the tick may be halfway through a change.
fn bite(took: Duration, limit: Duration) -> ! {
    error!(
        "a tick has taken over {:.2} seconds (max-tick-time is {:.2})",
        took.as_secs_f64(),
        limit.as_secs_f64()
    );
    match report(took) {
        Ok(path) => error!("the server has stopped responding and will exit: see {path}"),
        Err(error) => {
            error!("the server has stopped responding and will exit, with no report: {error}");
        }
    }
    std::process::exit(1);
}

/// Writes what can be known from outside the game thread, in vanilla's place.
fn report(took: Duration) -> std::io::Result<String> {
    use std::fmt::Write;
    use time::macros::format_description;
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let stamp = now
        .format(format_description!(
            "[year]-[month]-[day]_[hour].[minute].[second]"
        ))
        .map_err(std::io::Error::other)?;
    let mut text = format!(
        "Glowberry crash report\n\nTime: {stamp}\nA tick has taken over {:.2} seconds.\n\
         Minecraft: {}\nGlowberry: {}\nMemory: {} MiB\n\nThreads (name, state, waiting in):\n",
        took.as_secs_f64(),
        glowberry_data::VERSION_NAME,
        env!("CARGO_PKG_VERSION"),
        crate::rss_bytes().unwrap_or(0) / (1024 * 1024),
    );
    for task in std::fs::read_dir("/proc/self/task").into_iter().flatten() {
        let task = task?.path();
        let read = |file| std::fs::read_to_string(task.join(file)).unwrap_or_default();
        let stat = read("stat");
        let state = stat.rsplit(") ").next().and_then(|rest| rest.get(..1));
        let _ = writeln!(
            text,
            "{} {} {}",
            read("comm").trim(),
            state.unwrap_or("?"),
            read("wchan").trim()
        );
    }
    std::fs::create_dir_all("crash-reports")?;
    let path = format!("crash-reports/crash-{stamp}-server.txt");
    std::fs::write(&path, text)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(60);

    /// Looks once at a game thread in this turn. `after` is told how long
    /// the watchdog has slept in all and moves the turn on.
    fn look(turn: u64, mut after: impl FnMut(Duration) -> (u64, Duration)) -> Option<Duration> {
        let shared = Arc::new(AtomicU64::new(turn));
        let turns = shared.clone();
        let mut slept = Duration::ZERO;
        let mut dog = Watchdog {
            limit: LIMIT,
            turn: shared,
            sleep: |time| {
                slept += time;
                let (turn, extra) = after(slept);
                turns.store(turn, Relaxed);
                time + extra
            },
        };
        dog.look()
    }

    #[test]
    fn only_a_tick_that_never_ends_is_over_the_limit() {
        let none = Duration::ZERO;
        assert!(look(3, |_| (3, none)).is_some_and(|took| took > LIMIT));
        // Between ticks, and in a new one every time it looks.
        assert_eq!(look(4, |_| (4, none)), None);
        assert_eq!(look(3, |slept| (slept.as_secs() * 2 + 1, none)), None);
        // Fifty seconds into the tick it found.
        let ends = LIMIT + Duration::from_secs(50);
        let slow = |slept| (if slept < ends { 3 } else { 4 }, none);
        assert_eq!(look(3, slow), None);
    }

    #[test]
    fn time_the_whole_process_stood_still_does_not_count() {
        // Stopped for an hour ten seconds into the tick, which then ends.
        let hour = Duration::from_secs(3600);
        let stop = LIMIT + Duration::from_secs(10);
        let stopped = |slept| {
            let extra = if slept == stop { hour } else { Duration::ZERO };
            (if slept <= stop { 3 } else { 4 }, extra)
        };
        assert_eq!(look(3, stopped), None);
    }
}
