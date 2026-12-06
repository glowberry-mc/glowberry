//! The chunk IO thread. It reads, decompresses and parses chunks, and builds,
//! compresses and writes them, so the game thread only installs finished
//! chunks and hands over copies to save.
//!
//!
//! A chunk that isn't on disk, or is only partly generated, is generated:
//! flat chunks on the spot, vanilla's terrain in stages by the pipeline
//! (see `pipeline.rs` and `generation.rs`), whose workers report back
//! through this thread's request channel.
//!
//! Player files go through here too, so a player who leaves and rejoins at
//! once reads back the save their leaving queued. They are small enough to
//! read and write as soon as they are asked for.

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    thread::JoinHandle,
    time::Duration,
};

use patinamc_anvil::{ChunkData, Compression, LevelData, PlayerData, RegionStorage};
use tracing::{debug, error, info};

use super::{
    chunk::{Chunk, ChunkPos},
    flat::FlatGenerator,
    generation::{Done, Pool, Terrain},
    pipeline::{Pipeline, Stage, Stored},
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
    /// Reads a player's file for the connection `conn`.
    LoadPlayer {
        conn: u64,
        uuid: u128,
    },
    SavePlayer {
        uuid: u128,
        data: Box<PlayerData>,
    },
    /// A worldgen job finished.
    Generated(Done),
    /// Stop once the queued writes have landed.
    Shutdown,
}

pub enum Loaded {
    Chunk(ChunkPos, Box<Chunk>),
    /// The chunk is on disk but can't be used. It must not be overwritten.
    Failed(ChunkPos),
    Player(PlayerRead),
}

/// A player's file as read for a joining connection.
pub struct PlayerRead {
    pub conn: u64,
    /// `None` for a player with no file. An error means the file is there
    /// but can't be read, so it must not be overwritten.
    pub data: Result<Option<PlayerData>, String>,
}

pub struct Io {
    requests: Option<Sender<Request>>,
    loaded: Receiver<Loaded>,
    thread: Option<JoinHandle<()>>,
}

