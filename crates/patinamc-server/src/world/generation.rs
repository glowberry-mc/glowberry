//! Making chunks the world doesn't have on disk yet.
//!
//! Flat chunks are cheap enough to build on the chunk IO thread. Vanilla's
//! terrain takes milliseconds a chunk, so it runs on a small pool of worker
//! threads that each keep their own `Scratch` and convert straight into the
//! server's palette storage. Finished chunks go to the game thread through
//! the same channel as chunks read from disk, so all it does is install them.
//!
//! A warm scratch is a few megabytes. Keeping it saves about 3 ms a chunk
//! during a burst, but between bursts it is dead weight, so a worker that
//! has waited [`IDLE`] for a job drops it and trims the heap.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::Duration,
};

use tracing::error;

use crate::memory;

use super::{
    chunk::{Chunk, ChunkPos, Section},
    flat::FlatGenerator,
    io::Loaded,
    palette::{Biomes, Blocks},
};

/// How a world makes new chunks.
#[derive(Clone)]
pub enum Terrain {
    Flat(FlatGenerator),
    /// Vanilla's overworld: terrain, surface and ore veins, but no carvers,
    /// features or structures yet.
    Normal(Arc<Generator>),
}

/// Generation as the chunk IO thread drives it.
pub enum Generation {
    Flat(FlatGenerator),
    Pool(Pool),
}

impl Generation {
    pub fn start(terrain: Terrain, threads: usize, loaded: Sender<Loaded>) -> Self {
        match terrain {
            Terrain::Flat(flat) => Self::Flat(flat),
            Terrain::Normal(generator) => Self::Pool(Pool::start(generator, threads, loaded)),
        }
    }

    /// Generates the chunk at `pos`. A flat chunk comes back at once; a
    /// pool's chunk is sent to the game thread when it is ready.
    pub fn generate(&self, pos: ChunkPos) -> Option<Chunk> {
        match self {
            Self::Flat(flat) => {
                let mut chunk = flat.generate();
                chunk.dirty = true;
                Some(chunk)
            }
            Self::Pool(pool) => {
                pool.submit(pos);
                None
            }
        }
    }
}

/// How long a worker waits for a job before it frees its scratch. Workers
/// wait for the queue one at a time, so with several they time out one after
/// another, this far apart.
const IDLE: Duration = Duration::from_secs(10);

/// Worker threads that generate vanilla terrain in the order asked.
pub struct Pool {
    jobs: Option<Sender<ChunkPos>>,
    /// Set when the pool is dropped, so queued chunks are skipped.
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    fn start(generator: Arc<Generator>, threads: usize, loaded: Sender<Loaded>) -> Self {
        let (jobs, receiver) = channel();
        let receiver = Arc::new(Mutex::new(receiver));
        let stop = Arc::new(AtomicBool::new(false));
        let threads = (0..threads)
            .map(|i| {
                let (generator, receiver, stop, loaded) = (
                    generator.clone(),
                    receiver.clone(),
                    stop.clone(),
                    loaded.clone(),
                );
                std::thread::Builder::new()
                    .name(format!("worldgen-{i}"))
                    .spawn(move || work(&generator, &receiver, &stop, &loaded))
                    .expect("spawning a worldgen thread")
            })
            .collect();
        Self {
            jobs: Some(jobs),
            stop,
            threads,
        }
    }

    fn submit(&self, pos: ChunkPos) {
        if let Some(Err(_)) = self.jobs.as_ref().map(|jobs| jobs.send(pos)) {
            error!(x = pos.x, z = pos.z, "every worldgen thread has stopped");
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.jobs = None;
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                error!("a worldgen thread panicked");
            }
        }
    }
}

fn work(
    generator: &Generator,
    jobs: &Mutex<Receiver<ChunkPos>>,
    stop: &AtomicBool,
    loaded: &Sender<Loaded>,
) {
    let mut scratch = Scratch::default();
    // Whether the scratch has grown since it was last dropped.
    let mut warm = false;
    loop {
        // Held only while waiting, so the other workers can take the next job.
        let job = jobs
            .lock()
            .expect("no worker panics holding it")
            .recv_timeout(IDLE);
        let pos = match job {
            Ok(pos) => pos,
            Err(RecvTimeoutError::Timeout) => {
                if warm {
                    scratch = Scratch::default();
                    warm = false;
                    memory::trim();
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if stop.load(Ordering::Relaxed) {
            return;
        }
        warm = true;
        let chunk = convert(&generator.generate_with(&mut scratch, pos.x, pos.z));
        if loaded.send(Loaded::Chunk(pos, Box::new(chunk))).is_err() {
            return;
        }
    }
}

/// Packs a generated chunk into the server's storage. It is new, so it
/// needs saving.
    let mut chunk = Chunk::empty();
    chunk.sections = generated
        .sections
        .iter()
        .map(|s| {
            Section::new(
                Blocks::from_states(&s.blocks),
                Biomes::from_cells(&s.biomes),
            )
        })
        .collect();
    chunk.prime_heightmaps([true; 4]);
    chunk.dirty = true;
    chunk
}
