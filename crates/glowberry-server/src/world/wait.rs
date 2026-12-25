//! How a test waits: for work to finish, never for time to pass.
//!
//! A world opened with `Config::inline_io` does its IO and generation as it
//! ticks, so what a loop is waiting for either gets nearer or never comes.
//! Threads, processes and sockets finish in their own time, and a wait for
//! those only gives up on a hang.

use std::time::{Duration, Instant};

use super::{World, io::work_done};

/// Far more than anything takes on a machine that is still getting on with it.
pub(crate) const HANG: Duration = Duration::from_secs(300);

/// Ticks a world may go without any IO or generation while its game still
/// has something to count down, such as a chunk's time to unload.
const IDLE_TICKS: u32 = 200;

/// One wait. Call one of its methods on each turn of the loop.
pub(crate) struct Wait<'a> {
    what: &'a str,
    start: Instant,
    work: u64,
    idle: u32,
}

impl<'a> Wait<'a> {
    pub fn new(what: &'a str) -> Self {
        Self {
            what,
            start: Instant::now(),
            work: work_done(),
            idle: 0,
        }
    }

    /// Waits on what the ticks of `world`, or of another dimension beside
    /// it, will bring. Panics once they have no work left to bring it.
    #[track_caller]
    pub fn on_world(&mut self, world: &World) {
        if !world.is_embedded() {
            return self.on_thread();
        }
        self.check_hang();
        let work = work_done();
        self.idle = if work == self.work { self.idle + 1 } else { 0 };
        self.work = work;
        assert!(
            self.idle < IDLE_TICKS,
            "no work is left that could bring {} ({} chunks are still loading)",
            self.what,
            world.waiting_chunks(),
        );
    }

    /// Waits on another thread, a process or a socket.
    #[track_caller]
    pub fn on_thread(&self) {
        self.check_hang();
        std::thread::sleep(Duration::from_millis(1));
    }

    #[track_caller]
    fn check_hang(&self) {
        assert!(
            self.start.elapsed() < HANG,
            "still waiting for {}",
            self.what
        );
    }
}