impl Io {
    /// Starts the IO thread, and with it `threads` worldgen threads if the
    /// terrain needs them.
    pub fn start(world: PathBuf, terrain: Terrain, threads: usize) -> Self {
        let (requests, requests_rx) = channel();
        let (loaded_tx, loaded) = channel();
        let done = requests.clone();
        let thread = std::thread::Builder::new()
            .name("chunk-io".into())
            .spawn(move || {
                let regions = world.join("dimensions/minecraft/overworld/region");
                let generation = match terrain {
                    Terrain::Flat(flat) => Generation::Flat(flat),
                    Terrain::Normal(overworld) => Generation::Staged(Box::new(Pipeline::new(
                        Pool::start(overworld, threads, done),
                    ))),
                };
                let worker = Worker {
                    world,
                    storage: RegionStorage::new(regions, Compression::default(), MAX_OPEN_REGIONS),
                    generation,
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
        debug_assert!(!matches!(
            request,
            Request::Generated(_) | Request::Shutdown
        ));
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
        // The worldgen pool holds senders too, so closing ours isn't
        // enough to stop the thread.
        if let Some(requests) = self.requests.take() {
            let _ = requests.send(Request::Shutdown);
        }
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("the chunk IO thread panicked; recent changes may not be saved");
        }
    }
}

/// How the IO thread makes chunks the world doesn't have.
enum Generation {
    Flat(FlatGenerator),
    Staged(Box<Pipeline>),
}

/// A chunk waiting to be written, and its stage if it isn't finished.
type Pending = (Box<Chunk>, i64, Option<Stage>);

struct Worker {
    world: PathBuf,
    storage: RegionStorage,
    generation: Generation,
    pending: HashMap<ChunkPos, Pending>,
    /// Pending writes, oldest first.
    order: VecDeque<ChunkPos>,
    loaded: Sender<Loaded>,
}

impl Worker {
    fn run(mut self, requests: Receiver<Request>) {
        loop {
            let request = if !self.order.is_empty() {
                match requests.try_recv() {
                    Ok(request) => request,
                    Err(TryRecvError::Empty) => {
                        self.write_next();
                        self.advance();
                        continue;
                    }
                    Err(TryRecvError::Disconnected) => break,
                }
            } else if self.is_generating() {
                // Wake now and then to let go of partial chunks.
                match requests.recv_timeout(SWEEP_WAKE) {
                    Ok(request) => request,
                    Err(RecvTimeoutError::Timeout) => {
                        self.advance();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match requests.recv() {
                    Ok(request) => request,
                    Err(_) => break,
                }
            };
            if matches!(request, Request::Shutdown) {
                self.stop_generating(&requests);
                break;
            }
            self.handle(request);
            self.advance();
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

    fn is_generating(&self) -> bool {
        matches!(&self.generation, Generation::Staged(pipeline) if pipeline.is_busy())
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Load(pos) => {
                if let Some(loaded) = self.load(pos) {
                    // The game thread only goes away at shutdown.
                    let _ = self.loaded.send(loaded);
                }
            }
            Request::Save { pos, chunk, time } => self.queue_write(pos, chunk, time, None),
            Request::Level(level) => {
                if let Err(e) = level.write(&self.world) {
                    error!("saving level.dat: {e}");
                }
            }
            Request::LoadPlayer { conn, uuid } => {
                let data = PlayerData::read(&self.world, uuid).map_err(|e| e.to_string());
                let _ = self.loaded.send(Loaded::Player(PlayerRead { conn, data }));
            }
            Request::SavePlayer { uuid, data } => {
                if let Err(e) = data.write(&self.world, uuid) {
                    error!(uuid = %uuid::Uuid::from_u128(uuid), "saving player data: {e}");
                }
            }
            Request::Generated(done) => {
                if let Generation::Staged(pipeline) = &mut self.generation {
                    pipeline.done(done);
                }
            }
            Request::Shutdown => {}
        }
    }

    fn queue_write(&mut self, pos: ChunkPos, chunk: Box<Chunk>, time: i64, stage: Option<Stage>) {
        if self.pending.insert(pos, (chunk, time, stage)).is_none() {
            self.order.push_back(pos);
        }
    }

    /// Moves generation along: starts the jobs that can run, hands the
    /// game what is finished and saves or drops partial chunks no longer
    /// needed.
    fn advance(&mut self) {
        let Generation::Staged(pipeline) = &mut self.generation else {
            return;
        };
        let (storage, pending) = (&mut self.storage, &self.pending);
        let finished = pipeline.pump(&mut |pos| stored(storage, pending, pos));
        for (pos, mut chunk) in finished {
            storage::finish_generating(&mut chunk);
            let _ = self.loaded.send(Loaded::Chunk(pos, chunk));
        }
        for (pos, chunk, stage) in pipeline.sweep() {
            self.queue_write(pos, chunk, 0, Some(stage));
        }
    }

    /// Lets the jobs under way finish, then saves every partial chunk that
    /// can't be generated again.
    fn stop_generating(&mut self, requests: &Receiver<Request>) {
        let Generation::Staged(pipeline) = &mut self.generation else {
            return;
        };
        pipeline.abandon();
        while pipeline.is_busy() {
            match requests.recv() {
                Ok(Request::Generated(done)) => pipeline.done(done),
                Ok(Request::Save { pos, chunk, time }) => {
                    if self.pending.insert(pos, (chunk, time, None)).is_none() {
                        self.order.push_back(pos);
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let partial = pipeline.sweep();
        for (pos, chunk, stage) in partial {
            self.queue_write(pos, chunk, 0, Some(stage));
        }
    }

    /// The chunk from disk, or `None` if it is being generated.
    fn load(&mut self, pos: ChunkPos) -> Option<Loaded> {
        if let Generation::Staged(pipeline) = &mut self.generation {
            return match stored(&mut self.storage, &self.pending, pos) {
                Stored::Absent => {
                    pipeline.want(pos, None);
                    None
                }
                Stored::Partial(chunk, stage) => {
                    pipeline.want(pos, Some((chunk, stage)));
                    None
                }
                Stored::Full => Some(match read(&mut self.storage, &self.pending, pos) {
                    Ok(Some(chunk)) => Loaded::Chunk(pos, chunk),
                    _ => Loaded::Failed(pos),
                }),
            };
        }
        match read(&mut self.storage, &self.pending, pos) {
            Ok(Some(chunk)) => {
                if chunk.retained.as_ref().is_some_and(|r| !r.is_full()) {
                    debug!(
                        x = pos.x,
                        z = pos.z,
                        "showing a chunk vanilla hasn't finished generating"
                    );
                }
                Some(Loaded::Chunk(pos, chunk))
            }
            Ok(None) => {
                let Generation::Flat(flat) = &self.generation else {
                    unreachable!("staged generation is handled above")
                };
                let mut chunk = flat.generate();
                chunk.dirty = true;
                Some(Loaded::Chunk(pos, Box::new(chunk)))
            }
            Err(()) => Some(Loaded::Failed(pos)),
        }
    }

    fn write_next(&mut self) {
        let Some(pos) = self.order.pop_front() else {
            return;
        };
        let (chunk, time, stage) = self
            .pending
            .remove(&pos)
            .expect("queued writes are pending");
        let data = match stage {
            None => storage::save(pos, &chunk, time),
            Some(stage) => storage::save_generating(pos, &chunk, stage, time),
        };
        let result = data
            .to_bytes()
            .and_then(|bytes| self.storage.write(pos.x, pos.z, &bytes));
        if let Err(e) = result {
            error!(x = pos.x, z = pos.z, "saving chunk: {e}");
        }
    }
}

/// How often the IO thread wakes while generating with nothing to do.
const SWEEP_WAKE: Duration = Duration::from_millis(500);

/// A chunk from the write queue or from disk. A chunk that fails to load is
/// reported here, and then left untouched.
fn read(
    storage: &mut RegionStorage,
    pending: &HashMap<ChunkPos, Pending>,
    pos: ChunkPos,
) -> Result<Option<Box<Chunk>>, ()> {
    if let Some((chunk, _, stage)) = pending.get(&pos) {
        let mut chunk = chunk.clone();
        // As if read back from disk once the write lands.
        chunk.dirty = stage.is_none() && chunk.retained.as_ref().is_none_or(|r| r.is_full());
        if let Some(stage) = stage {
            storage::mark_generating(&mut chunk, *stage);
        }
        return Ok(Some(chunk));
    }
    let result = storage
        .read(pos.x, pos.z)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            bytes
                .map(|bytes| ChunkData::from_bytes(&bytes).map_err(|e| e.to_string()))
                .transpose()
        })
        .and_then(|data| data.map(storage::load).transpose());
    match result {
        Ok(chunk) => Ok(chunk.map(Box::new)),
        Err(e) => {
            error!(
                x = pos.x,
                z = pos.z,
                "CHUNK FAILED TO LOAD: {e}. It is left untouched on disk and won't be saved \
                 this session; players see an empty chunk there"
            );
            Err(())
        }
    }
}

/// What the world holds for a chunk, as generation sees it. A chunk that
/// fails to load counts as finished, so generation never overwrites it.
fn stored(
    storage: &mut RegionStorage,
    pending: &HashMap<ChunkPos, Pending>,
    pos: ChunkPos,
) -> Stored {
    match read(storage, pending, pos) {
        Ok(None) => Stored::Absent,
        Err(()) => Stored::Full,
        Ok(Some(chunk)) => match storage::generating_stage(&chunk) {
            Ok(None) => Stored::Full,
            Ok(Some(stage)) => {
                let mut chunk = chunk;
                storage::take_up(&mut chunk);
                Stored::Partial(chunk, stage)
            }
            // Saved before it had any blocks: start it again.
            Err(()) => Stored::Absent,
        },
    }
}
