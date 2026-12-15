//! Drive the ordinary IO worker cooperatively. Its mailbox, pending writes,
//! generation priorities and ordered replies are the same as on a thread.

use std::cell::RefCell;

use super::*;
use crate::world::{chunks::SAVE_BACKLOG, embedded::Files, generation::Staged};
use glowberry_terrain::Scratch;

pub(super) struct Inline {
    requests: Receiver<Request>,
    /// Requests skipped by a login, still ahead of the ordinary inbox.
    deferred: VecDeque<Request>,
    worker: Worker,
    generator: Option<Arc<dyn Staged>>,
    scratch: Option<Scratch>,
}

impl Io {
    pub(in crate::world) fn in_memory(
        files: Files,
        dimension: Dimension,
        terrain: Terrain,
        mobs: Arc<MobRegistry>,
    ) -> Self {
        let (requests, inbox) = channel();
        let (out, loaded) = channel();
        let copies = Copies::default();
        let generator = terrain.staged();
        let regions = |entities| RegionStorage::Memory {
            files: files.clone(),
            dimension,
            entities,
        };
        let worker = Worker::new(
            #[cfg(not(target_arch = "wasm32"))]
            PathBuf::new(),
            dimension,
            regions(false),
            EntityStorage::in_memory(regions(true), mobs),
            Generation::new(terrain, 0, requests.clone()),
            copies.clone(),
            out,
        );
        Self {
            requests,
            loaded,
            copies,
            driver: Driver::Inline(Box::new(Inline {
                requests: inbox,
                deferred: VecDeque::new(),
                worker,
                generator,
                scratch: None,
            })),
        }
    }

    pub(super) fn inline(&mut self) -> Option<&mut Inline> {
        match &mut self.driver {
            Driver::Inline(driver) => Some(driver),
            #[cfg(not(target_arch = "wasm32"))]
            Driver::Thread(_) | Driver::Benchmark => None,
        }
    }

    pub(in crate::world) fn files(&self) -> Option<Files> {
        match &self.driver {
            Driver::Inline(driver) => {
                let (files, _) = driver.worker.storage.memory().expect("inline storage");
                Some(files.clone())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Driver::Thread(_) | Driver::Benchmark => None,
        }
    }

    pub(in crate::world) fn is_inline(&self) -> bool {
        matches!(self.driver, Driver::Inline(_))
    }

    /// Service the read requested by begin_join before the host can enqueue
    /// play packets. Only prior player saves can affect the read. Keep chunk
    /// requests in order for the next tick, within its usual pump limit.
    pub(in crate::world) fn joining_player(&mut self) -> PlayerRead {
        let files = self.files().expect("inline IO");
        let driver = self.inline().expect("inline IO");
        loop {
            let request = driver.requests.try_recv().expect("queued player read");
            match request {
                Request::LoadPlayer { conn, uuid } => {
                    return PlayerRead {
                        conn,
                        data: files.player(uuid),
                        statistics: files.statistics(uuid),
                        advancements: files.advancements(uuid),
                    };
                }
                Request::SavePlayer {
                    uuid,
                    data,
                    statistics,
                    advancements,
                } => files.save_player(uuid, *data, statistics, *advancements),
                other => driver.deferred.push_back(other),
            }
        }
    }

    pub(in crate::world) fn drive(&mut self) {
        let Some(driver) = self.inline() else {
            return;
        };
        driver.pump(64);
        // Bound the expensive work independently of the size of a new view.
        for _ in 0..4 {
            let Generation::Staged(pipeline) = &driver.worker.generation else {
                break;
            };
            let Some(job) = pipeline.take_job() else {
                break;
            };
            let generator = driver.generator.as_deref().expect("staged terrain");
            if let super::super::generation::Job::MapWork(search) = job {
                if let Some(request) = search.run(generator) {
                    driver.worker.handle(request);
                }
                continue;
            }
            let worker = RefCell::new(&mut driver.worker);
            let done = job.run(generator, &mut driver.scratch, &|spots, claim| {
                worker.borrow_mut().claim_spawner(spots, claim)
            });
            driver.worker.handle(Request::Generated(done));
            driver.worker.advance();
        }
        if !driver.worker.is_generating() {
            driver.scratch = None;
        }
        for _ in 0..SAVE_BACKLOG {
            if driver.worker.order.is_empty() {
                break;
            }
            driver.worker.write_next();
            driver.worker.advance();
        }
    }
}

impl Inline {
    fn pump(&mut self, limit: usize) {
        for _ in 0..limit {
            if self.worker.copies_come_first() {
                self.worker.write_next();
                continue;
            }
            let Some(request) = self
                .deferred
                .pop_front()
                .or_else(|| self.requests.try_recv().ok())
            else {
                break;
            };
            self.worker.handle(request);
            self.worker.advance();
        }
        if self.deferred.is_empty() {
            self.deferred = VecDeque::new();
        }
    }

