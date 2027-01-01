//! The chunk IO thread. It reads, decompresses and parses chunks, and builds,
//! compresses and writes them, so the game thread only installs finished
//! chunks and hands over copies to save.
//!
//! Reads take priority over queued writes, as in vanilla. A
//! read for a chunk whose write hasn't landed yet is served from the queue,
//! and a second save of the same chunk replaces the queued one in place.
//!
//! A chunk that isn't on disk, or is only partly generated, is generated:
//! simple flat chunks on the spot, worlds with structures in the pipeline
//! (see `pipeline.rs` and `generation.rs`), whose workers report back
//! through this thread's request channel.
//!
//! Player files go through here too, so a player who leaves and rejoins at
//! once reads back the save their leaving queued. They are small enough to
//! read and write as soon as they are asked for.
//!
//! Only the overworld's IO thread writes the level's files (`level.dat`,
//! game rules, clocks, weather and maps). It writes them in the order the
//! game thread sent them, so a command, an autosave and the shutdown can't
//! overtake one another, and no two writers share a temporary file. Each
//! dimension's list of portal blocks is written by its own IO thread in the
//! same way.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{RecvTimeoutError, TryRecvError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crate::player_data::Statistics;
use glowberry_anvil::{ChunkData, GameRules, LevelData, PlayerData, WeatherData, WorldClocks};
#[cfg(not(target_arch = "wasm32"))]
use glowberry_anvil::{Compression, Compressor};
#[cfg(any(test, feature = "embedded"))]
mod inline;
#[cfg(not(any(test, feature = "embedded")))]
pub(super) use glowberry_anvil::RegionStorage;
use glowberry_data::villagers::MapTarget;
use glowberry_light::Height;
use glowberry_protocol::packets::block::BlockPos;
#[cfg(any(test, feature = "embedded"))]
pub(super) use inline::RegionStorage;
#[cfg(test)]
pub(super) use inline::work_done;
use tracing::{debug, error};

use crate::entity::mob::MobRegistry;

#[cfg(not(target_arch = "wasm32"))]
use super::generation::{EncodedSave, SaveJob};
use super::{
    Dimension, View,
    chunk::{Chunk, ChunkPos},
    entity_homes::Homes,
    entity_storage::{EntityRead, EntityStorage, EntityWrite, PlayerWrite},
    generation::{Done, Pool, Quick, Terrain},
    maps,
    pipeline::{Pipeline, Stage, Stored},
    poi,
    storage::{self, Status},
    timing,
};

/// Region files held open at once. A player's view spans at most four.
#[cfg(not(target_arch = "wasm32"))]
const MAX_OPEN_REGIONS: usize = 32;

