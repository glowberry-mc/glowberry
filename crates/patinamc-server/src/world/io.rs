//! The chunk IO thread. It reads, decompresses and parses chunks, and builds,
//! compresses and writes them, so the game thread only installs finished
//! chunks and hands over copies to save.
//!

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, TryRecvError, channel},
    thread::JoinHandle,
};

use patinamc_anvil::{ChunkData, Compression, LevelData, RegionStorage};
use tracing::{debug, error, info};

use super::{
    chunk::{Chunk, ChunkPos},
    flat::FlatGenerator,
    storage,
};

/// Region files held open at once. A player's view spans at most four.
const MAX_OPEN_REGIONS: usize = 32;

pub enum Request {
    Load(ChunkPos),
    Save {
        pos: ChunkPos,
        chunk: Box<Chunk>,
        time: i64,
    },
    Level(Box<LevelData>),
}

pub enum Loaded {
    Chunk(ChunkPos, Box<Chunk>),
    /// The chunk is on disk but can't be used. It must not be overwritten.
    Failed(ChunkPos),
}

pub struct Io {
    requests: Option<Sender<Request>>,
    loaded: Receiver<Loaded>,
    thread: Option<JoinHandle<()>>,
}

impl Io {
    pub fn start(world: PathBuf, generator: FlatGenerator) -> Self {
        let (requests, requests_rx) = channel();
        let (loaded_tx, loaded) = channel();
        let thread = std::thread::Builder::new()
            .name("chunk-io".into())
            .spawn(move || {
                let regions = world.join("dimensions/minecraft/overworld/region");
                let worker = Worker {
                    world,
                    storage: RegionStorage::new(regions, Compression::default(), MAX_OPEN_REGIONS),
                    generator,
                    pending: HashMap::new(),
                    order: VecDeque::new(),
                    loaded: loaded_tx,
                };
                worker.run(requests_rx);
            })
            .expect("spawning the chunk IO thread");
        Self {
            requests: Some(requests),
            loaded,
            thread: Some(thread),
        }
    }

    pub fn send(&self, request: Request) {
        let sent = self.requests.as_ref().map(|r| r.send(request));
        if !matches!(sent, Some(Ok(()))) {
            error!("the chunk IO thread has stopped; a request was lost");
        }
    }

    /// Chunks that finished loading since the last call.
    pub fn loaded(&self) -> impl Iterator<Item = Loaded> + '_ {
        self.loaded.try_iter()
    }

    /// Waits for every queued write to land, then stops the thread.
    pub fn finish(&mut self) {
        self.requests = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("the chunk IO thread panicked; recent changes may not be saved");
        }
    }
}

struct Worker {
    world: PathBuf,
    storage: RegionStorage,
    generator: FlatGenerator,
    pending: HashMap<ChunkPos, (Box<Chunk>, i64)>,
    /// Pending writes, oldest first.
    order: VecDeque<ChunkPos>,
    loaded: Sender<Loaded>,
}

impl Worker {
    fn run(mut self, requests: Receiver<Request>) {
        loop {
            let request = if self.order.is_empty() {
                match requests.recv() {
                    Ok(request) => request,
                    Err(_) => break,
                }
            } else {
                match requests.try_recv() {
                    Ok(request) => request,
                    Err(TryRecvError::Empty) => {
                        self.write_next();
                        continue;
                    }
                    Err(TryRecvError::Disconnected) => break,
                }
            };
            self.handle(request);
        }
        let queued = self.order.len();
        while !self.order.is_empty() {
            self.write_next();
        }
        self.storage.close_all();
        if queued > 0 {
            info!(chunks = queued, "finished saving chunks");
        }
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Load(pos) => {
                let loaded = self.load(pos);
                // The game thread only goes away at shutdown.
                let _ = self.loaded.send(loaded);
            }
            Request::Save { pos, chunk, time } => {
                if self.pending.insert(pos, (chunk, time)).is_none() {
                    self.order.push_back(pos);
                }
            }
            Request::Level(level) => {
                if let Err(e) = level.write(&self.world) {
                    error!("saving level.dat: {e}");
                }
            }
        }
    }

    fn load(&mut self, pos: ChunkPos) -> Loaded {
        if let Some((chunk, _)) = self.pending.get(&pos) {
            let mut chunk = chunk.clone();
            // As if read back from disk once the write lands.
            chunk.dirty = chunk.retained.as_ref().is_some_and(|r| r.is_full());
            return Loaded::Chunk(pos, chunk);
        }
        let result = self
            .storage
            .read(pos.x, pos.z)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                bytes
                    .map(|bytes| ChunkData::from_bytes(&bytes).map_err(|e| e.to_string()))
                    .transpose()
            })
            .and_then(|data| data.map(storage::load).transpose());
        match result {
            Ok(Some(chunk)) => {
                if chunk.retained.as_ref().is_some_and(|r| !r.is_full()) {
                    debug!(
                        x = pos.x,
                        z = pos.z,
                        "showing a chunk vanilla hasn't finished generating"
                    );
                }
                Loaded::Chunk(pos, Box::new(chunk))
            }
            Ok(None) => {
                let mut chunk = self.generator.generate();
                chunk.dirty = true;
                Loaded::Chunk(pos, Box::new(chunk))
            }
            Err(e) => {
                error!(
                    x = pos.x,
                    z = pos.z,
                    "CHUNK FAILED TO LOAD: {e}. It is left untouched on disk and won't be saved \
                     this session; players see an empty chunk there"
                );
                Loaded::Failed(pos)
            }
        }
    }

    fn write_next(&mut self) {
        let Some(pos) = self.order.pop_front() else {
            return;
        };
        let (chunk, time) = self
            .pending
            .remove(&pos)
            .expect("queued writes are pending");
        let data = storage::save(pos, &chunk, time);
        let result = data
            .to_bytes()
            .and_then(|bytes| self.storage.write(pos.x, pos.z, &bytes));
        if let Err(e) = result {
            error!(x = pos.x, z = pos.z, "saving chunk: {e}");
        }
    }
}