    pub(super) fn flush(&mut self) {
        // Flush is already in the queue. Nobody else can enqueue while
        // we're here, and the generation pool has no background workers.
        self.pump(usize::MAX);
    }

    pub(super) fn finish(mut self, inbox: Receiver<Loaded>, time: i64) -> bool {
        // No more requests can arrive. Abandon returns every queued loan
        // to the pipeline, so there are no outstanding jobs to wait for.
        self.pump(usize::MAX);
        self.worker.save_unclaimed(&self.requests, inbox, time);
        while !self.worker.order.is_empty() {
            self.worker.write_next();
        }
        !self.worker.failed
    }
}

pub(in crate::world) enum RegionStorage {
    #[cfg(not(target_arch = "wasm32"))]
    Disk(glowberry_anvil::RegionStorage),
    Memory {
        files: Files,
        dimension: Dimension,
        entities: bool,
    },
}

impl RegionStorage {
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::world) fn new(dir: PathBuf, compression: Compression, limit: usize) -> Self {
        Self::Disk(glowberry_anvil::RegionStorage::new(dir, compression, limit))
    }

    pub(in crate::world) fn read(
        &mut self,
        x: i32,
        z: i32,
    ) -> glowberry_anvil::Result<Option<Vec<u8>>> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(disk) => disk.read(x, z),
            Self::Memory {
                files,
                dimension,
                entities,
            } => files.read_chunk(*dimension, *entities, x, z),
        }
    }

    pub(in crate::world) fn write(
        &mut self,
        x: i32,
        z: i32,
        bytes: &[u8],
    ) -> glowberry_anvil::Result<()> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(disk) => disk.write(x, z, bytes),
            Self::Memory {
                files,
                dimension,
                entities,
            } => files.write_chunk(*dimension, *entities, x, z, Some(bytes)),
        }
    }

    pub(in crate::world) fn clear(&mut self, x: i32, z: i32) -> glowberry_anvil::Result<()> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(disk) => disk.clear(x, z),
            Self::Memory {
                files,
                dimension,
                entities,
            } => files.write_chunk(*dimension, *entities, x, z, None),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn close_all(&mut self) {
        if let Self::Disk(disk) = self {
            disk.close_all()
        }
    }

    fn memory(&self) -> Option<(&Files, Dimension)> {
        match self {
            Self::Memory {
                files, dimension, ..
            } => Some((files, *dimension)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(_) => None,
        }
    }

    pub(super) fn handle_file(&self, request: Request, loaded: &Sender<Loaded>) -> Option<Request> {
        let Some((files, dimension)) = self.memory() else {
            return Some(request);
        };
        match request {
            Request::File(file) => files.save_level(file),
            Request::RemoveMapFrame(id, pos) => {
                if let Some(file) = files
                    .map_file(id)
                    .and_then(|map| map.without_frame(id, pos))
                {
                    files.save_level(file);
                }
            }
            Request::LoadMap(id) => {
                let _ = loaded.send(Loaded::Map(id, files.map_file(id)));
            }
            Request::SaveDimensionData(file, data) => {
                files.save_dimension_data(dimension, file, data)
            }
            Request::SavePortals(blocks) => files.save_portals(dimension, blocks),
            Request::LoadPlayer { conn, uuid } => {
                let data = files.player(uuid);
                let _ = loaded.send(Loaded::Player(PlayerRead {
                    conn,
                    data,
                    statistics: files.statistics(uuid),
                    advancements: files.advancements(uuid),
                }));
            }
            Request::SavePlayer {
                uuid,
                data,
                statistics,
                advancements,
            } => files.save_player(uuid, *data, statistics, *advancements),
            other => return Some(other),
        }
        None
    }
}