pub(super) fn write_region(
    storage: &mut RegionStorage,
    pos: ChunkPos,
    bytes: &[u8],
) -> glowberry_anvil::Result<()> {
    #[cfg(target_arch = "wasm32")]
    return storage.write(pos.x, pos.z, bytes);
    #[cfg(not(target_arch = "wasm32"))]
    {
        #[cfg(any(test, feature = "embedded"))]
        let RegionStorage::Disk(storage) = storage else {
            return storage.write(pos.x, pos.z, bytes);
        };
        let compressed = timing::COMPRESS.measure(|| storage.compress(bytes));
        timing::WRITE.measure(|| storage.write_compressed(pos.x, pos.z, &compressed))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn write_region_with(
    storage: &mut RegionStorage,
    compressor: &mut Compressor,
    pos: ChunkPos,
    bytes: &[u8],
) -> glowberry_anvil::Result<()> {
    #[cfg(any(test, feature = "embedded"))]
    let RegionStorage::Disk(storage) = storage else {
        return storage.write(pos.x, pos.z, bytes);
    };
    let compressed = timing::COMPRESS.measure(|| compressor.compress(bytes));
    timing::WRITE.measure(|| storage.write_compressed(pos.x, pos.z, &compressed))
}

#[cfg(not(target_arch = "wasm32"))]
fn write_compressed_region(
    storage: &mut RegionStorage,
    pos: ChunkPos,
    compressed: &[u8],
) -> glowberry_anvil::Result<()> {
    #[cfg(any(test, feature = "embedded"))]
    let RegionStorage::Disk(storage) = storage else {
        unreachable!("compressed writes only run for disk storage");
    };
    timing::WRITE.measure(|| storage.write_compressed(pos.x, pos.z, compressed))
}

#[cfg(not(target_arch = "wasm32"))]
fn disk_compression(storage: &RegionStorage) -> Option<Compression> {
    #[cfg(any(test, feature = "embedded"))]
    let RegionStorage::Disk(storage) = storage else {
        return None;
    };
    Some(storage.compression())
}

pub enum Request {
    #[cfg(unix)]
    CheckDiskSpace,
    Load(ChunkPos, Vec<(ChunkPos, Arc<glowberry_light::BorderFaces>)>),
    Unloaded(Vec<ChunkPos>),
    #[cfg(not(target_arch = "wasm32"))]
    OrderedBatch(Vec<ChunkPos>),
    /// The benchmark owns this world until the next flush.
    #[cfg(not(target_arch = "wasm32"))]
    BenchmarkRows,
    #[cfg(not(target_arch = "wasm32"))]
    Offline,
    Views(Vec<View>),
    Save {
        pos: ChunkPos,
        chunk: Box<Chunk>,
        time: i64,
        /// Held if the chunk is a copy of one still loaded.
        copy: Option<Reserved>,
    },
    /// A save or an unload: every UUID that is still about and the pass's
    /// number, then the writes, then the end.
    BeginEntities(Vec<u128>, u64),
    ProbeEntities(ChunkPos, Sender<bool>),
    SaveEntities(ChunkPos, Box<EntityWrite>),
    EndEntities(Option<Sender<Request>>),
    RetryPlayers,
    /// Every entity and player write of this full save has been sent.
    EntitiesSaved(u64),
    #[cfg(not(target_arch = "wasm32"))]
    Protect(&'static str),
    File(LevelFile),
    LoadMap(i32),
    RemoveMapFrame(i32, BlockPos),
    CheckLodestone(BlockPos),
    FindPoints(poi::Batch),
    MapWork(maps::Work),
    Structures(super::structures::Errand),
    InspectMap(Box<maps::Locate>, ChunkPos),
    MapReference(Box<maps::Candidate>, MapTarget, Sender<maps::Reference>),
    /// The dimension's portal blocks, as `portals.dat` should hold them.
    SavePortals(Vec<i32>),
    SaveDimensionData(&'static str, glowberry_nbt::Compound),
    /// Reads a player's file for the connection `conn`.
    LoadPlayer {
        conn: u64,
        uuid: u128,
    },
    SavePlayer {
        uuid: u128,
        data: Box<PlayerWrite>,
        statistics: Statistics,
        advancements: Box<crate::advancements::Saved>,
    },
    /// A worldgen job finished.
    Generated(Done),
    /// A chunk save finished serialising and compressing on a worker thread.
    #[cfg(not(target_arch = "wasm32"))]
    EncodedSave(EncodedSave),
    /// A finished chunk completed neighbourhood pre-lighting on a worker thread.
    Prelit(
        ChunkPos,
        u64,
        Box<[Option<Box<Chunk>>; 9]>,
        Option<Arc<glowberry_light::BorderFaces>>,
    ),
    /// A corridor reaches into an already finished or unborrowed chunk.
    #[cfg(not(target_arch = "wasm32"))]
    FindCaveSpider(Vec<[i32; 3]>, Option<[i32; 3]>, Sender<bool>),
    /// Drain the queue and report whether the region writes succeeded.
    Flush(Sender<bool>),
    /// Save any replies still in the inbox, then flush the queued writes.
    #[cfg(not(target_arch = "wasm32"))]
    Shutdown {
        inbox: Receiver<Loaded>,
        time: i64,
    },
    /// Holds the IO thread up until the second channel hears something or
    /// closes, so a test can look at what is waiting for it.
    #[cfg(test)]
    Pause(Sender<()>, Receiver<()>),
    #[cfg(test)]
    Crash,
}

/// One of the level's files, as it should stand on disk.
pub enum LevelFile {
    Level(Box<LevelData>),
    GameRules(Box<GameRules>),
    Clocks(Box<WorldClocks>),
    Weather(WeatherData),
    Maps(Box<maps::MapSave>),
    Sequences(glowberry_nbt::Compound),
    SavedData(&'static str, glowberry_nbt::Compound),
    CommandStorage(String, glowberry_nbt::Compound),
    Trader(glowberry_nbt::Compound),
    EndFight(Box<glowberry_nbt::Compound>),
}

#[cfg(not(target_arch = "wasm32"))]
impl LevelFile {
    /// Each file is synced to disk under a temporary name and renamed into
    /// place, which takes tens of milliseconds: never on the game thread.
    fn write(&self, world: &Path) -> bool {
        let (name, written) = match self {
            Self::CommandStorage(path, data) => (
                "command storage",
                glowberry_anvil::world_state::write_saved_data(
                    &world.join(path),
                    data,
                    glowberry_data::WORLD_VERSION,
                ),
            ),
            Self::SavedData(path, data) => (
                *path,
                glowberry_anvil::world_state::write_saved_data(
                    &world.join(path),
                    data,
                    glowberry_data::WORLD_VERSION,
                ),
            ),
            Self::Trader(data) => (
                "wandering trader",
                glowberry_anvil::world_state::write_saved_data(
                    &world.join(super::trader::FILE),
                    data,
                    glowberry_data::WORLD_VERSION,
                ),
            ),
            Self::Sequences(data) => (
                "random sequences",
                glowberry_anvil::world_state::write_saved_data(
                    &world.join(super::sequences::FILE),
                    data,
                    glowberry_data::WORLD_VERSION,
                ),
            ),
            Self::EndFight(data) => (
                super::dragon_fight::FILE,
                glowberry_anvil::world_state::write_saved_data(
                    &world.join(super::dragon_fight::FILE),
                    data,
                    glowberry_data::WORLD_VERSION,
                ),
            ),
            Self::Maps(maps) => ("maps", maps.write(world)),
            Self::Level(level) => ("level.dat", level.write(world)),
            Self::GameRules(rules) => ("game_rules.dat", rules.write(world)),
            Self::Clocks(clocks) => ("world_clocks.dat", clocks.write(world)),
            Self::Weather(weather) => ("weather.dat", weather.write(world)),
        };
        if let Err(e) = &written {
            error!("saving {name}: {e}");
        }
        written.is_ok()
    }
}

/// How much heap the copies of loaded chunks may hold while they wait to be
/// written before the IO thread puts them ahead of everything else, and a
/// `save-all flush` waits for it. A save that keeps to its pace stays far
/// below it (see `chunks.rs`), and the busiest world measured peaked at
/// 4.4 MiB (see docs/memory.md). An autosave or a plain `save-all` that
/// passes it carries on: the game thread never waits for the disk for them.
#[cfg(not(test))]
pub const COPY_BYTES: usize = 8 << 20;
/// Small enough for a few dozen flat chunks to pass it.
#[cfg(test)]
pub const COPY_BYTES: usize = 256 << 10;

/// The copies of loaded chunks the game thread has made for saving and the
/// IO thread has yet to write, in the request channel or in the write queue.
#[derive(Clone, Default)]
pub struct Copies(Arc<Waiting>);

#[derive(Default)]
struct Waiting {
    // Include saves still in the request channel when deciding whether
    // an empty dimension can close.
    submitted: AtomicUsize,
    settled: AtomicUsize,
    generating: AtomicBool,
    retrying: AtomicBool,
    copies: AtomicUsize,
    bytes: AtomicUsize,
}

impl Copies {
    pub fn waiting(&self) -> usize {
        self.0.copies.load(Ordering::Relaxed)
    }

    /// The heap the waiting copies hold, as [`Chunk::heap_bytes`] counts it.
    pub fn bytes(&self) -> usize {
        self.0.bytes.load(Ordering::Relaxed)
    }

    fn is_over_limit(&self) -> bool {
        self.bytes() >= COPY_BYTES
    }

    fn reserve(&self, bytes: usize) -> Reserved {
        self.0.copies.fetch_add(1, Ordering::Relaxed);
        let waiting = self.0.bytes.fetch_add(bytes, Ordering::Relaxed);
        timing::unload_bytes(waiting + bytes);
        Reserved {
            copies: self.clone(),
            bytes,
        }
    }
}

/// One copy's place in [`Copies`], given up when the copy has been written,
/// replaced by a newer save of its chunk or dropped unwritten.
pub struct Reserved {
    copies: Copies,
    bytes: usize,
}

impl Drop for Reserved {
    fn drop(&mut self) {
        self.copies.0.copies.fetch_sub(1, Ordering::Relaxed);
        self.copies.0.bytes.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// Where the game thread hands over chunks to write.
pub struct Saves {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) limit_unloads: bool,
    requests: Sender<Request>,
    copies: Copies,
}

impl Saves {
    /// Copies of loaded chunks still to be written.
    pub fn copies(&self) -> usize {
        self.copies.waiting()
    }

    /// The heap those copies hold.
    pub fn copy_bytes(&self) -> usize {
        self.copies.bytes()
    }

    /// Saves a chunk that has left the world.
    pub fn send(&self, pos: ChunkPos, chunk: Box<Chunk>, time: i64) {
        // Only the offline benchmark can pause submission for slow storage.
        #[cfg(not(target_arch = "wasm32"))]
        let copy = self.limit_unloads.then(|| {
            self.wait_for_room();
            self.copies.reserve(chunk.heap_bytes())
        });
        #[cfg(target_arch = "wasm32")]
        let copy = None;
        self.request(Request::Save {
            pos,
            chunk,
            time,
            copy,
        });
    }

    /// Saves a copy of a loaded chunk. This never waits for the IO thread,
    /// however many copies it has yet to write: a chunk that changes during
    /// a save has to be copied before it does, and a tick can't stand still
    /// for the disk.
    pub fn send_copy(&self, pos: ChunkPos, chunk: &Chunk, time: i64, inhabited: i64) {
        let copy = self.copies.reserve(chunk.heap_bytes());
        let mut chunk = Box::new(chunk.clone());
        chunk.inhabited_time = inhabited;
        // The original may be part-way through a light drain. Its copy can
        // be read back from the write queue, and has to look settled.
        chunk.light.leave_drain();
        self.request(Request::Save {
            pos,
            chunk,
            time,
            copy: Some(copy),
        });
    }

    /// Waits until the copies are under [`COPY_BYTES`], for a save that
    /// holds the game until it is on disk anyway: copying a whole world for
    /// it at once would hold a second one in memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait_for_room(&self) {
        let start = Instant::now();
        let mut warned = false;
        // A stopped IO thread drops its requests, which frees their places.
        while self.copies.is_over_limit() {
            std::thread::sleep(Duration::from_micros(200));
            if !warned && start.elapsed() >= Duration::from_secs(1) {
                warned = true;
                tracing::warn!(
                    "the game is waiting for the chunk IO thread to write a save's copies"
                );
            }
        }
    }

    fn request(&self, request: Request) {
        self.copies.0.submitted.fetch_add(1, Ordering::Relaxed);
        timing::SAVES.enter();
        if self.requests.send(request).is_err() {
            error!("the chunk IO thread has stopped; a chunk wasn't saved");
        }
    }
}

/// What the game still has to do for a chunk it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// It has been in the game before.
    Saved,
    /// New, from a [`Quick`] generator, with every block as it should be. It
    /// needs its first entities and the bonus chest.
    Whole,
    /// New, with its terrain and features complete. As [`Self::Whole`], and
    /// the game settles its shapes and adds any original mobs too.
    Decorated,
}

pub enum Loaded {
    #[cfg(unix)]
    LowDiskSpace,
    Chunk {
        pos: ChunkPos,
        chunk: Box<Chunk>,
        entities: Result<Option<Box<EntityRead>>, ()>,
        arrival: Arrival,
    },
    /// The chunk is on disk but can't be used. It must not be overwritten.
    Failed(ChunkPos),
    /// Allows the game to ask again if the chunk comes back into view.
    Cancelled(ChunkPos),
    Player(PlayerRead),
    Map(i32, Option<maps::MapFile>),
    Lodestone(BlockPos, Option<bool>),
}

/// A player's file as read for a joining connection.
pub struct PlayerRead {
    pub conn: u64,
    pub waiting_for_bed: bool,
    pub statistics: Statistics,
    pub advancements: Box<crate::advancements::Saved>,
    /// `None` for a player with no file. An error means the file is there
    /// but can't be read, so it must not be overwritten.
    pub data: Result<Option<PlayerData>, String>,
}

pub struct Io {
    requests: Sender<Request>,
    loaded: Receiver<Loaded>,
    copies: Copies,
    driver: Driver,
}

enum Driver {
    #[cfg(not(target_arch = "wasm32"))]
    Benchmark,
    #[cfg(not(target_arch = "wasm32"))]
    Thread(JoinHandle<bool>),
    #[cfg(any(test, feature = "embedded"))]
    Inline(Box<inline::Inline>),
}

impl Io {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn retrying(&self) -> bool {
        self.copies.0.retrying.load(Ordering::Acquire)
    }

    pub(super) fn owns_chunks(&self) -> bool {
        let state = &self.copies.0;
        state.generating.load(Ordering::Acquire)
            || state.submitted.load(Ordering::Relaxed) != state.settled.load(Ordering::Acquire)
    }

    #[cfg(not(target_arch = "wasm32"))]
    /// Inert handle for in-memory benchmarks that never touch disk.
    pub(super) fn noop() -> Self {
        let (requests, _) = channel();
        let (_, loaded) = channel();
        Self {
            requests,
            loaded,
            copies: Copies::default(),
            driver: Driver::Benchmark,
        }
    }

    /// Starts the IO thread, and with it `threads` worldgen threads if the
    /// terrain needs them.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(test, expect(clippy::too_many_arguments))]
    pub fn start(
        world: PathBuf,
        dimension: Dimension,
        terrain: Terrain,
        seed: i64,
        threads: usize,
        mobs: Arc<MobRegistry>,
        homes: Homes,
        #[cfg(test)] inline: bool,
    ) -> Self {
        #[cfg(test)]
        if inline {
            return Self::on_this_thread(world, dimension, terrain, seed, mobs, homes);
        }
        let (requests, requests_rx) = channel();
        let (loaded_tx, loaded) = channel();
        let done = requests.clone();
        let copies = Copies::default();
        let waiting = copies.clone();
        let zoom_seed = glowberry_terrain::zoom_seed(seed);
        let thread = std::thread::Builder::new()
            .name("chunk-io".into())
            .spawn(move || {
                let _guard = IoGuard(dimension, homes.failure.clone());
                let folder = dimension.folder(&world);
                let regions = folder.join("region");
                let worker = Worker::new(
                    world,
                    dimension,
                    RegionStorage::new(regions, homes.regions, MAX_OPEN_REGIONS),
                    EntityStorage::new(&folder, mobs, homes),
                    Generation::new(terrain, threads, done),
                    zoom_seed,
                    waiting,
                    loaded_tx,
                );
                worker.run(requests_rx)
            })
            .expect("spawning the chunk IO thread");
        Self {
            requests,
            loaded,
            copies,
            driver: Driver::Thread(thread),
        }
    }

    /// A second handle on the request queue, for the level's files.
    pub fn requests(&self) -> Sender<Request> {
        self.requests.clone()
    }

    /// Copies of loaded chunks the IO thread has yet to write.
    #[cfg(test)]
    pub fn copies(&self) -> usize {
        self.copies.waiting()
    }

    /// The heap those copies hold.
    #[cfg(test)]
    pub fn copy_bytes(&self) -> usize {
        self.copies.bytes()
    }

    /// Holds the IO thread up, once it has handled every request sent so
    /// far, until the returned sender is used or dropped. Chunks it has
    /// queued to write stay queued.
    #[cfg(test)]
    pub fn pause(&self) -> Sender<()> {
        assert!(!self.is_inline(), "only an IO thread can be held up");
        let (paused, is_paused) = channel();
        let (resume, resumed) = channel();
        self.requests
            .send(Request::Pause(paused, resumed))
            .expect("the IO thread is running");
        is_paused.recv().expect("the IO thread is running");
        resume
    }

    /// The way in for chunks to write.
    pub fn saves(&self) -> Saves {
        Saves {
            #[cfg(not(target_arch = "wasm32"))]
            limit_unloads: false,
            requests: self.requests.clone(),
            copies: self.copies.clone(),
        }
    }

    pub fn send(&self, request: Request) {
        #[cfg(not(target_arch = "wasm32"))]
        debug_assert!(!matches!(
            request,
            Request::Generated(_)
                | Request::EncodedSave(_)
                | Request::FindCaveSpider(..)
                | Request::Shutdown { .. }
        ));
        if self.requests.send(request).is_err() {
            error!("the chunk IO thread has stopped; a request was lost");
        }
    }

    /// Asks the IO thread to write everything it has been sent so far. The
    /// reply is false if chunks remain unsaved or a region sync failed.
    pub fn flush(&mut self) -> Receiver<bool> {
        let (done, flushed) = channel();
        self.send(Request::Flush(done));
        #[cfg(any(test, feature = "embedded"))]
        if let Some(driver) = self.inline() {
            driver.flush();
        }
        flushed
    }

    pub fn next_loaded(&self) -> Option<Loaded> {
        self.loaded.try_recv().ok().inspect(Self::dequeued)
    }

    fn dequeued(loaded: &Loaded) {
        if matches!(
            loaded,
            Loaded::Chunk {
                arrival: Arrival::Decorated,
                ..
            }
        ) {
            timing::PROMOTION.leave();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait_loaded(&self) -> Option<Loaded> {
        // Only pregen-bench waits here. Its normal error path joins the IO
        // thread, which would hang too if that thread has stalled.
        match self.loaded.recv_timeout(Duration::from_secs(300)) {
            Ok(loaded) => {
                Self::dequeued(&loaded);
                Some(loaded)
            }
            Err(RecvTimeoutError::Disconnected) => None,
            Err(RecvTimeoutError::Timeout) => {
                panic!("no chunk arrived for five minutes during pregeneration")
            }
        }
    }

    /// Gives the IO thread the remaining replies to save and waits for it.
    pub fn finish(self, time: i64) -> bool {
        match self.driver {
            #[cfg(not(target_arch = "wasm32"))]
            Driver::Benchmark => true,
            #[cfg(not(target_arch = "wasm32"))]
            Driver::Thread(thread) => {
                let _ = self.requests.send(Request::Shutdown {
                    inbox: self.loaded,
                    time,
                });
                thread.join().unwrap_or_else(|_| {
                    error!("the chunk IO thread panicked; recent changes may not be saved");
                    false
                })
            }
            #[cfg(any(test, feature = "embedded"))]
            Driver::Inline(driver) => driver.finish(self.loaded, time),
        }
    }
}

/// Wake the listener on unwind, including during startup and shutdown.
#[cfg(not(target_arch = "wasm32"))]
struct IoGuard(Dimension, tokio::sync::watch::Sender<bool>);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for IoGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            error!(
                dimension = self.0.id(),
                "chunk IO thread stopped unexpectedly, stopping server"
            );
            self.1.send_replace(true);
        }
    }
}

/// How the IO thread makes chunks the world doesn't have.
enum Generation {
    Quick(Quick),
    Staged(Box<Pipeline>),
}

impl Generation {
    fn new(terrain: Terrain, threads: usize, done: Sender<Request>) -> Self {
        match (terrain.staged(), terrain) {
            (Some(staged), _) => {
                Self::Staged(Box::new(Pipeline::new(Pool::start(staged, threads, done))))
            }
            (None, Terrain::Quick(quick)) => Self::Quick(quick),
            (None, _) => unreachable!("every other terrain is staged"),
        }
    }
}

/// A chunk waiting to be written, its stage if it isn't finished, and its
/// place among the copies if it is one.
struct Pending {
    chunk: Arc<Chunk>,
    time: i64,
    stage: Option<Stage>,
    copy: Option<Reserved>,
    #[cfg(not(target_arch = "wasm32"))]
    generation: u64,
    dispatched: bool,
}

// Bound background retries when the whole disk is unavailable.
const PROBE_REGIONS: usize = 4;

fn region_key(pos: ChunkPos) -> (i32, i32) {
    (pos.x >> 5, pos.z >> 5)
}

#[derive(Default)]
struct ParkedRegion {
    waiting: VecDeque<ChunkPos>,
    retry: Option<ChunkPos>,
}

// Failed saves stay in pending. Only their positions move between
// parked and the ordinary write queue, never the chunk payloads.
#[derive(Default)]
struct Outage {
    failed: HashMap<ChunkPos, usize>,
    causes: HashSet<String>,
    #[cfg(not(target_arch = "wasm32"))]
    started: Option<Instant>,
    #[cfg(not(target_arch = "wasm32"))]
    last_warning: Duration,
    held_bytes: usize,
    peak_bytes: usize,
    partials: HashSet<ChunkPos>,
    // Rotate probes so one damaged region cannot starve the others.
    regions: VecDeque<(i32, i32)>,
    parked: HashMap<(i32, i32), ParkedRegion>,
    waiting: Vec<ChunkPos>,
    failures: usize,
    aborted: bool,
    #[cfg(not(target_arch = "wasm32"))]
    retry_at: Option<Instant>,
}

impl Outage {
    /// What one dimension holds, for the log.
    fn held(&self, dimension: Dimension) -> String {
        let count = self.failed.len();
        format!(
            "{count} unsaved chunk{} from {} (roughly {:.1} MiB)",
            if count == 1 { "" } else { "s" },
            dimension.id(),
            // A few small chunks shouldn't read as nothing.
            (self.held_bytes as f64 / 1_048_576.).max(0.1),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn warn_if_due(&mut self, now: Instant, dimension: Dimension) {
        let elapsed = now.duration_since(*self.started.get_or_insert(now));
        if self.failed.is_empty() || elapsed < self.last_warning + Duration::from_secs(60) {
            return;
        }
        self.last_warning = elapsed;
        error!(
            "Chunk saves in {} have been failing for {} seconds. Holding {} in memory. Stopping the server before they are saved will lose these changes.",
            dimension.id(),
            elapsed.as_secs(),
            self.held(dimension),
        );
    }

    // A successful probe proves only that one chunk fitted. Let each
    // completed retry release the next, even with parallel encoders.
    fn retry_next(&mut self, region: (i32, i32), order: &mut VecDeque<ChunkPos>) {
        let parked = self.parked.get_mut(&region).unwrap();
        if let Some(pos) = parked.waiting.pop_front() {
            parked.retry = Some(pos);
            order.push_back(pos);
            timing::WRITES.enter();
        } else {
            self.parked.remove(&region);
        }
    }

    fn release_region(&mut self, region: (i32, i32), order: &mut VecDeque<ChunkPos>) {
        for pos in self.parked.remove(&region).unwrap().waiting {
            order.push_back(pos);
            timing::WRITES.enter();
        }
    }
}

struct Worker {
    outage: Option<Box<Outage>>,
    #[cfg(not(target_arch = "wasm32"))]
    offline: bool,
    #[cfg(not(target_arch = "wasm32"))]
    world: PathBuf,
    dimension: Dimension,
    /// The dimension's extent, which stored chunks are read with.
    height: Height,
    storage: RegionStorage,
    entities: EntityStorage,
    generation: Generation,
    /// Biome zoom seed for converting `--forceUpgrade` retrogen chunks.
    zoom_seed: i64,
    pending: HashMap<ChunkPos, Pending>,
    received: usize,
    /// Update a start once the chunk with its chest or spawner is on disk.
    placed_rooms: HashMap<ChunkPos, Vec<ChunkPos>>,
    /// Spawners whose chunks are still waiting to be written.
    cave_spawners: HashMap<ChunkPos, Vec<[i32; 3]>>,
    /// Pending writes not yet dispatched to workers, the next one first.
    order: VecDeque<ChunkPos>,
    /// Monotonic generation tag to discard superseded encoded saves.
    #[cfg(not(target_arch = "wasm32"))]
    next_write_gen: u64,
    /// Save jobs currently being serialised/compressed on worker threads.
    #[cfg(not(target_arch = "wasm32"))]
    in_flight_writes: usize,
    /// Finished chunks currently being pre-lit on worker threads.
    in_flight_prelights: usize,
    /// Sequence number for the next chunk handed off to pre-lighting.
    next_prelight_seq: u64,
    /// Next sequence number to promote, preserving handoff order so a chunk
    /// never overtakes an already handed-off neighbour.
    next_promote_seq: u64,
    /// Pre-lit chunks waiting for an earlier handoff to finish pre-lighting.
    ready_prelights: std::collections::BTreeMap<u64, (ChunkPos, Box<Chunk>)>,
    /// Reusable relighter when pre-lighting runs inline without worker threads.
    relighter: Option<glowberry_light::Relighter>,
    /// Requests received while waiting for in-flight saves during a flush.
    #[cfg(not(target_arch = "wasm32"))]
    deferred: VecDeque<Request>,
    /// Reusable buffer and compressor for inline chunk writes.
    #[cfg(not(target_arch = "wasm32"))]
    encode_buf: Vec<u8>,
    #[cfg(not(target_arch = "wasm32"))]
    compressor: Compressor,
    /// The copies of loaded chunks the game thread is waiting to see
    /// written, here and in the request channel.
    copies: Copies,
    /// Chunks written since the heap was last trimmed.
    written: usize,
    /// At most one failed border snapshot per dimension, retried on the next save.
    #[cfg(not(target_arch = "wasm32"))]
    retry_borders: Vec<LevelFile>,
    #[cfg(not(target_arch = "wasm32"))]
    unreadable: Vec<&'static str>,
    /// A full save waiting for the last pending player file.
    pending_save: Option<u64>,
    /// The latest snapshot waiting for a queued pass or a failed player write.
    pending_players: HashMap<u128, Box<PlayerWrite>>,
    /// Sticky through flush and shutdown, including writes of unloaded chunks.
    failed: bool,
    loaded: Sender<Loaded>,
}

impl Worker {
    #[cfg_attr(not(target_arch = "wasm32"), expect(clippy::too_many_arguments))]
    fn new(
        #[cfg(not(target_arch = "wasm32"))] world: PathBuf,
        dimension: Dimension,
        storage: RegionStorage,
        entities: EntityStorage,
        generation: Generation,
        zoom_seed: i64,
        copies: Copies,
        loaded: Sender<Loaded>,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let compression = disk_compression(&storage).unwrap_or_default();
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            world,
            dimension,
            height: dimension.height(),
            storage,
            entities,
            generation,
            zoom_seed,
            pending: HashMap::new(),
            received: 0,
            outage: None,
            #[cfg(not(target_arch = "wasm32"))]
            offline: false,
            placed_rooms: HashMap::new(),
            cave_spawners: HashMap::new(),
            order: VecDeque::new(),
            #[cfg(not(target_arch = "wasm32"))]
            next_write_gen: 0,
            #[cfg(not(target_arch = "wasm32"))]
            in_flight_writes: 0,
            in_flight_prelights: 0,
            next_prelight_seq: 0,
            next_promote_seq: 0,
            ready_prelights: std::collections::BTreeMap::new(),
            relighter: None,
            #[cfg(not(target_arch = "wasm32"))]
            deferred: VecDeque::new(),
            #[cfg(not(target_arch = "wasm32"))]
            encode_buf: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            compressor: Compressor::new(compression),
            copies,
            written: 0,
            #[cfg(not(target_arch = "wasm32"))]
            retry_borders: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            unreadable: Vec::new(),
            pending_players: HashMap::new(),
            pending_save: None,
            failed: false,
            loaded,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn run(mut self, requests: Receiver<Request>) -> bool {
        loop {
            if self.copies_come_first() {
                self.write_next();
                continue;
            }
            let request = if let Some(request) = self.deferred.pop_front() {
                request
            } else if !self.order.is_empty()
                || self.in_flight_writes > 0
                || self.in_flight_prelights > 0
            {
                match self.receive_while_busy(&requests) {
                    Ok(request) => request,
                    Err(TryRecvError::Empty) => {
                        self.dispatch_writes();
                        if self.in_flight_writes == 0 {
                            self.write_next();
                            self.advance();
                        }
                        continue;
                    }
                    Err(TryRecvError::Disconnected) => break,
                }
            } else if self.is_generating() || self.outage.is_some() {
                // Wake now and then to let go of partial chunks.
                match requests.recv_timeout(SWEEP_WAKE) {
                    Ok(request) => request,
                    Err(RecvTimeoutError::Timeout) => {
                        self.advance();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else if self.written >= TRIM_AFTER_WRITES {
                // Building a chunk's NBT churns through small allocations,
                // and a run of saves leaves the allocator holding the pages.
                // Hand them back once the run is over.
                match requests.recv_timeout(SAVE_SETTLE) {
                    Ok(request) => request,
                    Err(RecvTimeoutError::Timeout) => {
                        self.written = 0;
                        crate::memory::trim();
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
            match request {
                Request::Shutdown { inbox, time } => {
                    self.save_unclaimed(&requests, inbox, time);
                    break;
                }
                Request::Flush(done) => {
                    if let Generation::Staged(pipeline) = &mut self.generation
                        && pipeline.order == super::pipeline::Order::Rows
                    {
                        // All requested chunks have arrived. Turn dirty margins
                        // into writes before closing this square's interval.
                        pipeline.order = super::pipeline::Order::Live;
                        self.stop_generating(&requests);
                    }
                    let saved = self.retry_storage(None);
                    self.probe_regions(usize::MAX);
                    self.flush_writes(&requests);
                    if self.outage.is_some() {
                        self.advance();
                    } else {
                        self.release_if_idle();
                    }
                    self.finish_flush(done, saved);
                    continue;
                }
                other => {
                    // Hand finished chunks to the game before a later view can cancel
                    // them or another completion can overtake them.
                    self.handle(other);
                    self.advance();
                    self.dispatch_writes();
                }
            }
        }
        // No more reads or saves can arrive after shutdown. Keep the pool
        // encoding the backlog and put neighbouring writes together without
        // moving a save copy behind an unload.
        self.order
            .make_contiguous()
            .sort_unstable_by_key(|pos| (self.pending[pos].copy.is_none(), pos.x >> 5, pos.z >> 5));
        let queued = self.order.len();
        self.flush_writes(&requests);
        self.retry_shutdown_writes();
        self.storage.close_all();
        if queued > 0 {
            tracing::info!(chunks = queued, "finished saving chunks");
        }
        !self.failed
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn max_in_flight_writes(&self) -> usize {
        match &self.generation {
            Generation::Staged(pipeline) => (pipeline.max_threads() * 2).min(64),
            Generation::Quick(_) => 0,
        }
    }

    /// Poll only if we can use an idle moment to start a write. With no
    /// encoders the IO thread writes synchronously. Full encoders wake it
    /// through the request channel as soon as a slot becomes available.
    #[cfg(not(target_arch = "wasm32"))]
    fn receive_while_busy(&self, requests: &Receiver<Request>) -> Result<Request, TryRecvError> {
        if !self.order.is_empty()
            && (self.in_flight_writes == 0 || self.in_flight_writes < self.max_in_flight_writes())
        {
            requests.try_recv()
        } else {
            requests.recv().map_err(|_| TryRecvError::Disconnected)
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn dispatch_writes(&mut self) {
        let Some(compression) = disk_compression(&self.storage) else {
            return;
        };
        let max_in_flight = self.max_in_flight_writes();
        while self.in_flight_writes < max_in_flight {
            let Some(&pos) = self.order.front() else {
                break;
            };
            let has_rooms = self
                .pending
                .get(&pos)
                .is_some_and(|entry| storage::has_room_start(pos, &entry.chunk));
            if has_rooms {
                // Structure starts with distant pieces check progress on disk.
                self.write_next();
                continue;
            }
            self.order.pop_front();
            let entry = self
                .pending
                .get_mut(&pos)
                .expect("queued writes are pending");
            entry.dispatched = true;
            self.in_flight_writes += 1;
            let job = SaveJob {
                pos,
                generation: entry.generation,
                chunk: Arc::clone(&entry.chunk),
                time: entry.time,
                stage: entry.stage,
                compression,
            };
            if let Generation::Staged(pipeline) = &self.generation {
                pipeline.submit_save(job);
            }
        }
    }

    fn finish_flush(&mut self, done: Sender<bool>, mut saved: bool) {
        // A previous failure may have recovered during this flush.
        saved &= self.outage.as_ref().is_none_or(|o| o.failed.is_empty());
        #[cfg(not(target_arch = "wasm32"))]
        for result in [self.storage.sync(), self.entities.sync()] {
            if let Err(error) = result {
                tracing::error!(%error, "could not wait for chunks to reach the disk");
                self.failed = true;
                saved = false;
            }
        }
        let _ = done.send(saved);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn flush_writes(&mut self, requests: &Receiver<Request>) {
        loop {
            self.dispatch_writes();
            if self.in_flight_writes == 0 {
                if self.order.is_empty() {
                    break;
                }
                self.write_next();
                continue;
            }
            // Only wait for jobs already dispatched. Each completion still
            // occupies its normal encoder slot until the batch lands.
            let mut batch = smallvec::SmallVec::<[EncodedSave; 8]>::new();
            let count = self.in_flight_writes.min(batch.inline_size());
            while batch.len() < count {
                match requests.recv() {
                    Ok(Request::EncodedSave(done)) => batch.push(done),
                    Ok(Request::FindCaveSpider(spots, claim, reply)) => {
                        self.find_cave_spider(spots, claim, reply);
                    }
                    Ok(other) => self.deferred.push_back(other),
                    Err(_) => {
                        self.failed = true;
                        return;
                    }
                }
            }
            let saved = self.try_write_batch(&batch);
            for done in batch {
                self.complete_encoded(done, saved);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn try_write_batch(&mut self, batch: &[EncodedSave]) -> bool {
        if batch.len() < 2 || self.outage.is_some() {
            return false;
        }
        let mut chunks = smallvec::SmallVec::<[_; 8]>::new();
        for done in batch {
            let Ok(bytes) = &done.result else {
                return false;
            };
            if !self.is_current(done) {
                return false;
            }
            chunks.push((done.pos.x, done.pos.z, bytes.as_slice()));
        }
        let storage = &mut self.storage;
        #[cfg(any(test, feature = "embedded"))]
        let RegionStorage::Disk(storage) = storage else {
            unreachable!("only disk saves use encoders");
        };
        match timing::WRITE.measure(|| storage.try_write_new(&chunks)) {
            Ok(written) => written,
            // Each chunk is retried alone, which reports its own failure.
            Err(error) => {
                tracing::warn!("saving region batch: {error}. Retrying individually");
                false
            }
        }
    }

    fn save_unclaimed(&mut self, requests: &Receiver<Request>, inbox: Receiver<Loaded>, time: i64) {
        self.retry_storage(None);
        self.stop_generating(requests);
        for loaded in inbox.try_iter() {
            if let Loaded::Chunk {
                pos,
                mut chunk,
                arrival,
                ..
            } = loaded
                // The next start makes it again, with all it comes with.
                && arrival != Arrival::Whole
                && chunk.needs_saving(time)
            {
                let stage = (arrival == Arrival::Decorated).then_some(Stage::Decorated);
                self.queue_write(pos, chunk, time, stage, None);
            }
        }
    }

    fn is_generating(&self) -> bool {
        if self.in_flight_prelights > 0 {
            return true;
        }
        matches!(&self.generation, Generation::Staged(pipeline) if pipeline.is_busy())
    }

    /// Whether the copies are over their limit with one next in line to be
    /// written. That write goes ahead of the requests: the copies are
    /// memory the world wouldn't otherwise hold, a `save-all flush` keeps
    /// the game thread still until there is room for more, and while
    /// chunks generate their results keep the request channel busy for
    /// seconds on end.
    fn copies_come_first(&self) -> bool {
        self.copies.is_over_limit()
            && self
                .order
                .front()
                .and_then(|pos| self.pending.get(pos))
                .is_some_and(|entry| entry.copy.is_some())
    }

    /// The same queue receives the read failure before any replacement.
    /// A failed copy leaves the guard armed for the next write.
    #[cfg(not(target_arch = "wasm32"))]
    fn may_replace(&mut self, request: &Request) -> bool {
        if self.unreadable.is_empty() {
            return true;
        }
        let (file, level) = match request {
            Request::File(LevelFile::GameRules(_)) => ("data/minecraft/game_rules.dat", true),
            Request::File(LevelFile::Clocks(_)) => ("data/minecraft/world_clocks.dat", true),
            Request::File(LevelFile::Weather(_)) => ("data/minecraft/weather.dat", true),
            Request::SaveDimensionData(file, _) => (*file, false),
            Request::SavePortals(_) => (super::portals::FILE, false),
            _ => return true,
        };
        let Some(index) = self.unreadable.iter().position(|&path| path == file) else {
            return true;
        };
        let path = if level {
            self.world.join(file)
        } else {
            self.dimension.folder(&self.world).join(file)
        };
        if !crate::files::keep_copy(&path) {
            return false;
        }
        self.unreadable.swap_remove(index);
        true
    }

    fn retry_players(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.pending_players.retain(|&uuid, write| {
            if !self.entities.attempted(write) {
                return true;
            }
            if let Err(e) = write.data.write(&self.world, uuid) {
                if write.pending.take().is_some() {
                    error!(uuid = %uuid::Uuid::from_u128(uuid), "saving pending player data: {e}");
                }
                self.failed = true;
                return true;
            }
            self.entities.player_saved(uuid, write);
            false
        });
        if self.pending_players.is_empty() {
            self.pending_players.shrink_to_fit();
            if let Some(save) = self.pending_save.take() {
                self.entities.reached(save);
                self.failed |= !self.entities.retry();
            }
        }
    }

    fn retry_chunks(&mut self) {
        if let Some(outage) = &mut self.outage {
            while let Some(region) = outage.regions.pop_front() {
                outage.release_region(region, &mut self.order);
            }
        }
    }

    fn retry_shutdown_writes(&mut self) {
        self.retry_chunks();
        while !self.order.is_empty() {
            self.write_next();
        }
        if let Some(outage) = &self.outage {
            if outage.failed.is_empty() {
                tracing::info!(
                    failures = outage.failures,
                    peak_bytes = outage.peak_bytes,
                    "Saved all chunks from {} that had failed to save, at shutdown",
                    self.dimension.id()
                );
            } else {
                error!(
                    "Could not save {} at shutdown. These changes are lost.",
                    outage.held(self.dimension)
                );
            }
        }
    }

    fn probe_chunks(&mut self) {
        self.probe_regions(PROBE_REGIONS);
    }

    // Probe distinct region files. A failed probe rejoins the tail of
    // its region too, since an external chunk file can fail on its own.
    fn probe_regions(&mut self, limit: usize) {
        let Some(outage) = &mut self.outage else {
            return;
        };
        if outage.aborted || outage.regions.is_empty() {
            return;
        }
        debug!(
            held_chunks = outage.failed.len(),
            held_bytes = outage.held_bytes,
            "probing chunk storage"
        );
        #[cfg(not(target_arch = "wasm32"))]
        {
            outage.retry_at = Some(Instant::now() + Duration::from_secs(10));
        }
        for _ in 0..outage.regions.len().min(limit) {
            let outage = self.outage.as_mut().unwrap();
            let region = outage.regions.pop_front().unwrap();
            let pos = outage
                .parked
                .get_mut(&region)
                .unwrap()
                .waiting
                .pop_front()
                .unwrap();
            self.order.push_front(pos);
            timing::WRITES.enter();
            self.write_next();
            let outage = self.outage.as_mut().unwrap();
            if !outage.failed.contains_key(&pos) {
                outage.retry_next(region, &mut self.order);
            } else {
                outage.regions.push_back(region);
                #[cfg(not(target_arch = "wasm32"))]
                if self.offline && !outage.partials.is_empty() {
                    // Offline callers wait for every requested position.
                    error!(
                        unsaved = outage.failed.len(),
                        held_bytes = outage.held_bytes,
                        "stopping offline generation after partial chunk retry failed"
                    );
                    outage.aborted = true;
                    for pos in outage.waiting.drain(..) {
                        let _ = self.loaded.send(Loaded::Failed(pos));
                    }
                    break;
                }
            }
        }
    }

    fn paused(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(outage) = &self.outage
            && ((self.offline && !outage.partials.is_empty())
                || outage.retry_at.is_some_and(|at| Instant::now() >= at))
        {
            self.probe_chunks();
        }
        let outage = self.outage.as_mut().unwrap();
        #[cfg(not(target_arch = "wasm32"))]
        outage.warn_if_due(Instant::now(), self.dimension);
        if !outage.partials.is_empty() {
            return true;
        }
        let waiting = std::mem::take(&mut outage.waiting);
        if outage.failed.is_empty() {
            tracing::info!(
                failures = outage.failures,
                peak_bytes = outage.peak_bytes,
                "Saved all chunks from {} that had failed to save",
                self.dimension.id()
            );
            self.outage = None;
            self.copies.0.retrying.store(false, Ordering::Release);
        }
        for pos in waiting {
            self.handle(Request::Load(pos, Vec::new()));
        }
        false
    }

    fn retry_storage(&mut self, save: Option<u64>) -> bool {
        self.retry_players();
        if let Some(save) = save {
            if self.pending_players.is_empty() {
                self.entities.reached(save);
            } else {
                self.pending_save = Some(save);
            }
        }
        let saved = self.entities.retry();
        self.failed |= !saved;
        saved
    }

    fn handle(&mut self, request: Request) {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.may_replace(&request) {
            self.failed = true;
            return;
        }
        // Files held in memory can't fail to write.
        #[cfg(any(test, feature = "embedded"))]
        if let Request::SavePlayer { uuid, data, .. } = &request
            && self.storage.memory().is_some()
        {
            self.entities.player_saved(*uuid, data);
        }
        #[cfg(any(test, feature = "embedded"))]
        let request = match self.storage.handle_file(request, &self.loaded) {
            Some(request) => request,
            None => return,
        };
        match request {
            #[cfg(not(target_arch = "wasm32"))]
            Request::Offline => self.offline = true,
            #[cfg(not(target_arch = "wasm32"))]
            Request::BenchmarkRows => {
                if let Generation::Staged(pipeline) = &mut self.generation {
                    pipeline.order = super::pipeline::Order::Rows;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::OrderedBatch(positions) => {
                // Make every dependency known before the first pump.
                if let Generation::Staged(pipeline) = &mut self.generation {
                    pipeline.order = super::pipeline::Order::Ordered;
                }
                for pos in positions {
                    self.handle(Request::Load(pos, Vec::new()));
                }
            }
            Request::MapWork(work) => match (&self.generation, work) {
                (Generation::Staged(pipeline), work) => pipeline.map_work(work),
                (Generation::Quick(quick), maps::Work::Biome(search)) => {
                    search.uniform(quick.biome());
                }
                (Generation::Quick(quick), maps::Work::Structure(layout)) => {
                    layout.run(|plan, seed| quick.lay_out(plan, seed));
                }
                _ => {}
            },
            Request::InspectMap(mut search, pos) => {
                // Unloaded, spent starts go straight back to the next cell.
                // A live chunk may have changed since its last save.
                if self.busy_chunk(pos) {
                    search.saved(pos);
                    return;
                }
                match self.read_map_chunk(pos) {
                    Ok(None) => search.query.assemble = Some(pos),
                    Ok(Some(mut data)) => {
                        if map_start(&mut data, search.query.target).is_some() {
                            search.saved(pos);
                            return;
                        }
                    }
                    Err(error) => error!(?pos, %error, "cannot check map destination"),
                }
                if let Generation::Staged(pipeline) = &self.generation {
                    pipeline.map_work(maps::Work::Locate(search));
                }
            }
            Request::MapReference(candidate, target, reply) => {
                let result = self
                    .map_reference(&candidate, target)
                    .unwrap_or_else(|error| {
                        error!(?candidate.pos, %error, "cannot check map destination");
                        maps::Reference::Taken
                    });
                let _ = reply.send(result);
            }
            Request::CheckLodestone(at) => {
                let pos = ChunkPos::of_block(at);
                let partials = match &self.generation {
                    Generation::Staged(pipeline) => Some(pipeline.as_ref()),
                    Generation::Quick(_) => None,
                };
                let found = read(
                    &mut self.storage,
                    &self.pending,
                    partials,
                    self.zoom_seed,
                    pos,
                    self.height,
                    &timing::READS,
                )
                .ok()
                .map(|chunk| {
                    chunk.is_some_and(|c| {
                        c.block((at.x & 15) as usize, at.y, (at.z & 15) as usize)
                            == glowberry_data::block::LODESTONE
                    })
                });
                let _ = self.loaded.send(Loaded::Lodestone(at, found));
            }
            Request::FindPoints(batch) => {
                let partials = match &self.generation {
                    Generation::Staged(pipeline) => Some(pipeline.as_ref()),
                    Generation::Quick(_) => None,
                };
                batch.run(|pos| {
                    read(
                        &mut self.storage,
                        &self.pending,
                        partials,
                        self.zoom_seed,
                        pos,
                        self.height,
                        &timing::READS,
                    )
                    .ok()
                    .flatten()
                });
            }
            Request::Load(pos, diagonals) => {
                if let Some(loaded) = self.load(pos) {
                    self.failed |= matches!(
                        loaded,
                        Loaded::Failed(_)
                            | Loaded::Chunk {
                                entities: Err(_),
                                ..
                            }
                    );
                    // The game thread only goes away at shutdown.
                    let _ = self.loaded.send(loaded);
                } else if let Generation::Staged(pipeline) = &mut self.generation {
                    for (corner, faces) in diagonals {
                        pipeline.remember_border(corner, faces);
                    }
                }
            }
            Request::Unloaded(positions) => {
                if let Generation::Staged(pipeline) = &mut self.generation {
                    for pos in positions {
                        pipeline.released(pos);
                    }
                }
            }
            Request::Views(views) => {
                if let Some(outage) = &mut self.outage {
                    outage.waiting.retain(|&pos| {
                        if views.iter().any(|v| v.contains(pos)) {
                            return true;
                        }
                        let _ = self.loaded.send(Loaded::Cancelled(pos));
                        false
                    });
                }
                if let Generation::Staged(pipeline) = &mut self.generation {
                    if self.outage.is_some() {
                        pipeline.trim_borders(&views);
                    }
                    pipeline.set_views(views, |pos| {
                        let _ = self.loaded.send(Loaded::Cancelled(pos));
                    });
                }
            }
            Request::Save {
                pos,
                chunk,
                time,
                copy,
            } => {
                self.received = self.received.wrapping_add(1);
                timing::SAVES.leave();
                self.queue_write(pos, chunk, time, None, copy);
            }
            Request::SaveEntities(pos, write) => {
                self.failed |= !self.entities.save(pos, *write);
            }
            Request::ProbeEntities(pos, reply) => {
                let _ = reply.send(self.entities.readable(pos));
            }
            Request::BeginEntities(live, pass) => self.entities.begin(live, pass),
            Request::EndEntities(files) => {
                self.failed |= !self.entities.end();
                if let Some(files) = files {
                    let _ = files.send(Request::RetryPlayers);
                } else {
                    self.retry_players();
                }
            }
            #[cfg(unix)]
            Request::CheckDiskSpace => {
                if let Ok(space) = rustix::fs::statvfs(&self.world)
                    && space.f_bavail.saturating_mul(space.f_frsize) < 64 * 1024 * 1024
                {
                    tracing::warn!("Low disk space! The world might not save.");
                    let _ = self.loaded.send(Loaded::LowDiskSpace);
                }
            }
            Request::RetryPlayers => self.retry_players(),
            Request::EntitiesSaved(save) => {
                self.retry_storage(Some(save));
                self.probe_chunks();
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::Protect(file) => self.unreadable.push(file),
            #[cfg(not(target_arch = "wasm32"))]
            Request::File(file) => {
                if matches!(file, LevelFile::Level(_)) {
                    self.retry_borders
                        .retain(|pending| !pending.write(&self.world));
                }
                if let LevelFile::SavedData(path, _) = &file {
                    self.retry_borders.retain(
                        |pending| !matches!(pending, LevelFile::SavedData(old, _) if old == path),
                    );
                }
                if !file.write(&self.world) {
                    self.failed = true;
                    if matches!(file, LevelFile::SavedData(..)) {
                        self.retry_borders.push(file);
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::SaveDimensionData(file, data) => {
                let path = self.dimension.folder(&self.world).join(file);
                if let Err(error) = glowberry_anvil::world_state::write_saved_data(
                    &path,
                    &data,
                    glowberry_data::WORLD_VERSION,
                ) {
                    self.failed = true;
                    error!(%error, file, "saving dimension data");
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::SavePortals(blocks) => {
                self.failed |= !super::portals::write(&self.world, self.dimension, blocks);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::RemoveMapFrame(id, pos) => {
                if let Some(file) =
                    maps::read(&self.world, id).and_then(|map| map.without_frame(id, pos))
                {
                    self.failed |= !file.write(&self.world);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::Structures(errand) => errand.run(&*self.world),
            #[cfg(not(target_arch = "wasm32"))]
            Request::LoadMap(id) => {
                let _ = self
                    .loaded
                    .send(Loaded::Map(id, maps::read(&self.world, id)));
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::LoadPlayer { conn, uuid } => {
                let data = match self.pending_players.get(&uuid) {
                    Some(pending) => Ok(Some(pending.data.clone())),
                    None => super::dimension::pack::read_player(&self.world, uuid),
                };
                let statistics = Statistics::read(&self.world, uuid);
                let advancements = Box::new(crate::advancements::Saved::read(&self.world, uuid));
                let _ = self.loaded.send(Loaded::Player(PlayerRead {
                    conn,
                    waiting_for_bed: false,
                    data,
                    statistics,
                    advancements,
                }));
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::SavePlayer {
                uuid,
                mut data,
                statistics,
                advancements,
            } => {
                if let Err(e) = advancements.write(&self.world, uuid) {
                    self.failed = true;
                    error!(uuid=%uuid::Uuid::from_u128(uuid),"saving advancements: {e}");
                }
                if let Err(e) = statistics.write(&self.world, uuid) {
                    self.failed = true;
                    error!(uuid = %uuid::Uuid::from_u128(uuid), "saving player statistics: {e}");
                }
                // A pending snapshot is also what an immediate rejoin reads.
                // Superseding a snapshot must not overtake its handovers.
                if let Some(older) = self.pending_players.get(&uuid) {
                    for (wait, &previous) in data.waits.iter_mut().zip(&older.waits) {
                        *wait = (*wait).max(previous);
                    }
                }
                if !self.entities.attempted(&data) {
                    self.pending_players.insert(uuid, data);
                    return;
                }
                match data.data.write(&self.world, uuid) {
                    Ok(()) => {
                        self.pending_players.remove(&uuid);
                        self.entities.player_saved(uuid, &data);
                        self.retry_players();
                    }
                    Err(e) => {
                        self.failed = true;
                        data.pending = None;
                        self.pending_players.insert(uuid, data);
                        error!(uuid = %uuid::Uuid::from_u128(uuid), "saving player data: {e}");
                    }
                }
            }
            #[cfg(target_arch = "wasm32")]
            Request::File(_)
            | Request::LoadMap(_)
            | Request::Structures(_)
            | Request::RemoveMapFrame(..)
            | Request::SaveDimensionData(..)
            | Request::SavePortals(_)
            | Request::LoadPlayer { .. }
            | Request::SavePlayer { .. } => {
                unreachable!("file requests handled by in-memory storage")
            }
            Request::Generated(done) => self.generated(done),
            #[cfg(not(target_arch = "wasm32"))]
            Request::EncodedSave(done) => self.finish_encoded(done),
            Request::Prelit(pos, seq, region, border) => {
                self.in_flight_prelights -= 1;
                let chunk = match &mut self.generation {
                    Generation::Staged(pipeline) => pipeline.return_prelight(pos, *region, border),
                    Generation::Quick(_) => unreachable!(),
                };
                self.finish_prelight(seq, pos, chunk);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::FindCaveSpider(spots, claim, reply) => {
                self.find_cave_spider(spots, claim, reply)
            }
            Request::Flush(done) => {
                let saved = self.retry_storage(None);
                self.probe_regions(usize::MAX);
                while !self.order.is_empty() {
                    self.write_next();
                }
                self.finish_flush(done, saved);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Request::Shutdown { .. } => unreachable!("handled by run"),
            #[cfg(test)]
            Request::Crash => panic!("injected IO panic"),
            #[cfg(test)]
            Request::Pause(paused, resume) => {
                let _ = paused.send(());
                let _ = resume.recv();
            }
        }
    }

    fn generated(&mut self, mut done: Done) {
        timing::RESULTS.leave();
        if let Done::Decorated {
            centre, decoration, ..
        } = &mut done
        {
            if !decoration.room_starts.is_empty() {
                self.placed_rooms
                    .insert(*centre, std::mem::take(&mut decoration.room_starts));
            }
            if !decoration.cave_spawners.is_empty() {
                self.cave_spawners
                    .insert(*centre, std::mem::take(&mut decoration.cave_spawners));
            }
        }
        if let Generation::Staged(pipeline) = &mut self.generation {
            pipeline.done(done);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn find_cave_spider(
        &mut self,
        spots: Vec<[i32; 3]>,
        claim: Option<[i32; 3]>,
        reply: Sender<bool>,
    ) {
        let _ = reply.send(self.claim_spawner(spots, claim));
    }

    fn claim_spawner(&mut self, spots: Vec<[i32; 3]>, claim: Option<[i32; 3]>) -> bool {
        let mut chunks = SavedRoomChunks::new(&mut self.storage, &mut self.failed);
        let found = spots.into_iter().any(|at| {
            let pos = storage::spawner_chunk(at);
            self.cave_spawners
                .get(&pos)
                .is_some_and(|spawners| spawners.contains(&at))
                || if let Some(entry) = self.pending.get(&pos) {
                    storage::cave_spider_spawner(&entry.chunk, at)
                } else {
                    chunks
                        .get(pos)
                        .is_some_and(|data| storage::saved_cave_spider_spawner(data, at))
                }
        });
        if !found && let Some(at) = claim {
            self.cave_spawners
                .entry(storage::spawner_chunk(at))
                .or_default()
                .push(at);
        }
        found
    }

    /// Queues a chunk to write. A chunk already waiting at `pos` is older
    /// and gives way, keeping its turn. A copy goes ahead of the chunks that
    /// have left the world: it is extra memory until it is written, and the
    /// game thread may be waiting for it.
    fn queue_write(
        &mut self,
        pos: ChunkPos,
        chunk: Box<Chunk>,
        time: i64,
        stage: Option<Stage>,
        copy: Option<Reserved>,
    ) {
        if stage.is_none()
            && let Generation::Staged(pipeline) = &mut self.generation
        {
            pipeline.saving_full(pos);
        }
        if let Some(outage) = &mut self.outage
            && let Some(parked) = outage.parked.get_mut(&region_key(pos))
            && let Some(index) = parked.waiting.iter().position(|&at| at == pos)
        {
            parked.waiting.swap_remove_back(index);
            if parked.waiting.is_empty() && parked.retry.is_none() {
                outage.parked.remove(&region_key(pos));
                outage.regions.retain(|&region| region != region_key(pos));
            }
            // A parked save has already given up its place in the queue.
            self.pending.remove(&pos);
        }
        let is_copy = copy.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        let generation = {
            let current = self.next_write_gen;
            self.next_write_gen += 1;
            current
        };
        let entry = Pending {
            chunk: Arc::from(chunk),
            time,
            stage,
            copy,
            #[cfg(not(target_arch = "wasm32"))]
            generation,
            dispatched: false,
        };
        match self.pending.insert(pos, entry) {
            None => {
                timing::WRITES.enter();
                if is_copy {
                    self.order.push_front(pos);
                } else {
                    self.order.push_back(pos);
                }
            }
            Some(old) if old.dispatched => {
                // Previous generation was already popped from `order` and sent to a worker;
                // enqueue the new generation while the stale worker result will be discarded.
                if is_copy {
                    self.order.push_front(pos);
                } else {
                    self.order.push_back(pos);
                }
            }
            Some(_) => {}
        }
    }

    /// Moves generation along: starts the jobs that can run, hands the
    /// game what is finished and saves or drops partial chunks no longer
    /// needed.
    fn advance(&mut self) {
        if self.outage.is_some() && self.paused() {
            return;
        }
        loop {
            let Generation::Staged(pipeline) = &mut self.generation else {
                return;
            };
            let (storage, pending, zoom_seed, height) = (
                &mut self.storage,
                &self.pending,
                self.zoom_seed,
                self.height,
            );
            let mut finished = timing::COORDINATION.measure(|| {
                pipeline.pump(&mut |pos| {
                    stored(storage, pending, zoom_seed, pos, height).unwrap_or_else(|()| {
                        self.failed = true;
                        Stored::Full
                    })
                })
            });
            for (pos, region, borders) in &mut finished {
                let pos = *pos;
                for (index, wall) in super::pipeline::around(pos, 1).enumerate() {
                    if region[index].is_some() || borders[index].is_some() {
                        continue;
                    }
                    let dx = wall.x - pos.x;
                    let dz = wall.z - pos.z;
                    let cardinal = dx == 0 || dz == 0;
                    if cardinal {
                        // A loaded wall settles directly before population.
                        if pipeline.handed_off(wall) {
                            continue;
                        }
                    } else if region[3 + index % 3].is_none() && region[1 + index / 3 * 3].is_none()
                    {
                        // A diagonal can only reach the centre through a
                        // partial in its row or column during pre-lighting.
                        continue;
                    }
                    let queued = pending.get(&wall).filter(|entry| entry.stage.is_none());
                    if !cardinal && queued.is_none() && pipeline.unsaved(wall) {
                        continue;
                    }
                    let centre = region[4].as_mut().unwrap();
                    let light = super::population::PopulationLight::needs_border(centre, dx, dz);
                    if let Some(entry) = queued {
                        if cardinal {
                            centre.remember_support(pos, |other| {
                                (other == wall).then_some(&entry.chunk)
                            });
                        }
                        if light && entry.chunk.light.has_levels() {
                            borders[index] = Some(Arc::new(glowberry_light::BorderFaces::saved(
                                &*entry.chunk,
                                height,
                                super::population::PopulationLight::border_sections(centre),
                            )));
                        }
                    } else if cardinal || light {
                        match remember_saved_wall(storage, centre, pos, wall, light) {
                            Ok(border) => borders[index] = border.map(Arc::new),
                            Err(error) => {
                                self.failed = true;
                                log_load_failure(wall, &error);
                            }
                        }
                    }
                }
            }
            let mut ran_inline = false;
            for (pos, mut region, borders) in finished {
                // A partial may still be queued from before generation resumed.
                if let Some(old) = self.pending.remove(&pos) {
                    timing::WRITES.leave();
                    if !old.dispatched {
                        self.order.retain(|&queued| queued != pos);
                    }
                }
                let seq = self.next_prelight_seq;
                self.next_prelight_seq += 1;
                let needs_light = !region[4].as_ref().unwrap().light.is_lit();
                if let Generation::Staged(pipeline) = &self.generation
                    && pipeline.prelight
                    && needs_light
                {
                    self.in_flight_prelights += 1;
                    pipeline.submit_prelight(pos, seq, region, borders);
                    continue;
                }
                let centre_border = if needs_light {
                    Some(Arc::new(super::generation::prelight_region(
                        &mut region,
                        &borders,
                        &mut self.relighter,
                    )))
                } else {
                    None
                };
                let chunk = match &mut self.generation {
                    Generation::Staged(pipeline) => {
                        pipeline.return_prelight(pos, *region, centre_border)
                    }
                    Generation::Quick(_) => unreachable!(),
                };
                self.finish_prelight(seq, pos, chunk);
                ran_inline = true;
            }
            if !ran_inline {
                let partials = timing::COORDINATION.measure(|| match &mut self.generation {
                    Generation::Staged(pipeline) => pipeline.sweep(),
                    Generation::Quick(_) => Vec::new(),
                });
                for (pos, chunk, stage) in partials {
                    self.queue_write(pos, chunk, 0, Some(stage), None);
                }
                break;
            }
        }
        self.release_if_idle();
    }

    fn release_if_idle(&self) {
        if self.pending.is_empty()
            && self.copies.0.generating.load(Ordering::Relaxed)
            && !self.is_generating()
            && matches!(&self.generation, Generation::Staged(p) if p.slots_len() == 0)
        {
            // Promotion can retire the final pending partial without a write.
            self.copies
                .0
                .settled
                .store(self.received, Ordering::Release);
            self.copies.0.generating.store(false, Ordering::Release);
        }
    }

    fn finish_prelight(&mut self, seq: u64, pos: ChunkPos, chunk: Box<Chunk>) {
        if seq == self.next_promote_seq {
            self.promote_chunk(pos, chunk);
            self.next_promote_seq += 1;
            while let Some((pos, chunk)) = self.ready_prelights.remove(&self.next_promote_seq) {
                self.promote_chunk(pos, chunk);
                self.next_promote_seq += 1;
            }
        } else {
            self.ready_prelights.insert(seq, (pos, chunk));
        }
    }

    fn promote_chunk(&mut self, pos: ChunkPos, mut chunk: Box<Chunk>) {
        chunk.compact_biomes();
        chunk.dirty = true;
        let entities = timing::READS.measure(|| self.entities.load(pos, None));
        self.failed |= entities.is_err();
        let loaded = Loaded::Chunk {
            pos,
            chunk,
            entities,
            arrival: Arrival::Decorated,
        };
        timing::PROMOTION.enter();
        let _ = self.loaded.send(loaded);
    }

    /// Lets the jobs under way finish, then saves every partial chunk that
    /// can't be generated again.
    fn stop_generating(&mut self, requests: &Receiver<Request>) {
        let Generation::Staged(pipeline) = &mut self.generation else {
            return;
        };
        pipeline.abandon();
        #[cfg(target_arch = "wasm32")]
        {
            let _ = requests;
            assert!(
                !self.is_generating(),
                "inline generation has no jobs in flight"
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut deferred = std::mem::take(&mut self.deferred);
            while !deferred.is_empty() || self.is_generating() {
                let Some(request) = deferred.pop_front().or_else(|| requests.recv().ok()) else {
                    break;
                };
                match request {
                    Request::Generated(done) => self.generated(done),
                    Request::EncodedSave(done) => self.finish_encoded(done),
                    Request::Prelit(pos, seq, region, border) => {
                        self.in_flight_prelights -= 1;
                        let chunk = match &mut self.generation {
                            Generation::Staged(pipeline) => {
                                pipeline.return_prelight(pos, *region, border)
                            }
                            Generation::Quick(_) => unreachable!(),
                        };
                        self.finish_prelight(seq, pos, chunk);
                    }
                    Request::FindCaveSpider(spots, claim, reply) => {
                        self.find_cave_spider(spots, claim, reply)
                    }
                    other => self.deferred.push_back(other),
                }
            }
        }
        let Generation::Staged(pipeline) = &mut self.generation else {
            return;
        };
        let partial = pipeline.sweep();
        for (pos, chunk, stage) in partial {
            self.queue_write(pos, chunk, 0, Some(stage), None);
        }
    }

    /// The chunk from disk, or `None` if it is being generated.
    fn load(&mut self, pos: ChunkPos) -> Option<Loaded> {
        if let Generation::Staged(pipeline) = &mut self.generation
            && (pipeline.has_partial(pos)
                || self.outage.as_ref().is_some_and(|o| !o.partials.is_empty())
                    && self.pending.get(&pos).is_some_and(|p| p.stage.is_some()))
        {
            if let Some(outage) = &mut self.outage
                && !outage.partials.is_empty()
            {
                if outage.aborted {
                    return Some(Loaded::Failed(pos));
                }
                outage.waiting.push(pos);
            } else {
                pipeline.want(pos, Stored::Absent);
            }
            return None;
        }
        let partials = match &self.generation {
            Generation::Staged(pipeline) => Some(pipeline.as_ref()),
            Generation::Quick(_) => None,
        };
        let mut result = read(
            &mut self.storage,
            &self.pending,
            partials,
            self.zoom_seed,
            pos,
            self.height,
            &timing::READS,
        );
        if let Ok(Some(chunk)) = &mut result {
            // A vanilla import has no extent marker. Its saved light may
            // predate a change to the type, even in a finished chunk.
            #[cfg(not(target_arch = "wasm32"))]
            if !Dimension::ALL.contains(&self.dimension) && chunk.light.is_lit() {
                let sky = (0..self.height.light_sections()).any(|i| {
                    chunk
                        .light
                        .saved_layer(glowberry_light::Channel::Sky, i)
                        .is_some()
                });
                if sky != self.height.sky {
                    chunk.light = glowberry_light::ChunkLight::new(self.height);
                }
            }
            storage::finish_generated_rooms(
                chunk,
                saved_rooms(&mut self.storage, &mut self.failed),
            );
            if let Some(saved) = &mut chunk.retained {
                chunk.dirty |= self.finish_saved_ruins(pos, &mut saved.extra);
            }
        }
        if let Generation::Staged(pipeline) = &mut self.generation {
            let stored = match result {
                Err(()) => return Some(Loaded::Failed(pos)),
                Ok(None) if pipeline.handed_off(pos) => return Some(Loaded::Failed(pos)),
                Ok(None) => Stored::Absent,
                Ok(Some(chunk)) => match storage::status(&chunk) {
                    Status::Full => {
                        pipeline.loaded(pos);
                        return Some(self.saved_chunk(pos, chunk));
                    }
                    _ if pipeline.handed_off(pos) => return Some(Loaded::Failed(pos)),
                    status => for_generation(chunk, status),
                },
            };
            if let Some(outage) = &mut self.outage
                && !outage.partials.is_empty()
            {
                if outage.aborted {
                    return Some(Loaded::Failed(pos));
                }
                outage.waiting.push(pos);
            } else {
                // Publish before a cancellation or promotion can make the game
                // think that the last request has left this dimension.
                if !self.copies.0.generating.load(Ordering::Relaxed) {
                    self.copies.0.generating.store(true, Ordering::Release);
                }
                pipeline.want(pos, stored);
            }
            return None;
        }
        match result {
            Ok(Some(chunk)) => {
                if chunk.retained.as_ref().is_some_and(|r| !r.is_full()) {
                    debug!(
                        x = pos.x,
                        z = pos.z,
                        "showing a chunk vanilla hasn't finished generating"
                    );
                }
                Some(self.saved_chunk(pos, chunk))
            }
            Ok(None) => {
                let Generation::Quick(quick) = &self.generation else {
                    unreachable!("staged generation is handled above")
                };
                let mut saved = Vec::new();
                let ids = matches!(quick, Quick::Debug(_)).then_some(&mut saved);
                let entities = timing::READS.measure(|| self.entities.load(pos, ids));
                let mut chunk = quick.generate(pos, &saved);
                chunk.dirty = true;
                Some(Loaded::Chunk {
                    pos,
                    chunk: Box::new(chunk),
                    entities,
                    arrival: Arrival::Whole,
                })
            }
            Err(()) => Some(Loaded::Failed(pos)),
        }
    }

    fn saved_chunk(&mut self, pos: ChunkPos, mut chunk: Box<Chunk>) -> Loaded {
        chunk.compact_biomes();
        Loaded::Chunk {
            pos,
            chunk,
            entities: timing::READS.measure(|| self.entities.load(pos, None)),
            arrival: Arrival::Saved,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn is_current(&self, done: &EncodedSave) -> bool {
        self.pending
            .get(&done.pos)
            .is_some_and(|entry| entry.generation == done.generation)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn finish_encoded(&mut self, done: EncodedSave) {
        self.complete_encoded(done, false);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn complete_encoded(&mut self, done: EncodedSave, saved: bool) {
        self.in_flight_writes -= 1;
        if !self.is_current(&done) {
            return;
        }
        let entry = self
            .pending
            .remove(&done.pos)
            .expect("checked pending above");
        timing::WRITES.leave();
        debug!(partial = entry.stage.is_some(), "chunk write");
        self.written += 1;
        let result = done.result.and_then(|bytes| {
            if saved {
                return Ok(());
            }
            write_compressed_region(&mut self.storage, done.pos, &bytes).map_err(|e| e.to_string())
        });
        self.after_write(done.pos, entry, result);
    }

    fn write_next(&mut self) {
        let Some(pos) = self.order.pop_front() else {
            return;
        };
        timing::WRITES.leave();
        // A copy keeps its place until it is on disk.
        let entry = self
            .pending
            .remove(&pos)
            .expect("queued writes are pending");
        debug!(partial = entry.stage.is_some(), "chunk write");
        self.written += 1;
        let result = if storage::has_room_start(pos, &entry.chunk) {
            let mut data = timing::SERIALISE.measure(|| match entry.stage {
                None => storage::save(pos, &entry.chunk, entry.time),
                Some(stage) => storage::save_generating(pos, &entry.chunk, stage, entry.time),
            });
            // The game thread may have loaded the start before a distant room finished.
            self.finish_saved_structures(pos, &mut data);
            timing::SERIALISE
                .measure(|| data.to_bytes())
                .and_then(|bytes| {
                    #[cfg(target_arch = "wasm32")]
                    {
                        write_region(&mut self.storage, pos, &bytes)
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        write_region_with(&mut self.storage, &mut self.compressor, pos, &bytes)
                    }
                })
                .map_err(|e| e.to_string())
        } else {
            #[cfg(target_arch = "wasm32")]
            {
                let mut buf = Vec::new();
                timing::SERIALISE
                    .measure(|| {
                        storage::save_bytes(pos, &entry.chunk, entry.stage, entry.time, &mut buf)
                    })
                    .and_then(|()| write_region(&mut self.storage, pos, &buf))
                    .map_err(|e| e.to_string())
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                timing::SERIALISE
                    .measure(|| {
                        storage::save_bytes(
                            pos,
                            &entry.chunk,
                            entry.stage,
                            entry.time,
                            &mut self.encode_buf,
                        )
                    })
                    .and_then(|()| {
                        write_region_with(
                            &mut self.storage,
                            &mut self.compressor,
                            pos,
                            &self.encode_buf,
                        )
                    })
                    .map_err(|e| e.to_string())
            }
        };
        self.after_write(pos, entry, result);
    }

    fn after_write(&mut self, pos: ChunkPos, mut entry: Pending, result: Result<(), String>) {
        let stage = entry.stage;
        match result {
            Ok(()) => {
                if let Some(outage) = &mut self.outage {
                    outage.held_bytes -= outage.failed.remove(&pos).unwrap_or(0);
                    outage.partials.remove(&pos);
                    let region = region_key(pos);
                    if outage
                        .parked
                        .get(&region)
                        .is_some_and(|p| p.retry == Some(pos))
                    {
                        outage.retry_next(region, &mut self.order);
                    }
                }
                if stage.is_none()
                    && let Generation::Staged(pipeline) = &mut self.generation
                {
                    pipeline.full_saved(pos);
                }
                if stage != Some(Stage::Terrain) {
                    self.cave_spawners.remove(&pos);
                }
                if stage != Some(Stage::Terrain)
                    && let Some(roots) = self.placed_rooms.remove(&pos)
                {
                    for root in roots {
                        if root != pos
                            && let Err(e) = self.refresh_rooms(root)
                        {
                            self.failed = true;
                            error!(x = root.x, z = root.z, "saving structure progress: {e}");
                        }
                    }
                }
            }
            Err(e) => {
                self.failed = true;
                // The original snapshot stays readable, but must no longer
                // consume the budget that a flushing game thread waits on.
                entry.copy = None;
                let outage = self.outage.get_or_insert_default();
                if outage.failures == 0 {
                    self.copies.0.retrying.store(true, Ordering::Release);
                }
                if !outage.causes.contains(&e) {
                    error!(
                        x = pos.x,
                        z = pos.z,
                        "Could not save a chunk in {} ({e}). Keeping unsaved changes in memory and retrying. Stopping the server before they are saved will lose these changes.",
                        self.dimension.id()
                    );
                    outage.causes.insert(e);
                }
                if stage.is_some() {
                    if outage.partials.is_empty()
                        && let Generation::Staged(pipeline) = &mut self.generation
                    {
                        pipeline.pause(&mut outage.waiting);
                    }
                    outage.partials.insert(pos);
                } else {
                    outage.partials.remove(&pos);
                }
                outage.failures += 1;
                let bytes = storage::unsaved_bytes(pos, &entry.chunk, entry.time);
                outage.held_bytes -= outage.failed.insert(pos, bytes).unwrap_or(0);
                outage.held_bytes += bytes;
                outage.peak_bytes = outage.peak_bytes.max(outage.held_bytes);
                let region = region_key(pos);
                let parked = outage.parked.entry(region).or_insert_with(|| {
                    outage.regions.push_back(region);
                    ParkedRegion::default()
                });
                if parked.retry == Some(pos) {
                    parked.retry = None;
                    outage.regions.push_back(region);
                }
                parked.waiting.push_back(pos);
                entry.dispatched = false;
                self.pending.insert(pos, entry);
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let now = Instant::now();
                    outage.warn_if_due(now, self.dimension);
                    outage
                        .retry_at
                        .get_or_insert_with(|| now + Duration::from_secs(10));
                }
            }
        }
        if self.pending.is_empty() {
            self.copies
                .0
                .settled
                .store(self.received, Ordering::Release);
        }
    }

    fn busy_chunk(&self, pos: ChunkPos) -> bool {
        self.pending.contains_key(&pos)
            || matches!(&self.generation, Generation::Staged(p) if p.has_partial(pos) || p.handed_off(pos))
    }

    fn read_map_chunk(&mut self, pos: ChunkPos) -> Result<Option<ChunkData>, String> {
        self.storage
            .read(pos.x, pos.z)
            .map_err(|e| e.to_string())?
            .map(|bytes| storage::read_data(&bytes))
            .transpose()
    }

    fn map_reference(
        &mut self,
        candidate: &maps::Candidate,
        target: MapTarget,
    ) -> Result<maps::Reference, String> {
        let pos = candidate.pos;
        // Recheck ownership and references after the game thread's turn.
        if self.busy_chunk(pos) {
            return Ok(maps::Reference::Load);
        }
        let mut data = match self.read_map_chunk(pos)? {
            Some(data) => data,
            None if candidate.starts.is_empty() => return Ok(maps::Reference::Load),
            None => storage::map_chunk(candidate),
        };
        let Some((id, start)) = map_start(&mut data, target) else {
            return Ok(maps::Reference::Taken);
        };
        if target.skip_known {
            start.insert("references", 1);
            storage::normalise_starts(&mut data.extra);
            data.to_bytes()
                .and_then(|bytes| write_region(&mut self.storage, pos, &bytes))
                .map_err(|e| e.to_string())?;
        }
        Ok(maps::Reference::Available(id))
    }

    fn finish_saved_structures(&mut self, root: ChunkPos, data: &mut ChunkData) -> bool {
        let rooms =
            storage::finish_saved_rooms(data, saved_rooms(&mut self.storage, &mut self.failed));
        self.finish_saved_ruins(root, &mut data.extra) || rooms
    }

    fn finish_saved_ruins(&mut self, root: ChunkPos, extra: &mut glowberry_nbt::Compound) -> bool {
        let mut chunks = SavedRoomChunks::new(&mut self.storage, &mut self.failed);
        storage::finish_ruins(root, extra, |at, index| {
            storage::ruin_height(&chunks.get(at)?.extra, root, index)
        })
    }

    fn refresh_rooms(&mut self, root: ChunkPos) -> Result<(), String> {
        // A queued save will pick the flags up when it writes the start.
        if self.pending.contains_key(&root) {
            return Ok(());
        }
        let Some(mut data) = timing::READS.measure(|| {
            self.storage
                .read(root.x, root.z)
                .map_err(|e| e.to_string())?
                .map(|bytes| storage::read_data(&bytes))
                .transpose()
        })?
        else {
            return Ok(());
        };
        if self.finish_saved_structures(root, &mut data) {
            storage::normalise_starts(&mut data.extra);
            timing::SERIALISE
                .measure(|| data.to_bytes())
                .and_then(|bytes| write_region(&mut self.storage, root, &bytes))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn map_start(
    data: &mut ChunkData,
    target: MapTarget,
) -> Option<(&'static str, &mut glowberry_nbt::Compound)> {
    let starts = data
        .extra
        .compound_mut("structures")?
        .compound_mut("starts")?;
    let id = *target.structures.iter().find(|id| {
        starts
            .compound(id)
            .is_some_and(|s| maps::usable(s, id, target.skip_known))
    })?;
    Some((id, starts.compound_mut(id)?))
}

fn saved_rooms<'a>(
    storage: &'a mut RegionStorage,
    failed: &'a mut bool,
) -> impl FnMut(storage::Room, ChunkPos) -> bool + 'a {
    let mut chunks = SavedRoomChunks::new(storage, failed);
    move |room, root| {
        chunks
            .get(room.chunk())
            .is_some_and(|data| storage::holds_finished_room(data, room, root))
    }
}

struct SavedRoomChunks<'a> {
    storage: &'a mut RegionStorage,
    failed: &'a mut bool,
    cached: Option<(ChunkPos, Option<ChunkData>)>,
}

impl<'a> SavedRoomChunks<'a> {
    fn new(storage: &'a mut RegionStorage, failed: &'a mut bool) -> Self {
        Self {
            storage,
            failed,
            cached: None,
        }
    }

    fn get(&mut self, pos: ChunkPos) -> Option<&ChunkData> {
        if self.cached.as_ref().is_none_or(|(chunk, _)| *chunk != pos) {
            let data = timing::READS
                .measure(|| {
                    self.storage
                        .read(pos.x, pos.z)
                        .map_err(|e| e.to_string())
                        .and_then(|bytes| bytes.map(|bytes| storage::read_data(&bytes)).transpose())
                })
                .unwrap_or_else(|e| {
                    *self.failed = true;
                    error!(x = pos.x, z = pos.z, "reading structure progress: {e}");
                    None
                });
            self.cached = Some((pos, data));
        }
        self.cached.as_ref().and_then(|(_, data)| data.as_ref())
    }
}

/// How often the IO thread wakes while generating with nothing to do.
#[cfg(not(target_arch = "wasm32"))]
const SWEEP_WAKE: Duration = Duration::from_millis(500);

/// A run of at least this many chunk writes ends with a heap trim, once
/// nothing has been asked of the IO thread for `SAVE_SETTLE`.
#[cfg(not(target_arch = "wasm32"))]
const TRIM_AFTER_WRITES: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const SAVE_SETTLE: Duration = Duration::from_secs(2);

fn read_borders(
    storage: &mut RegionStorage,
    pending: &HashMap<ChunkPos, Pending>,
    partials: Option<&Pipeline>,
    pos: ChunkPos,
    height: Height,
) -> storage::NeighbourBorders {
    let mut borders = storage::NeighbourBorders::new(height);
    for dz in -1..=1 {
        for dx in -1..=1 {
            if dx == 0 && dz == 0 {
                continue;
            }
            let npos = ChunkPos {
                x: pos.x + dx,
                z: pos.z + dz,
            };
            if let Some(entry) = pending.get(&npos) {
                borders.fill_from_chunk(dx, dz, &entry.chunk);
            } else if let Some(chunk) = partials.and_then(|p| p.partial_chunk(npos)) {
                borders.fill_from_chunk(dx, dz, chunk);
            } else if let Ok(Some(bytes)) = storage.read(npos.x, npos.z) {
                borders.fill_from_bytes(dx, dz, &bytes);
            }
        }
    }
    borders
}

fn log_load_failure(pos: ChunkPos, error: &str) {
    error!(
        x = pos.x,
        z = pos.z,
        "CHUNK FAILED TO LOAD: {error}. It is left untouched on disk and won't be saved \
         this session; players see an empty chunk there"
    );
}

/// A chunk from the write queue or from disk. A chunk that fails to load is
/// reported here, and then left untouched.
fn read(
    storage: &mut RegionStorage,
    pending: &HashMap<ChunkPos, Pending>,
    partials: Option<&Pipeline>,
    zoom_seed: i64,
    pos: ChunkPos,
    height: Height,
    reads: &timing::Counter,
) -> Result<Option<Box<Chunk>>, ()> {
    if let Some(entry) = pending.get(&pos) {
        let mut chunk = Box::new((*entry.chunk).clone());
        if let Some(ticks) = &mut chunk.ticks {
            ticks.freeze_at(entry.time);
        }
        for block in &mut chunk.block_entities {
            if let Some(storage) = block.as_storage_mut()
                && storage.kind == crate::block_entity::StorageKind::Hopper
            {
                storage.freeze_cooldown(entry.time);
            } else if let crate::block_entity::BlockEntityData::Hive(hive) = &mut block.data {
                hive.freeze(entry.time);
            }
        }
        // The queued write hasn't landed on disk yet, so keep full chunks
        // marked dirty in case that write fails before the next save.
        chunk.dirty = entry.stage.is_none() && chunk.retained.as_ref().is_none_or(|r| r.is_full());
        chunk.light.take_unsaved();
        chunk.light.clear_settled_faces();
        if let Some(stage) = entry.stage {
            storage::mark_generating(&mut chunk, stage);
        }
        return Ok(Some(chunk));
    }
    let result: Result<Option<Chunk>, String> = reads.measure(|| {
        let Some(bytes) = storage.read(pos.x, pos.z).map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let data = storage::read_data(&bytes)?;
        let chunk = if data.retrogen.is_some() {
            let borders = read_borders(storage, pending, partials, pos, height);
            storage::load_converting(data, height, zoom_seed, &borders)?
        } else {
            storage::load(data, height)?
        };
        Ok(Some(chunk))
    });
    match result {
        Ok(chunk) => Ok(chunk.map(Box::new)),
        Err(e) => {
            log_load_failure(pos, &e);
            Err(())
        }
    }
}

/// A saved dependency normally needs only its status. Revisit its raw NBT
/// for growth pointing into it or for animals in shade near the border.
/// Only the temporary population pass sees the saved light.
fn remember_saved_wall(
    storage: &mut RegionStorage,
    centre: &mut Chunk,
    at: ChunkPos,
    wall: ChunkPos,
    light: bool,
) -> Result<Option<glowberry_light::BorderFaces>, String> {
    let mut requests = smallvec::SmallVec::<[_; 4]>::new();
    centre.unresolved_faces(at, |other, face| {
        if ChunkPos::of_block(other) == wall && !requests.contains(&(other, face)) {
            requests.push((other, face));
        }
    });
    if !light && requests.is_empty() {
        return Ok(None);
    }
    let Some(bytes) = storage.read(wall.x, wall.z).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let data = storage::read_data(&bytes)?;
    if light && data.light_on {
        let height = centre.light.height();
        // Keep only the sections within light range of a spawn check, plus
        // any that support growth. An omitted sky layer can inherit from
        // any higher one, so keep those nibbles until extraction too.
        let range = super::population::PopulationLight::border_sections(centre);
        let mut chunk = Chunk::empty_in(height);
        let mut sky = vec![None; height.light_sections()];
        let mut block = vec![None; height.light_sections()];
        for section in data.sections {
            let y = i32::from(section.y);
            let Some(index) = height.light_index(y * 16) else {
                continue;
            };
            if y >= *range.start() {
                sky[index] = section.sky_light;
            }
            if range.contains(&y) {
                block[index] = section.block_light;
            }
            if (1..=height.sections).contains(&index)
                && (range.contains(&y) || requests.iter().any(|(pos, _)| pos.y >> 4 == y))
            {
                chunk.sections[index - 1] = storage::load_section(section.block_states, None)?;
            }
        }
        chunk.light = glowberry_light::ChunkLight::from_saved(height, true, sky, block);
        if !requests.is_empty() {
            centre.remember_support(at, |other| (other == wall).then_some(&chunk));
        }
        return Ok(Some(glowberry_light::BorderFaces::saved(
            &chunk, height, range,
        )));
    }
    if requests.is_empty() {
        return Ok(None);
    }
    let support = &mut centre.generation.as_mut().unwrap().edge_support;
    let mut sections = data.sections;
    requests.sort_unstable_by_key(|(pos, _)| pos.y >> 4);
    for group in requests.chunk_by(|a, b| a.0.y >> 4 == b.0.y >> 4) {
        // A section omitted from a saved chunk is known to be air.
        let section = sections
            .iter_mut()
            .find(|s| i32::from(s.y) == group[0].0.y >> 4);
        let blocks = storage::load_blocks(section.and_then(|s| s.block_states.take()))?;
        for &(pos, face) in group {
            let index = super::palette::section_index(
                (pos.x & 15) as usize,
                (pos.y & 15) as usize,
                (pos.z & 15) as usize,
            );
            support.push((
                pos,
                glowberry_features::block::supports_on(blocks.get(index), face),
            ));
        }
    }
    Ok(None)
}

/// What the world holds for a chunk, as generation sees it. A chunk that
/// fails to load counts as finished, so generation never overwrites it.
fn stored(
    storage: &mut RegionStorage,
    pending: &HashMap<ChunkPos, Pending>,
    zoom_seed: i64,
    pos: ChunkPos,
    height: Height,
) -> Result<Stored, ()> {
    if let Some(entry) = pending.get(&pos) {
        if entry.stage.is_none() && entry.chunk.retained.as_ref().is_none_or(|r| r.is_full()) {
            return Ok(Stored::Full);
        }
        let Some(chunk) = read(
            storage,
            pending,
            None,
            zoom_seed,
            pos,
            height,
            &timing::DEPENDENCY_READS,
        )?
        else {
            return Ok(Stored::Absent);
        };
        let status = storage::status(&chunk);
        return Ok(for_generation(chunk, status));
    }
    let result: Result<Stored, String> = timing::DEPENDENCY_READS.measure(|| {
        let Some(bytes) = storage.read(pos.x, pos.z).map_err(|e| e.to_string())? else {
            return Ok(Stored::Absent);
        };
        if matches!(storage::read_status(&bytes)?, Status::Full) {
            return Ok(Stored::Full);
        }
        let data = storage::read_data(&bytes)?;
        let chunk = if data.retrogen.is_some() {
            let borders = read_borders(storage, pending, None, pos, height);
            storage::load_converting(data, height, zoom_seed, &borders)?
        } else {
            storage::load(data, height)?
        };
        let status = storage::status(&chunk);
        Ok(for_generation(Box::new(chunk), status))
    });
    result.map_err(|e| log_load_failure(pos, &e))
}

fn for_generation(mut chunk: Box<Chunk>, status: Status) -> Stored {
    match status {
        Status::Early => Stored::Early(chunk),
        Status::Generating(stage) => {
            storage::take_up(&mut chunk);
            Stored::Partial(chunk, stage)
        }
        Status::Full => Stored::Full,
    }
}

#[cfg(test)]
mod tests {
    use crate::world::wait::HANG;
    use std::{fs, sync::Arc};

    use glowberry_data::block;
    use glowberry_nbt::Compound;
    use glowberry_terrain::Scratch;

    use super::*;
    use crate::world::{chunk::MIN_Y, flat::FlatGenerator, generation::Overworld};

    const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

    #[test]
    fn only_offline_unloads_wait_for_slow_writes() {
        let (requests, pending) = channel();
        let mut saves = Saves {
            requests,
            copies: Copies::default(),
            limit_unloads: false,
        };
        let full = saves.copies.reserve(COPY_BYTES);
        saves.send(ORIGIN, Box::new(Chunk::empty()), 0);
        assert!(matches!(
            pending.try_recv(),
            Ok(Request::Save { copy: None, .. })
        ));

        saves.limit_unloads = true;
        std::thread::scope(|scope| {
            let (started, ready) = channel();
            scope.spawn(move || {
                started.send(()).unwrap();
                saves.send(ORIGIN, Box::new(Chunk::empty()), 0);
            });
            ready.recv().unwrap();
            assert!(matches!(
                pending.recv_timeout(Duration::from_millis(25)),
                Err(RecvTimeoutError::Timeout)
            ));
            drop(full);
            assert!(matches!(
                pending.recv(),
                Ok(Request::Save { copy: Some(_), .. })
            ));
        });
    }

    #[test]
    fn a_corridor_reserves_only_one_spawner_across_chunks() {
        let world = TestWorld::new();
        let (mut worker, _, _) = world.worker();
        let near = [15, 14, 30];
        let far = [32, 14, 30];
        let (reply, result) = channel();
        worker.find_cave_spider(vec![far], Some(near), reply.clone());
        assert!(!result.recv().unwrap());
        worker.find_cave_spider(vec![near], Some(far), reply);
        assert!(result.recv().unwrap());
    }

    #[test]
    fn a_distant_ruin_keeps_its_height_across_saves() {
        let world = TestWorld::new();
        let (mut worker, _, _) = world.worker();
        let root = ChunkPos { x: 31, z: -79 };
        let at = ChunkPos { x: 31, z: -81 };
        let generator = Overworld::new(42, true);
        let mut scratch = glowberry_terrain::Scratch::default();
        let mut start = Box::new(generator.terrain(&mut scratch, root));
        generator.begin_structures(root, &mut start);
        let mut positions = crate::world::pipeline::around(at, 1);
        let mut region = std::array::from_fn(|_| {
            let pos = positions.next().unwrap();
            Some(Box::new(generator.terrain(&mut scratch, pos)))
        });
        let progress = generator.decorate(at, &mut region, &|_, _| false);
        assert!(progress.room_starts.contains(&root));
        worker.queue_write(root, start.clone(), 0, Some(Stage::Terrain), None);
        worker.write_next();
        worker.placed_rooms.insert(at, progress.room_starts);
        worker.queue_write(
            at,
            region[4].take().unwrap(),
            0,
            Some(Stage::Decorated),
            None,
        );
        worker.write_next();
        for repeat in [false, true] {
            if repeat {
                // A copy made before the distant placement is still in play.
                worker.queue_write(root, start.clone(), 0, Some(Stage::Terrain), None);
                worker.write_next();
            }
            let data = worker.read_map_chunk(root).unwrap().unwrap();
            let pieces = data
                .extra
                .compound("structures")
                .unwrap()
                .compound("starts")
                .unwrap()
                .compound("minecraft:ocean_ruin_cold")
                .unwrap()
                .list("Children")
                .unwrap();
            for layer in &pieces[6..9] {
                let tag = layer.as_compound().unwrap();
                assert_eq!(tag.int("TPY"), Some(47));
                assert_eq!(
                    tag.int_array("BB").unwrap(),
                    &[501, 47, -1294, 507, 53, -1289]
                );
            }
        }
    }

    #[test]
    fn an_unloaded_start_learns_the_height_of_the_ruin_next_door() {
        let world = TestWorld::new();
        let (mut worker, _, _) = world.worker();
        let root = ChunkPos { x: 31, z: -79 };
        let at = ChunkPos { x: 30, z: -79 };
        let generator = Overworld::new(42, true);
        let mut scratch = glowberry_terrain::Scratch::default();
        let mut start = Box::new(generator.terrain(&mut scratch, root));
        generator.begin_structures(root, &mut start);
        storage::finish_generating(&mut start);
        worker.queue_write(root, start, 0, None, None);
        worker.write_next();

        let before = worker.storage.read(root.x, root.z).unwrap().unwrap();
        // A saved full neighbour is absent from the decoration loan.
        let mut positions = crate::world::pipeline::around(at, 1);
        let mut region = std::array::from_fn(|_| {
            let pos = positions.next().unwrap();
            (pos != root).then(|| Box::new(generator.terrain(&mut scratch, pos)))
        });
        let progress = generator.decorate(at, &mut region, &|_, _| false);
        assert!(progress.room_starts.contains(&root));
        worker.placed_rooms.insert(at, progress.room_starts);
        worker.queue_write(
            at,
            region[4].take().unwrap(),
            0,
            Some(Stage::Decorated),
            None,
        );
        worker.write_next();
        let data = worker.read_map_chunk(root).unwrap().unwrap();
        let start = data
            .extra
            .compound("structures")
            .unwrap()
            .compound("starts")
            .unwrap()
            .compound("minecraft:ocean_ruin_cold")
            .unwrap();
        for layer in &start.list("Children").unwrap()[21..24] {
            assert_eq!(layer.as_compound().unwrap().int("TPY"), Some(47));
        }

        // A crash between saving the piece and updating the start leaves
        // the original start on disk. Loading it must schedule a repair.
        write_region(&mut worker.storage, root, &before).unwrap();
        let Some(Loaded::Chunk { chunk, .. }) = worker.load(root) else {
            panic!("expected the saved start");
        };
        assert!(chunk.dirty);
        let record = storage::structure_start(&chunk, "minecraft:ocean_ruin_cold").unwrap();
        let layer = record.list("Children").unwrap()[21].as_compound().unwrap();
        assert_eq!(layer.int("TPY"), Some(47));
    }

    #[test]
    fn a_distant_portal_room_updates_its_saved_stronghold() {
        const HOLD: &str = "minecraft:stronghold";
        let world = TestWorld::new();
        let (mut worker, _, _) = world.worker();
        let root = ChunkPos { x: 107, z: 48 };
        let mut start_chunk = Box::new(Chunk::empty());
        Overworld::new(42, true).begin_structures(root, &mut start_chunk);
        let record = storage::structure_start(&start_chunk, HOLD).unwrap();
        let (index, _, _, (x, z)) = glowberry_structures::Start::from_nbt(HOLD, record)
            .unwrap()
            .pending_flags()
            .find(|(_, flag, ..)| *flag == "Mob")
            .unwrap();
        assert!((x - root.x).abs().max((z - root.z).abs()) > 1);
        let portal = ChunkPos { x, z };
        let mut room_chunk = Box::new(Chunk::empty());
        storage::set_structure_references(&mut room_chunk, HOLD, &[(root.x, root.z)]);
        let completed = |worker: &mut Worker| {
            let root_chunk = read(
                &mut worker.storage,
                &worker.pending,
                None,
                worker.zoom_seed,
                root,
                Height::OVERWORLD,
                &timing::READS,
            )
            .unwrap()
            .unwrap();
            storage::structure_start(&root_chunk, HOLD)
                .unwrap()
                .list("Children")
                .unwrap()[index]
                .as_compound()
                .unwrap()
                .bool("Mob")
                .unwrap()
        };

        worker.queue_write(root, start_chunk.clone(), 0, Some(Stage::Terrain), None);
        worker.write_next();
        worker.queue_write(portal, room_chunk.clone(), 0, Some(Stage::Terrain), None);
        worker.write_next();
        assert!(!completed(&mut worker));

        worker.placed_rooms.insert(portal, vec![root]);
        worker.queue_write(portal, room_chunk.clone(), 0, Some(Stage::Decorated), None);
        worker.write_next();
        assert!(completed(&mut worker));

        worker.queue_write(root, start_chunk.clone(), 0, Some(Stage::Terrain), None);
        worker.write_next();
        assert!(completed(&mut worker));

        let mut unsupported = storage::save(root, &start_chunk, 0);
        unsupported.status = "minecraft:noise_biomes".into();
        unsupported.retrogen = Some(glowberry_anvil::chunk::Retrogen::Rerun {
            target_status: "minecraft:full".into(),
            statuses_to_rerun: vec!["minecraft:terrain".into()],
        });
        let original = unsupported.to_bytes().unwrap();
        worker.storage.write(root.x, root.z, &original).unwrap();
        worker.placed_rooms.insert(portal, vec![root]);
        worker.queue_write(portal, room_chunk, 0, Some(Stage::Decorated), None);
        worker.write_next();
        assert_eq!(
            worker.storage.read(root.x, root.z).unwrap().unwrap(),
            original
        );
    }

    struct TestWorld(PathBuf);

    impl TestWorld {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("glowberry-io-{}", uuid::Uuid::new_v4())))
        }

        fn storage(&self) -> RegionStorage {
            RegionStorage::new(self.0.join("region"), Compression::default(), 4)
        }

        fn worker(&self) -> (Worker, Receiver<Request>, Receiver<Loaded>) {
            let (done, requests) = channel();
            let (worker, inbox) = self.worker_on(done);
            (worker, requests, inbox)
        }

        fn worker_on(&self, done: Sender<Request>) -> (Worker, Receiver<Loaded>) {
            let (loaded, inbox) = channel();
            let overworld = Arc::new(Overworld::new(42, true));
            let homes = Homes::new(Dimension::Overworld);
            let worker = Worker::new(
                self.0.clone(),
                Dimension::Overworld,
                self.storage(),
                EntityStorage::new(&self.0, Arc::new(MobRegistry::vanilla()), homes),
                Generation::new(Terrain::Normal(overworld), 1, done),
                glowberry_terrain::zoom_seed(42),
                Copies::default(),
                loaded,
            );
            (worker, inbox)
        }
    }

    impl Drop for TestWorld {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn generate(worker: &mut Worker, requests: &Receiver<Request>, pos: ChunkPos) {
        worker.handle(Request::Load(pos, Vec::new()));
        finish_generation(worker, requests);
    }

    fn finish_generation(worker: &mut Worker, requests: &Receiver<Request>) {
        worker.advance();
        while worker.is_generating() {
            worker.handle(requests.recv_timeout(HANG).unwrap());
            worker.advance();
        }
    }

    fn disk_chunk(storage: &mut RegionStorage, pos: ChunkPos) -> ChunkData {
        ChunkData::from_bytes(&storage.read(pos.x, pos.z).unwrap().unwrap()).unwrap()
    }

    fn write_chunk(storage: &mut RegionStorage, data: ChunkData) {
        storage
            .write(data.x, data.z, &data.to_bytes().unwrap())
            .unwrap();
    }

    fn flush(worker: &mut Worker) {
        while !worker.order.is_empty() {
            worker.write_next();
        }
        worker.storage.close_all();
    }

    #[test]
    fn one_flush_retries_every_recovered_region() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        for x in 0..20 {
            worker.queue_write(
                ChunkPos { x: x * 32, z: 0 },
                Box::new(Chunk::empty()),
                7,
                None,
                None,
            );
            fail_write(&mut worker, &requests);
        }
        let (done, result) = channel();
        worker.handle(Request::Flush(done));
        assert!(result.recv().unwrap());
        assert!(worker.pending.is_empty());
        assert_eq!(worker.written, 40);
    }

    #[test]
    fn flush_waits_for_the_newest_copy_and_the_rest_of_the_region() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        worker.queue_write(ORIGIN, Box::new(Chunk::empty()), 1, None, None);
        worker.dispatch_writes();
        // The first encoding is still outstanding when its replacement arrives.
        for x in 0..5 {
            worker.queue_write(
                ChunkPos { x, z: 0 },
                Box::new(Chunk::empty()),
                2,
                None,
                None,
            );
        }
        worker.flush_writes(&requests);
        assert!(!worker.failed);
        let mut disk = world.storage();
        for x in 0..5 {
            assert_eq!(disk_chunk(&mut disk, ChunkPos { x, z: 0 }).last_update, 2);
        }
    }

    #[test]
    fn saturated_encoders_wait_for_a_completion_before_the_next_write() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        let slots = worker.max_in_flight_writes();
        for x in 0..=slots as i32 {
            worker.queue_write(
                ChunkPos { x, z: 0 },
                Box::new(Chunk::empty()),
                0,
                None,
                None,
            );
        }
        worker.dispatch_writes();
        assert_eq!(worker.order.len(), 1);
        assert_eq!(worker.in_flight_writes, slots);
        // Hold the real completion back so the channel starts empty even
        // on a fast machine. Polling would return Empty before it arrives.
        let completion = requests.recv_timeout(HANG).unwrap();
        let (sender, delayed) = channel();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(25));
                sender.send(completion).unwrap();
            });
            worker.handle(worker.receive_while_busy(&delayed).unwrap());
        });
        worker.dispatch_writes();
        assert!(worker.order.is_empty());
        worker.flush_writes(&requests);
        assert_eq!(worker.written, slots + 1);
        assert!(!worker.failed);
    }

    /// Past their limit the copies are written before a request is looked
    /// at: a flush is standing still for them.
    #[test]
    fn copies_over_their_limit_are_written_before_the_next_request() {
        let world = TestWorld::new();
        let (mut worker, _generated, _inbox) = world.worker();
        let copies = worker.copies.clone();
        let _held = copies.reserve(COPY_BYTES);
        let copy = Some(copies.reserve(1));
        worker.queue_write(ORIGIN, Box::new(Chunk::empty()), 0, None, copy);
        assert_eq!(copies.waiting(), 2);

        // A request is waiting too. It holds the thread up until the
        // observer has counted the copies still to be written.
        let (sender, requests) = channel();
        let (paused, is_paused) = channel();
        let (resume, resumed) = channel();
        sender.send(Request::Pause(paused, resumed)).unwrap();
        drop(sender);
        let observer = std::thread::spawn(move || {
            is_paused.recv().unwrap();
            let waiting = copies.waiting();
            drop(resume);
            waiting
        });
        worker.run(requests);
        assert_eq!(observer.join().unwrap(), 1);
    }

    #[test]
    fn last_decoration_hands_off_before_the_next_view_cancels() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        worker.handle(Request::Load(ORIGIN, Vec::new()));
        worker.advance();
        // A single target needs nine decoration completions. Queue the last
        // and the disappearing view together, as the IO thread would see them.
        let mut remaining = 9;
        let last = loop {
            let request = requests.recv_timeout(HANG).unwrap();
            if matches!(request, Request::Generated(Done::Decorated { .. })) {
                remaining -= 1;
                if remaining == 0 {
                    break request;
                }
            }
            worker.handle(request);
            worker.advance();
        };
        worker.handle(last);
        worker.advance();
        worker.handle(Request::Views(Vec::new()));
        worker.advance();
        let prelit = requests.recv_timeout(HANG).unwrap();
        assert!(matches!(prelit, Request::Prelit(ORIGIN, ..)));
        worker.handle(prelit);
        worker.advance();
        assert!(matches!(
            inbox.try_recv(),
            Ok(Loaded::Chunk {
                pos: ORIGIN,
                arrival: Arrival::Decorated,
                ..
            })
        ));
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn out_of_order_prelights_promote_in_handoff_order() {
        let world = TestWorld::new();
        let (mut worker, _requests, inbox) = world.worker();
        let first = ChunkPos { x: 0, z: 0 };
        let second = ChunkPos { x: 1, z: 0 };
        worker.next_prelight_seq = 2;
        worker.in_flight_prelights = 2;

        let region_of = || {
            let mut region: Box<[Option<Box<Chunk>>; 9]> = Box::default();
            region[4] = Some(Box::new(Chunk::empty()));
            region
        };

        // Sequence 1 completes before sequence 0: must buffer until 0 arrives.
        worker.handle(Request::Prelit(second, 1, region_of(), None));
        assert!(inbox.try_recv().is_err());
        assert_eq!(worker.ready_prelights.len(), 1);

        // Sequence 0 completes: both promote in strict handoff order (first, then second).
        worker.handle(Request::Prelit(first, 0, region_of(), None));
        assert!(worker.ready_prelights.is_empty());
        assert!(matches!(
            inbox.try_recv(),
            Ok(Loaded::Chunk {
                pos,
                arrival: Arrival::Decorated,
                ..
            }) if pos == first
        ));
        assert!(matches!(
            inbox.try_recv(),
            Ok(Loaded::Chunk {
                pos,
                arrival: Arrival::Decorated,
                ..
            }) if pos == second
        ));
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn population_uses_loaded_diagonal_through_partial_neighbours() {
        check_diagonal_light(Diagonal::Disk);
    }

    #[test]
    fn population_prefers_queued_diagonal_to_cache_and_disk() {
        check_diagonal_light(Diagonal::Queued);
    }

    #[test]
    fn population_prefers_live_diagonal_to_cache_and_disk() {
        check_diagonal_light(Diagonal::Live);
    }

    enum Diagonal {
        Disk,
        Queued,
        Live,
    }

    fn check_diagonal_light(source: Diagonal) {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let corner = ChunkPos { x: -1, z: -1 };
        let mut shade = Chunk::empty();
        for x in 0..16 {
            for z in 0..16 {
                shade.set_block(x, 63, z, block::GRASS_BLOCK);
                for y in 65..=72 {
                    shade.set_block(x, y, z, block::OAK_LEAVES);
                }
            }
        }
        shade.freeze_worldgen_heightmaps();
        for pos in crate::world::pipeline::around(ORIGIN, 1) {
            if pos == corner {
                let mut open = storage::save(pos, &Chunk::empty(), 0);
                open.light_on = matches!(source, Diagonal::Disk);
                write_chunk(&mut worker.storage, open);
            } else {
                write_chunk(
                    &mut worker.storage,
                    storage::save_generating(pos, &shade, Stage::Decorated, 0),
                );
            }
        }
        assert!(matches!(worker.load(corner), Some(Loaded::Chunk { .. })));
        let mut diagonals = Vec::new();
        if !matches!(source, Diagonal::Disk) {
            // The diagonal first left generation under the same canopy.
            // The game then cleared it before the centre ran.
            assert!(worker.load(ORIGIN).is_none());
            let Generation::Staged(pipeline) = &mut worker.generation else {
                unreachable!()
            };
            glowberry_light::Relighter::new(Height::OVERWORLD).prelight(&mut shade);
            let dark = glowberry_light::BorderFaces::extract(&shade, Height::OVERWORLD);
            pipeline.remember_border(corner, Arc::new(dark));

            let mut open = Chunk::empty();
            glowberry_light::Relighter::new(Height::OVERWORLD).prelight(&mut open);
            if matches!(source, Diagonal::Queued) {
                let copy = worker.copies.reserve(open.heap_bytes());
                worker.queue_write(corner, Box::new(open), 1, None, Some(copy));
            } else {
                let faces = glowberry_light::BorderFaces::extract(&open, Height::OVERWORLD);
                diagonals.push((corner, Arc::new(faces)));
            }
        }
        worker.handle(Request::Load(ORIGIN, diagonals));
        finish_generation(&mut worker, &requests);
        let Loaded::Chunk { chunk, .. } = inbox.try_recv().unwrap() else {
            panic!("expected the shaded centre");
        };
        assert!(chunk.population_light_allows(3, 0, 0, 0, 0));
    }

    fn fail_write(worker: &mut Worker, requests: &Receiver<Request>) {
        worker.dispatch_writes();
        let Request::EncodedSave(mut done) = requests.recv_timeout(HANG).unwrap() else {
            panic!("expected the queued save");
        };
        done.result = Err("simulated write failure".into());
        worker.handle(Request::EncodedSave(done));
        assert!(worker.failed);
    }

    #[test]
    fn failed_saves_report_each_cause_once_and_repeat_the_risk_each_minute() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        let log = crate::test_log::capture(|| {
            for (x, cause) in ["disk full", "permission denied", "disk full"]
                .into_iter()
                .enumerate()
            {
                let pos = ChunkPos { x: x as i32, z: 0 };
                worker.queue_write(pos, Box::new(Chunk::empty()), 0, None, None);
                worker.dispatch_writes();
                let Request::EncodedSave(mut done) = requests.recv_timeout(HANG).unwrap() else {
                    panic!("expected a save");
                };
                done.result = Err(cause.into());
                worker.handle(Request::EncodedSave(done));
            }
            let outage = worker.outage.as_mut().unwrap();
            let start = outage.started.unwrap();
            for seconds in [59, 60, 61, 119, 120] {
                outage.warn_if_due(start + Duration::from_secs(seconds), Dimension::Overworld);
            }
            worker.handle(Request::Flush(channel().0));
            worker.advance();
            assert!(worker.outage.is_none());
        });
        assert_eq!(log.matches("disk full").count(), 1, "{log}");
        assert_eq!(log.matches("permission denied").count(), 1, "{log}");
        assert_eq!(
            log.matches("3 unsaved chunks from minecraft:overworld")
                .count(),
            2,
            "{log}"
        );
        // Both causes, both minute warnings and the recovery.
        assert_eq!(
            log.lines()
                .filter(|line| line.contains("minecraft:overworld"))
                .count(),
            5,
            "{log}"
        );
        assert!(
            log.contains("60 seconds") && log.contains("120 seconds"),
            "{log}"
        );
        assert!(
            log.contains("MiB") && log.contains("lose these changes"),
            "{log}"
        );
    }

    #[test]
    fn failed_save_counts_nested_data_without_charging_the_copy_budget() {
        use glowberry_nbt::{Compound, Tag};
        const MIB: usize = 1 << 20;
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        let mut data = storage::save(ORIGIN, &Chunk::empty(), 0);
        let entity = Compound::new()
            .with("id", "minecraft:chest")
            .with("x", 0)
            .with("y", 64)
            .with("z", 0)
            .with("mod:data", Tag::ByteArray(vec![1; MIB].into()));
        data.extra
            .insert("block_entities", Tag::list([Tag::compound(entity)]));
        data.extra.insert(
            "mod:extra",
            Tag::list([Tag::LongArray(vec![2; MIB / 4].into())]),
        );
        let chunk = storage::load(data, worker.height).unwrap();
        let budget = chunk.heap_bytes();
        assert!(budget < MIB);
        let copy = worker.copies.reserve(budget);
        worker.queue_write(ORIGIN, Box::new(chunk), 1, None, Some(copy));
        fail_write(&mut worker, &requests);
        assert_eq!(worker.copies.bytes(), 0);
        let held = worker.outage.as_ref().unwrap().held_bytes;
        assert!((3 * MIB..4 * MIB).contains(&held), "{held}");
    }

    #[test]
    fn failed_partial_retry_keeps_imported_data_and_new_blocks() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        let mut data = storage::save_generating(ORIGIN, &Chunk::empty(), Stage::Terrain, 0);
        data.extra.insert("mod:unknown", 42i32);
        write_chunk(&mut worker.storage, data);
        let Ok(Stored::Partial(mut chunk, stage)) = stored(
            &mut worker.storage,
            &worker.pending,
            worker.zoom_seed,
            ORIGIN,
            worker.height,
        ) else {
            panic!("expected saved terrain");
        };
        chunk.set_block(0, 80, 0, block::GLASS);
        worker.queue_write(ORIGIN, chunk, 2, Some(stage), None);
        fail_write(&mut worker, &requests);
        assert!(worker.load(ORIGIN).is_none());
        worker.handle(Request::Flush(channel().0));
        let saved = disk_chunk(&mut worker.storage, ORIGIN);
        assert_eq!(saved.extra.int("mod:unknown"), Some(42));
        assert_eq!(
            storage::load(saved, worker.height).unwrap().block(0, 80, 0),
            block::GLASS
        );
    }

    #[test]
    fn outage_pauses_only_generation_and_a_single_probe_resumes_it() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let saved = ChunkPos { x: 8, z: 0 };
        write_chunk(
            &mut worker.storage,
            storage::save(saved, &Chunk::empty(), 0),
        );
        worker.queue_write(
            ORIGIN,
            Box::new(Chunk::empty()),
            1,
            Some(Stage::Decorated),
            None,
        );
        fail_write(&mut worker, &requests);
        assert!(worker.storage.read(0, 0).unwrap().is_none());
        assert!(worker.busy_chunk(ORIGIN));
        assert!(matches!(worker.load(saved), Some(Loaded::Chunk { .. })));
        for x in 0..100 {
            worker.handle(Request::Load(ChunkPos { x, z: 0 }, Vec::new()));
            worker.advance();
        }
        assert!(!worker.is_generating());
        assert_eq!(worker.pending.len(), 1);
        worker.handle(Request::Views(vec![View {
            center: ORIGIN,
            radius: 1,
        }]));
        assert_eq!(inbox.try_iter().count(), 98);
        worker.outage.as_mut().unwrap().retry_at = Some(Instant::now());
        finish_generation(&mut worker, &requests);
        assert!(worker.outage.is_none());
        assert_eq!(
            inbox
                .try_iter()
                .filter(|l| matches!(l, Loaded::Chunk { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn a_region_stops_retrying_at_the_first_new_failure() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        for x in 0..5 {
            worker.queue_write(
                ChunkPos { x, z: 0 },
                Box::new(Chunk::empty()),
                7,
                None,
                None,
            );
            fail_write(&mut worker, &requests);
        }
        worker.probe_chunks();
        assert_eq!(disk_chunk(&mut worker.storage, ORIGIN).last_update, 7);
        fail_write(&mut worker, &requests);
        worker.flush_writes(&requests);
        assert_eq!(worker.pending.len(), 4);
        assert_eq!(worker.written, 7);

        worker.probe_chunks();
        worker.flush_writes(&requests);
        worker.advance();
        assert!(worker.outage.is_none());
        for x in 0..5 {
            assert_eq!(
                disk_chunk(&mut worker.storage, ChunkPos { x, z: 0 }).last_update,
                7
            );
        }
    }

    #[test]
    fn a_broken_region_cannot_hold_up_other_regions() {
        let world = TestWorld::new();
        let (mut worker, _, _inbox) = world.worker();
        fs::create_dir_all(&world.0).unwrap();
        let dir = world.0.join("region");
        fs::write(&dir, []).unwrap();
        let bad = (0..100).map(|i| ChunkPos {
            x: i % 10,
            z: i / 10,
        });
        let good = (0..50).map(|i| ChunkPos {
            x: -1 - i % 10,
            z: i / 10,
        });
        let extra = (1..=PROBE_REGIONS as i32).map(|i| ChunkPos { x: 32 * i, z: 0 });
        for pos in bad.chain(good.clone()).chain(extra.clone()) {
            worker.queue_write(pos, Box::new(Chunk::empty()), 7, None, None);
            worker.write_next();
        }
        let before = worker.written;
        worker.handle(Request::EntitiesSaved(1));
        assert_eq!(worker.written - before, PROBE_REGIONS);
        fs::remove_file(&dir).unwrap();
        fs::create_dir_all(dir.join("r.0.0.mca")).unwrap();
        // A flush tries every region once, including those beyond the timed limit.
        worker.handle(Request::Flush(channel().0));
        for pos in good {
            assert_eq!(disk_chunk(&mut worker.storage, pos).last_update, 7);
        }
        assert_eq!(worker.pending.len(), 100);
        for pos in extra {
            assert_eq!(disk_chunk(&mut worker.storage, pos).last_update, 7);
        }
        assert_eq!(worker.pending.len(), 100);
    }

    #[test]
    fn leaving_radius_ten_keeps_all_failed_partials_until_disk_recovers() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let view = View {
            center: ORIGIN,
            radius: 10,
        };
        worker.handle(Request::Views(vec![view]));
        for pos in view.sent_chunks() {
            worker.handle(Request::Load(pos, Vec::new()));
        }
        finish_generation(&mut worker, &requests);
        assert_eq!(inbox.try_iter().count(), view.sent_chunks().count());
        worker.handle(Request::Views(Vec::new()));
        worker.advance();
        let positions: Vec<_> = worker.pending.keys().copied().collect();
        assert!(positions.len() > 64);
        fs::create_dir_all(&world.0).unwrap();
        let region = world.0.join("region");
        fs::write(&region, []).unwrap();
        worker.flush_writes(&requests);
        assert_eq!(
            worker
                .outage
                .as_ref()
                .unwrap()
                .parked
                .values()
                .map(|region| region.waiting.len())
                .sum::<usize>(),
            positions.len()
        );
        let probes = worker
            .outage
            .as_ref()
            .unwrap()
            .regions
            .len()
            .min(PROBE_REGIONS);
        let attempts = worker.written;
        worker.outage.as_mut().unwrap().retry_at = Some(Instant::now());
        worker.advance();
        assert_eq!(worker.written, attempts + probes);
        worker.handle(Request::EntitiesSaved(1));
        assert_eq!(worker.written, attempts + 2 * probes);
        worker.handle(Request::Flush(channel().0));
        assert_eq!(
            worker.written,
            attempts + 2 * probes + worker.outage.as_ref().unwrap().regions.len()
        );
        assert!(worker.order.is_empty());
        fs::remove_file(region).unwrap();
        worker.outage.as_mut().unwrap().retry_at = Some(Instant::now());
        worker.advance();
        worker.flush_writes(&requests);
        worker.advance();
        assert!(worker.outage.is_none());
        for pos in positions {
            assert!(matches!(
                stored(
                    &mut worker.storage,
                    &worker.pending,
                    worker.zoom_seed,
                    pos,
                    worker.height
                ),
                Ok(Stored::Partial(..))
            ));
        }
    }

    fn shutdown_with_unsaved_chunks(world: &TestWorld) -> String {
        let (sender, requests) = channel();
        let (mut worker, inbox) = world.worker_on(sender.clone());
        crate::test_log::capture(|| {
            for x in 0..2 {
                worker.queue_write(
                    ChunkPos { x, z: 0 },
                    Box::new(Chunk::empty()),
                    7,
                    None,
                    None,
                );
                worker.write_next();
            }
            assert_eq!(worker.pending.len(), 2);
            sender.send(Request::Shutdown { inbox, time: 20 }).unwrap();
            assert!(!worker.run(requests));
        })
    }

    #[test]
    fn shutdown_reports_the_chunks_it_could_not_save() {
        let world = TestWorld::new();
        fs::create_dir_all(world.0.join("region/r.0.0.mca")).unwrap();
        let log = shutdown_with_unsaved_chunks(&world);
        assert!(
            log.contains("Could not save 2 unsaved chunks from minecraft:overworld"),
            "{log}"
        );
        assert_eq!(
            log.matches("at shutdown. These changes are lost.").count(),
            1,
            "{log}"
        );
        assert!(!log.contains("Saved all chunks"), "{log}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run the test binary with TMPDIR on a private 4 KiB tmpfs"]
    fn shutdown_on_a_full_disk() {
        let space = rustix::fs::statvfs(std::env::temp_dir()).unwrap();
        assert_eq!(space.f_blocks * space.f_frsize, 4096);
        let log = shutdown_with_unsaved_chunks(&TestWorld::new());
        assert!(log.contains("os error 28"), "{log}");
        assert!(
            log.contains("at shutdown. These changes are lost."),
            "{log}"
        );
    }

    #[test]
    fn shutdown_retries_a_failure_first_seen_during_drain() {
        let world = TestWorld::new();
        let (sender, requests) = channel();
        let (mut worker, inbox) = world.worker_on(sender.clone());
        worker.queue_write(
            ORIGIN,
            Box::new(Chunk::empty()),
            7,
            Some(Stage::Decorated),
            None,
        );
        worker.dispatch_writes();
        let Request::EncodedSave(mut done) = requests.recv_timeout(HANG).unwrap() else {
            unreachable!()
        };
        done.result = Err("first attempt failed".into());
        sender.send(Request::Shutdown { inbox, time: 20 }).unwrap();
        sender.send(Request::EncodedSave(done)).unwrap();
        assert!(!worker.run(requests));
        assert_eq!(disk_chunk(&mut world.storage(), ORIGIN).last_update, 7);
    }

    #[test]
    fn offline_failure_releases_waiters_after_one_retry() {
        let world = TestWorld::new();
        let (mut worker, _, inbox) = world.worker();
        fs::create_dir_all(&world.0).unwrap();
        fs::write(world.0.join("region"), []).unwrap();
        worker.handle(Request::Offline);
        worker.queue_write(
            ORIGIN,
            Box::new(Chunk::empty()),
            7,
            Some(Stage::Decorated),
            None,
        );
        worker.write_next();
        worker.handle(Request::Load(ORIGIN, Vec::new()));
        worker.advance();
        assert!(matches!(inbox.try_recv(), Ok(Loaded::Failed(ORIGIN))));
        assert_eq!(worker.written, 2);
    }

    #[test]
    fn failed_full_replacement_allows_generation() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        for stage in [Some(Stage::Decorated), None] {
            worker.queue_write(ORIGIN, Box::new(Chunk::empty()), 1, stage, None);
            fail_write(&mut worker, &requests);
            worker.advance();
        }
        assert!(matches!(worker.load(ORIGIN), Some(Loaded::Chunk { .. })));
        generate(&mut worker, &requests, ChunkPos { x: 1, z: 0 });
        assert!(matches!(inbox.try_recv(), Ok(Loaded::Chunk { .. })));
    }

    #[test]
    fn failed_unload_can_reload_while_neighbour_is_wanted() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        let Generation::Staged(pipeline) = &mut worker.generation else {
            unreachable!();
        };
        pipeline.loaded(ORIGIN);
        pipeline.want(
            ChunkPos { x: 2, z: 0 },
            Stored::Partial(Box::new(Chunk::empty()), Stage::Decorated),
        );
        worker.queue_write(ORIGIN, Box::new(Chunk::empty()), 1, None, None);
        worker.handle(Request::Unloaded(vec![ORIGIN]));
        fail_write(&mut worker, &requests);
        assert!(matches!(worker.load(ORIGIN), Some(Loaded::Chunk { .. })));

        // Let the original encoder return after the newer unload has landed.
        worker.retry_chunks();
        worker.dispatch_writes();
        let retry = requests.recv_timeout(HANG).unwrap();
        worker.queue_write(ORIGIN, Box::new(Chunk::empty()), 2, None, None);
        worker.write_next();
        worker.handle(retry);
        assert_eq!(disk_chunk(&mut worker.storage, ORIGIN).last_update, 2);
        assert!(matches!(worker.load(ORIGIN), Some(Loaded::Chunk { .. })));
    }

    #[test]
    fn imported_pack_chunk_with_changed_skylight_needs_relighting() {
        for sky in [true, false] {
            let world = TestWorld::new();
            let (mut worker, _, _) = world.worker();
            worker.dimension = Dimension::Pack0;
            worker.height.sky = sky;
            let mut data = storage::save(ORIGIN, &Chunk::empty(), 0);
            data.light_on = true;
            if !sky {
                data.sections[0].sky_light = Some(Box::new([0xff; 2048]));
            }
            write_chunk(&mut worker.storage, data);
            let Some(Loaded::Chunk { chunk, .. }) = worker.load(ORIGIN) else {
                panic!("expected the saved chunk");
            };
            assert!(!chunk.light.is_lit());
        }
    }

    #[test]
    fn failed_autosave_reloads_the_new_copy_after_clean_unload() {
        let world = TestWorld::new();
        let (mut worker, requests, _inbox) = world.worker();
        write_chunk(
            &mut worker.storage,
            storage::save(ORIGIN, &Chunk::empty(), 0),
        );
        let Some(Loaded::Chunk { mut chunk, .. }) = worker.load(ORIGIN) else {
            panic!("expected the saved chunk");
        };
        chunk.set_block(0, 80, 0, block::GLASS);
        let copy = worker.copies.reserve(chunk.heap_bytes());
        worker.queue_write(ORIGIN, chunk, 1, None, Some(copy));
        fail_write(&mut worker, &requests);
        worker.handle(Request::Unloaded(vec![ORIGIN]));
        assert_eq!(worker.copies.bytes(), 0);
        assert!(
            matches!(worker.load(ORIGIN), Some(Loaded::Chunk { chunk, .. }) if chunk.block(0,80,0)==block::GLASS)
        );
    }

    #[test]
    fn handed_off_chunk_stays_full_across_idle_before_saving() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        generate(&mut worker, &requests, ORIGIN);
        let Loaded::Chunk {
            pos: ORIGIN,
            mut chunk,
            ..
        } = inbox.try_recv().unwrap()
        else {
            panic!("the first chunk should be finished");
        };
        assert!(matches!(&worker.generation, Generation::Staged(p) if p.unsaved(ORIGIN)));
        storage::finish_generating(&mut chunk);
        chunk.set_block(0, 200, 0, block::GLASS);
        flush(&mut worker);

        generate(&mut worker, &requests, ChunkPos { x: 1, z: 0 });
        assert!(
            !worker.pending.contains_key(&ORIGIN),
            "queued a partial over the handed-off chunk"
        );

        worker.handle(Request::Save {
            pos: ORIGIN,
            chunk,
            time: 10,
            copy: None,
        });
        flush(&mut worker);
        assert!(
            matches!(&worker.generation, Generation::Staged(p) if p.handed_off(ORIGIN) && !p.unsaved(ORIGIN))
        );
        let saved = disk_chunk(&mut worker.storage, ORIGIN);
        assert_eq!(&*saved.status, "minecraft:full");
        assert_eq!(
            storage::load(saved, Height::OVERWORLD)
                .unwrap()
                .block(0, 200, 0),
            block::GLASS
        );
    }

    #[test]
    fn saved_features_are_not_decorated_again() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let chunk = Chunk::empty();
        for z in -2..=2 {
            for x in -2..=2 {
                let pos = ChunkPos { x, z };
                let stage = if pos == ORIGIN {
                    Stage::Terrain
                } else {
                    Stage::Decorated
                };
                write_chunk(
                    &mut worker.storage,
                    storage::save_generating(pos, &chunk, stage, 0),
                );
            }
        }

        worker.handle(Request::Load(ORIGIN, Vec::new()));
        worker.advance();
        let job = requests.recv_timeout(HANG).unwrap();
        assert!(matches!(
            &job,
            Request::Generated(Done::Decorated { centre: ORIGIN, .. })
        ));
        worker.handle(job);
        worker.advance();
        let prelit = requests.recv_timeout(HANG).unwrap();
        assert!(matches!(prelit, Request::Prelit(ORIGIN, ..)));
        worker.handle(prelit);
        worker.advance();
        assert!(!worker.is_generating());
        assert!(matches!(
            inbox.try_recv().unwrap(),
            Loaded::Chunk { pos: ORIGIN, .. }
        ));
    }

    #[test]
    fn shutdown_leaves_unpromoted_chunks_ready_to_populate() {
        let world = TestWorld::new();
        let (sender, requests) = channel();
        let (mut worker, inbox) = world.worker_on(sender.clone());
        generate(&mut worker, &requests, ORIGIN);

        sender.send(Request::Shutdown { inbox, time: 20 }).unwrap();
        assert!(worker.run(requests));
        let mut storage = world.storage();
        let ready = disk_chunk(&mut storage, ORIGIN);
        assert_eq!(&*ready.status, "minecraft:features");
        assert_eq!(ready.last_update, 20);
        let neighbour = disk_chunk(&mut storage, ChunkPos { x: -1, z: 0 });
        assert_eq!(&*neighbour.status, "minecraft:features");
    }

    #[test]
    fn structure_starts_survive_early_chunk_generation() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let mut early = storage::save(ORIGIN, &Chunk::empty(), 0);
        early.status = "minecraft:structure_starts".into();
        early.sections.clear();
        let structures = Compound::new()
            .with(
                "starts",
                Compound::new().with(
                    "minecraft:village_plains",
                    Compound::new()
                        .with("ChunkX", 0i32)
                        .with("ChunkZ", 0i32)
                        .with("references", 0i32),
                ),
            )
            .with("References", Compound::new());
        early.extra.insert("structures", structures.clone());
        write_chunk(&mut worker.storage, early);

        generate(&mut worker, &requests, ORIGIN);
        let Loaded::Chunk {
            pos: ORIGIN,
            mut chunk,
            ..
        } = inbox.try_recv().unwrap()
        else {
            panic!("the early chunk should advance to full");
        };
        assert_eq!(chunk.block(0, MIN_Y, 0), block::BEDROCK);
        storage::finish_generating(&mut chunk);
        worker.handle(Request::Save {
            pos: ORIGIN,
            chunk,
            time: 10,
            copy: None,
        });
        flush(&mut worker);
        let full = disk_chunk(&mut worker.storage, ORIGIN);
        assert_eq!(&*full.status, "minecraft:full");
        assert_eq!(
            full.extra
                .compound("structures")
                .and_then(|saved| saved.compound("starts")),
            structures.compound("starts"),
        );
    }

    #[test]
    fn missing_biome_stops_generation_without_replacing_the_saved_chunk() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let mut original = storage::save(ORIGIN, &Chunk::empty(), 0);
        original.status = "minecraft:terrain".into();
        let section = original.sections.iter_mut().find(|s| s.y == 0).unwrap();
        section.biomes.as_mut().unwrap().palette[0] = "test:missing".into();
        let bytes = original.to_bytes().unwrap();
        worker.storage.write(0, 0, &bytes).unwrap();
        generate(&mut worker, &requests, ORIGIN);
        assert!(matches!(inbox.try_recv().unwrap(), Loaded::Failed(ORIGIN)));
        flush(&mut worker);
        assert_eq!(worker.storage.read(0, 0).unwrap().unwrap(), bytes);
    }

    #[test]
    fn unsupported_chunk_status_leaves_the_file_untouched() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let mut original = storage::save(ORIGIN, &Chunk::empty(), 0);
        original.status = "somemod:unknown_stage".into();
        write_chunk(&mut worker.storage, original.clone());

        generate(&mut worker, &requests, ORIGIN);
        assert!(matches!(inbox.try_recv().unwrap(), Loaded::Failed(ORIGIN)));
        generate(&mut worker, &requests, ChunkPos { x: 1, z: 0 });
        assert!(!worker.pending.contains_key(&ORIGIN));
        flush(&mut worker);
        assert_eq!(
            disk_chunk(&mut worker.storage, ORIGIN).into_nbt(),
            original.into_nbt()
        );
    }

    /// Vanilla 26.4's `--forceUpgrade` saves finished chunks as `noise_biomes`
    /// with `retrogen` to rerun `minecraft:biomes`. Loading converts them to
    /// `minecraft:full` without generating over existing blocks, and saving
    /// writes back vanilla 26.4's finished form.
    #[test]
    fn upgraded_chunks_convert_on_load_without_regenerating() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let mut built = Chunk::empty();
        built.set_block(4, 100, 4, block::DIAMOND_BLOCK);
        let mut upgraded = storage::save(ORIGIN, &built, 0);
        upgraded.status = "minecraft:noise_biomes".into();
        upgraded.retrogen = Some(glowberry_anvil::chunk::Retrogen::Rerun {
            target_status: "minecraft:full".into(),
            statuses_to_rerun: vec!["minecraft:biomes".into()],
        });
        for section in &mut upgraded.sections {
            section.biomes = None;
            section.noise_biomes = Some(glowberry_anvil::Paletted {
                palette: vec!["minecraft:desert".into()],
                data: None,
            });
        }
        write_chunk(&mut worker.storage, upgraded);

        generate(&mut worker, &requests, ORIGIN);
        let Loaded::Chunk {
            pos: ORIGIN,
            chunk,
            arrival: Arrival::Saved,
            ..
        } = inbox.try_recv().unwrap()
        else {
            panic!("upgraded full chunk should load directly as full");
        };
        assert_eq!(chunk.block(4, 100, 4), block::DIAMOND_BLOCK);
        assert_eq!(chunk.block(0, MIN_Y, 0), block::AIR);
        assert!(chunk.is_unsaved(10));
        let desert = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
            .unwrap()
            .id_of("minecraft:desert")
            .unwrap() as u16;
        assert_eq!(chunk.biome(8, 100, 8), desert);

        // Generating a neighbour must never overwrite the upgraded chunk.
        generate(&mut worker, &requests, ChunkPos { x: 1, z: 0 });
        assert!(!worker.pending.contains_key(&ORIGIN));

        worker.handle(Request::Save {
            pos: ORIGIN,
            chunk,
            time: 25,
            copy: None,
        });
        flush(&mut worker);
        let resaved = disk_chunk(&mut worker.storage, ORIGIN);
        assert_eq!(&*resaved.status, "minecraft:full");
        assert!(resaved.retrogen.is_none());
        assert!(resaved.sections.iter().all(|s| s.noise_biomes.is_none()));
        assert!(resaved.sections.iter().all(|s| s.biomes.is_some()));
        assert_eq!(
            storage::load(resaved, Height::OVERWORLD)
                .unwrap()
                .block(4, 100, 4),
            block::DIAMOND_BLOCK
        );
    }

    /// Unsupported or corrupt retrogen chunks are still refused and left
    /// untouched on disk, never generated over.
    #[test]
    fn unsupported_retrogen_chunks_are_never_generated_over() {
        let world = TestWorld::new();
        let (mut worker, requests, inbox) = world.worker();
        let mut original = storage::save(ORIGIN, &Chunk::empty(), 0);
        original.status = "minecraft:noise_biomes".into();
        original.retrogen = Some(glowberry_anvil::chunk::Retrogen::Rerun {
            target_status: "minecraft:full".into(),
            statuses_to_rerun: vec!["minecraft:terrain".into()],
        });
        write_chunk(&mut worker.storage, original.clone());

        generate(&mut worker, &requests, ORIGIN);
        assert!(matches!(inbox.try_recv().unwrap(), Loaded::Failed(ORIGIN)));
        generate(&mut worker, &requests, ChunkPos { x: 1, z: 0 });
        assert!(!worker.pending.contains_key(&ORIGIN));
        flush(&mut worker);
        assert_eq!(
            disk_chunk(&mut worker.storage, ORIGIN).into_nbt(),
            original.into_nbt()
        );
    }

    #[test]
    fn saved_wall_answers_each_marked_face_once() {
        use crate::block_entity::LocalPos;

        let world = TestWorld::new();
        let mut regions = world.storage();
        let east = ChunkPos { x: 1, z: 0 };
        let mut wall = Chunk::empty();
        wall.set_block(0, 35, 4, block::STONE);
        let mut saved = storage::save(east, &wall, 0);
        saved.sections.retain(|s| s.y != 3);
        regions.write(1, 0, &saved.to_bytes().unwrap()).unwrap();

        let mut centre = Chunk::empty();
        centre.freeze_worldgen_heightmaps();
        let lichen = block::GLOW_LICHEN.with_str("east", "true").unwrap();
        for y in [35, 51] {
            centre.set_block(15, y, 4, lichen);
            let mark = LocalPos::from_block(BlockPos::new(15, y, 4)).unwrap();
            centre
                .generation
                .as_mut()
                .unwrap()
                .post_processing
                .extend([mark; 2]);
        }

        remember_saved_wall(&mut regions, &mut centre, ORIGIN, east, false).unwrap();
        let answers = &centre.generation.as_ref().unwrap().edge_support;
        assert_eq!(answers.len(), 2);
        assert!(answers.contains(&(BlockPos::new(16, 35, 4), true)));
        assert!(answers.contains(&(BlockPos::new(16, 51, 4), false)));
    }

    #[test]
    fn queued_partial_keeps_frozen_heights_and_shape_updates_on_disk() {
        let world = TestWorld::new();
        let (mut worker, _, _) = world.worker();
        let mut chunk = FlatGenerator::classic().generate();
        chunk.freeze_worldgen_heightmaps();
        chunk.set_block(0, 75, 15, block::STONE);
        let marked = crate::block_entity::LocalPos::from_block(
            glowberry_protocol::packets::block::BlockPos::new(3, 68, 15),
        )
        .unwrap();
        chunk
            .generation
            .as_mut()
            .unwrap()
            .post_processing
            .push(marked);
        worker.queue_write(ORIGIN, Box::new(chunk), 0, Some(Stage::Terrain), None);

        let load = |worker: &mut Worker| {
            let Ok(Stored::Partial(chunk, Stage::Terrain)) = stored(
                &mut worker.storage,
                &worker.pending,
                worker.zoom_seed,
                ORIGIN,
                Height::OVERWORLD,
            ) else {
                panic!("expected saved terrain");
            };
            chunk
        };
        let pending = load(&mut worker);
        flush(&mut worker);
        let saved = load(&mut worker);
        assert_eq!(pending.height(0, 0, 15), 76);
        assert_eq!(saved.worldgen_height(0, 0, 15), -60);
        assert_eq!(
            pending.generation.as_ref().unwrap().heightmaps,
            saved.generation.as_ref().unwrap().heightmaps,
        );
        assert_eq!(saved.generation.as_ref().unwrap().post_processing, [marked]);
    }

    #[test]
    fn features_cross_chunk_borders_and_survive_partial_reload() {
        let world = TestWorld::new();
        let (mut worker, requests, _) = world.worker();
        generate(&mut worker, &requests, ORIGIN);
        let pos = ChunkPos { x: 2, z: -2 };
        let Some(Pending {
            chunk: pending,
            stage: Some(Stage::Terrain),
            ..
        }) = worker.pending.get(&pos)
        else {
            panic!("expected a partially decorated neighbour");
        };
        // This canopy grew from the west before its neighbour decorated.
        let canopy = [(74, 11), (73, 12), (74, 12)].map(|(y, z)| (y, z, pending.block(0, y, z)));
        flush(&mut worker);

        let (mut reopened, _, _) = world.worker();
        let Ok(Stored::Partial(saved, Stage::Terrain)) = stored(
            &mut reopened.storage,
            &reopened.pending,
            reopened.zoom_seed,
            pos,
            Height::OVERWORLD,
        ) else {
            panic!("the neighbour should reload as partial");
        };
        let terrain = Overworld::new(42, true).terrain(&mut Scratch::default(), pos);
        for (y, z, leaves) in canopy {
            assert_eq!(terrain.block(0, y, z), block::AIR);
            assert_eq!(leaves.block(), block::DARK_OAK_LEAVES.block());
            assert_eq!(saved.block(0, y, z), leaves);
        }
    }

    #[test]
    fn stored_skips_conversion_for_full_retrogen_and_converts_partial() {
        let world = TestWorld::new();
        let (mut worker, _, _) = world.worker();

        // A retrogen chunk targeting `full` is recognized as `Stored::Full` from its
        // header without converting sections or reading neighbours. Putting an unknown
        // biome in its section proves `stored()` didn't run full conversion.
        let mut full_rg = storage::save(ORIGIN, &Chunk::empty(), 0);
        full_rg.status = "minecraft:noise_biomes".into();
        full_rg.retrogen = Some(glowberry_anvil::chunk::Retrogen::Rerun {
            target_status: "minecraft:full".into(),
            statuses_to_rerun: vec!["minecraft:biomes".into()],
        });
        for section in &mut full_rg.sections {
            section.biomes = None;
            section.noise_biomes = Some(glowberry_anvil::Paletted {
                palette: vec!["minecraft:not_a_real_biome".into()],
                data: None,
            });
        }
        write_chunk(&mut worker.storage, full_rg);
        assert!(matches!(
            stored(
                &mut worker.storage,
                &worker.pending,
                worker.zoom_seed,
                ORIGIN,
                Height::OVERWORLD,
            ),
            Ok(Stored::Full)
        ));

        // A partial retrogen chunk targeting `terrain` still converts so the pipeline resumes it.
        let pos = ChunkPos { x: 1, z: 0 };
        let mut partial_rg = storage::save(pos, &Chunk::empty(), 0);
        partial_rg.status = "minecraft:noise_biomes".into();
        partial_rg.retrogen = Some(glowberry_anvil::chunk::Retrogen::Rerun {
            target_status: "minecraft:terrain".into(),
            statuses_to_rerun: vec!["minecraft:biomes".into()],
        });
        for section in &mut partial_rg.sections {
            section.biomes = None;
            section.noise_biomes = Some(glowberry_anvil::Paletted {
                palette: vec!["minecraft:plains".into()],
                data: None,
            });
        }
        write_chunk(&mut worker.storage, partial_rg);
        assert!(matches!(
            stored(
                &mut worker.storage,
                &worker.pending,
                worker.zoom_seed,
                pos,
                Height::OVERWORLD,
            ),
            Ok(Stored::Partial(_, Stage::Terrain))
        ));
    }
}
