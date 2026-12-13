//! One timed square per pregen-bench process. Normal servers never start
//! the clock. A worker can fall asleep during warm-up and wake at shutdown,
//! so intersect waits with the timed interval and read totals after joining.

use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

static START: OnceLock<Instant> = OnceLock::new();
static END: OnceLock<Instant> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn start(at: Instant) {
    START.set(at).expect("one benchmark per process");
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn stop(at: Instant) {
    END.set(at).expect("one benchmark per process");
}

fn mark() -> Option<Instant> {
    (START.get().is_some() && END.get().is_none()).then(Instant::now)
}

fn elapsed_ns(start: Instant, since: Instant, now: Instant, end: Option<Instant>) -> u64 {
    let until = end.map_or(now, |end| end.min(now));
    until.saturating_duration_since(start.max(since)).as_nanos() as u64
}

#[repr(align(64))]
pub(super) struct Counter(AtomicU64);

impl Counter {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    pub(super) fn measure<T>(&self, f: impl FnOnce() -> T) -> T {
        let start = mark();
        let result = f();
        if let Some(start) = start {
            self.add(start, Instant::now());
        }
        result
    }

    pub(super) fn add(&self, since: Instant, now: Instant) {
        if let Some(&start) = START.get() {
            let ns = elapsed_ns(start, since, now, END.get().copied());
            if ns != 0 {
                self.0.fetch_add(ns, Relaxed);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ms(&self) -> f64 {
        self.0.load(Relaxed) as f64 / 1e6
    }
}

pub(super) static TERRAIN: Counter = Counter::new();
pub(super) static CARVING: Counter = Counter::new();
pub(super) static STARTS: Counter = Counter::new();
pub(super) static PLACEMENT: Counter = Counter::new();
pub(super) static DECORATION: Counter = Counter::new();
pub(super) static LIGHT: Counter = Counter::new();
pub(super) static SERIALISE: Counter = Counter::new();
#[cfg(not(target_arch = "wasm32"))]
pub(super) static COMPRESS: Counter = Counter::new();
#[cfg(not(target_arch = "wasm32"))]
pub(super) static WRITE: Counter = Counter::new();
pub(super) static READS: Counter = Counter::new();
pub(super) static DEPENDENCY_READS: Counter = Counter::new();
pub(super) static COORDINATION: Counter = Counter::new();
pub(super) static JOBS: Queue = Queue::new();
pub(super) static RESULTS: Queue = Queue::new();
pub(super) static PROMOTION: Queue = Queue::new();
pub(super) static SAVES: Queue = Queue::new();
pub(super) static WRITES: Queue = Queue::new();
#[cfg(not(target_arch = "wasm32"))]
pub(super) static LOCK: Counter = Counter::new();
#[cfg(not(target_arch = "wasm32"))]
pub(super) static IDLE: Counter = Counter::new();
#[cfg(not(target_arch = "wasm32"))]
pub(super) static WAIT: Counter = Counter::new();
#[cfg(not(target_arch = "wasm32"))]
pub(super) static FLUSH: Counter = Counter::new();

// Summing departure times minus arrival times gives total queue residence
// without keeping a timestamp with each chunk. The queues drain at flush.
#[repr(align(64))]
pub(super) struct Queue {
    depth: AtomicU64,
    peak: AtomicU64,
    arrival_ns: AtomicU64,
    departure_ns: AtomicU64,
}

impl Queue {
    const fn new() -> Self {
        Self {
            depth: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            arrival_ns: AtomicU64::new(0),
            departure_ns: AtomicU64::new(0),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn depth(&self) -> u64 {
        self.depth.load(Relaxed)
    }

    fn timestamp() -> Option<u64> {
        let now = mark()?;
        let start = *START.get()?;
        Some(elapsed_ns(start, start, now, END.get().copied()))
    }

    pub(super) fn enter(&self) {
        if let Some(at) = Self::timestamp() {
            self.enter_at(at);
        }
    }

    fn enter_at(&self, at: u64) {
        self.arrival_ns.fetch_add(at, Relaxed);
        self.peak
            .fetch_max(self.depth.fetch_add(1, Relaxed) + 1, Relaxed);
    }

    pub(super) fn leave(&self) {
        if let Some(at) = Self::timestamp() {
            self.leave_at(at);
        }
    }

    fn leave_at(&self, at: u64) {
        self.departure_ns.fetch_add(at, Relaxed);
        let _ = self
            .depth
            .try_update(Relaxed, Relaxed, |n| n.checked_sub(1));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait_ms(&self) -> f64 {
        let end = END
            .get()
            .unwrap()
            .duration_since(*START.get().unwrap())
            .as_nanos() as u64;
        self.wait_ns(end) as f64 / 1e6
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait_ns(&self, end: u64) -> u64 {
        let tail = end.saturating_mul(self.depth.load(Relaxed));
        self.departure_ns
            .load(Relaxed)
            .saturating_add(tail)
            .saturating_sub(self.arrival_ns.load(Relaxed))
    }
}

static PARTIALS: AtomicU64 = AtomicU64::new(0);
static UNLOAD_BYTES: AtomicU64 = AtomicU64::new(0);

pub(super) fn partials(count: usize) {
    if START.get().is_some() && END.get().is_none() {
        PARTIALS.fetch_max(count as u64, Relaxed);
    }
}

pub(super) fn unload_bytes(bytes: usize) {
    if START.get().is_some() && END.get().is_none() {
        UNLOAD_BYTES.fetch_max(bytes as u64, Relaxed);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn peaks() -> serde_json::Value {
    serde_json::json!({
        "worldgen_jobs": JOBS.peak.load(Relaxed),
        "worldgen_results": RESULTS.peak.load(Relaxed),
        "promotion": PROMOTION.peak.load(Relaxed),
        "save_requests": SAVES.peak.load(Relaxed),
        "pending_writes": WRITES.peak.load(Relaxed),
        "partial_chunks": PARTIALS.load(Relaxed),
        "pending_unload_bytes": UNLOAD_BYTES.load(Relaxed),
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn report() -> serde_json::Value {
    serde_json::json!({
        "terrain_ms": TERRAIN.ms() - CARVING.ms(),
        "carving_ms": CARVING.ms(),
        "structures_ms": STARTS.ms() + PLACEMENT.ms(),
        "features_ms": DECORATION.ms() - PLACEMENT.ms(),
        "lighting_ms": LIGHT.ms(),
        "serialisation_ms": SERIALISE.ms(),
        "compression_ms": COMPRESS.ms(),
        "disk_writes_ms": WRITE.ms(),
        "worker_idle_ms": IDLE.ms(),
        "main_wait_ms": WAIT.ms(),
        "flush_wait_ms": FLUSH.ms(),
        "disk_reads_ms": READS.ms() + DEPENDENCY_READS.ms(),
        "coordination_ms": (COORDINATION.ms() - DEPENDENCY_READS.ms()).max(0.0),
        "queue_wait_ms": JOBS.wait_ms(),
        "result_wait_ms": RESULTS.wait_ms(),
        "promotion_wait_ms": PROMOTION.wait_ms(),
        "save_wait_ms": SAVES.wait_ms(),
        "write_wait_ms": WRITES.wait_ms(),
        "lock_wait_ms": LOCK.ms(),
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn waits_are_clipped_to_the_timed_square() {
        let at = Instant::now();
        let ns = Duration::from_nanos;
        let start = at + ns(10);
        let end = Some(at + ns(50));
        assert_eq!(elapsed_ns(start, at, at + ns(60), end), 40);
        assert_eq!(elapsed_ns(start, at, at + ns(5), end), 0);
        assert_eq!(elapsed_ns(start, at + ns(55), at + ns(60), end), 0);

        let queue = Queue::new();
        queue.enter_at(10);
        queue.enter_at(15);
        queue.leave_at(25);
        assert_eq!(queue.peak.load(Relaxed), 2);
        assert_eq!(queue.wait_ns(40), 40);
        let late = Queue::new();
        late.enter_at(41);
        assert_eq!(late.wait_ns(40), 0);
    }
}
