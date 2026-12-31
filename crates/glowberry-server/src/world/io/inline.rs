//! Drive the ordinary IO worker cooperatively. Its mailbox, pending writes,
//! generation priorities and ordered replies are the same as on a thread.

use std::cell::RefCell;

use super::*;
use crate::world::{
    chunks::SAVE_BACKLOG,
    embedded::{Files, WorldgenJob, jobs::Loans},
    generation::{Job, Staged},
};
use glowberry_terrain::Scratch;

pub(super) struct Inline {
    requests: Receiver<Request>,
    /// Requests skipped by a login, still ahead of the ordinary inbox.
    deferred: VecDeque<Request>,
    worker: Worker,
    generator: Option<Arc<dyn Staged>>,
    scratch: Option<Scratch>,
    loans: Option<Box<Loans>>,
}

impl Io {
    pub(in crate::world) fn in_memory(
        files: Files,
        dimension: Dimension,
        terrain: Terrain,
        seed: i64,
        mobs: Arc<MobRegistry>,
        homes: Homes,
    ) -> Self {
        let regions = |entities| RegionStorage::Memory {
            files: files.clone(),
            dimension,
            entities,
        };
        let loans = files
            .external_worldgen()
            .filter(|_| terrain.staged().is_some())
            .map(|base| Box::new(Loans::new(dimension, &terrain, base)));
        Self::driven(
            #[cfg(not(target_arch = "wasm32"))]
            PathBuf::new(),
            dimension,
            terrain,
            seed,
            regions(false),
            EntityStorage::with_regions(regions(true), mobs, homes),
            loans,
        )
    }

    /// The files of a real world folder, read and written on this thread.
    #[cfg(test)]
    pub(super) fn on_this_thread(
        world: PathBuf,
        dimension: Dimension,
        terrain: Terrain,
        seed: i64,
        mobs: Arc<MobRegistry>,
        homes: Homes,
    ) -> Self {
        let folder = dimension.folder(&world);
        let regions = folder.join("region");
        Self::driven(
            world,
            dimension,
            terrain,
            seed,
            RegionStorage::new(regions, homes.regions, MAX_OPEN_REGIONS),
            EntityStorage::new(&folder, mobs, homes),
            None,
        )
    }

    fn driven(
        #[cfg(not(target_arch = "wasm32"))] world: PathBuf,
        dimension: Dimension,
        terrain: Terrain,
        seed: i64,
        regions: RegionStorage,
        entities: EntityStorage,
        loans: Option<Box<Loans>>,
    ) -> Self {
        let (requests, inbox) = channel();
        let (out, loaded) = channel();
        let copies = Copies::default();
        let generator = terrain.staged();
        let mut generation = Generation::new(terrain, 0, requests.clone());
        if let Generation::Staged(pipeline) = &mut generation {
            pipeline.prelight = loans.is_some();
        }
        let worker = Worker::new(
            #[cfg(not(target_arch = "wasm32"))]
            world,
            dimension,
            regions,
            entities,
            generation,
            glowberry_terrain::zoom_seed(seed),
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
                loans,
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
                let (files, _) = driver.worker.storage.memory()?;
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
                        waiting_for_bed: false,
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
                } => {
                    driver.worker.entities.player_saved(uuid, &data);
                    files.save_player(uuid, data.data, statistics, *advancements);
                }
                other => driver.deferred.push_back(other),
            }
        }
    }

    pub(in crate::world) fn has_loans(&self) -> bool {
        match &self.driver {
            Driver::Inline(driver) => driver.loans.as_ref().is_some_and(|loans| !loans.is_empty()),
            #[cfg(not(target_arch = "wasm32"))]
            _ => false,
        }
    }

    pub(in crate::world) fn take_job(&mut self, peaceful: bool) -> Option<WorldgenJob> {
        let driver = self.inline()?;
        driver.loans.as_ref()?;
        loop {
            let Generation::Staged(pipeline) = &driver.worker.generation else {
                return None;
            };
            let job = pipeline.take_job()?;
            // Saved early starts and exploration maps need the local store.
            if matches!(job, Job::MapWork(_) | Job::Terrain(_, Some(_))) {
                driver.run(job);
                continue;
            }
            let loans = driver.loans.as_mut()?;
            let issued = loans.issue(job, peaceful);
            if loans.len() > 1
                && let Generation::Staged(pipeline) = &mut driver.worker.generation
            {
                pipeline.parallel_workers = true;
            }
            return Some(issued);
        }
    }

    pub(in crate::world) fn complete_job(&mut self, bytes: &[u8]) -> bool {
        let driver = self.inline().unwrap();
        let Some(result) = driver
            .loans
            .as_mut()
            .and_then(|loans| loans.complete(bytes, driver.worker.height))
        else {
            return false;
        };
        match result {
            Ok(request) => {
                driver.worker.handle(request);
                driver.worker.advance();
            }
            Err(job) => driver.run(job),
        }
        true
    }

    pub(in crate::world) fn snapshot_partials(
        &mut self,
        files: &Files,
        dimension: Dimension,
    ) -> Result<(), String> {
        let replies: Vec<_> = self.loaded.try_iter().collect();
        let driver = self.inline().expect("embedded snapshot");
        let mut buf = Vec::new();
        let mut result = Ok(());
        let mut save = |pos: ChunkPos, chunk: &Chunk, stage| {
            if result.is_ok() {
                result = storage::save_bytes(pos, chunk, Some(stage), 0, &mut buf)
                    .and_then(|()| files.write_chunk(dimension, false, pos.x, pos.z, Some(&buf)))
                    .map_err(|e| e.to_string());
            }
        };
        if let Generation::Staged(pipeline) = &driver.worker.generation {
            pipeline.visit_partials(&mut save);
        }
        for (pos, chunk) in driver.worker.ready_prelights.values() {
            save(*pos, chunk, Stage::Decorated);
        }
        // A completed light job can be waiting for the next game tick.
        for reply in replies {
            if let Loaded::Chunk {
                pos,
                ref chunk,
                arrival: Arrival::Decorated,
                ..
            } = reply
            {
                save(pos, chunk, Stage::Decorated);
            }
            let _ = driver.worker.loaded.send(reply);
        }
        result
    }

    pub(in crate::world) fn drive(&mut self) {
        let Some(driver) = self.inline() else {
            return;
        };
        driver.pump(64);
        // Bound the expensive work independently of the size of a new view.
        for _ in 0..if driver.loans.is_some() { 0 } else { 4 } {
            let Generation::Staged(pipeline) = &driver.worker.generation else {
                break;
            };
            let Some(job) = pipeline.take_job() else {
                break;
            };
            driver.run(job);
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
            #[cfg(test)]
            count_work();
        }
    }
}

#[cfg(test)]
thread_local! {
    static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The requests, jobs and writes this thread's worlds have been through, so
/// a test can tell a slow wait from a hopeless one.
#[cfg(test)]
pub(in crate::world) fn work_done() -> u64 {
    WORK.get()
}

#[cfg(test)]
fn count_work() {
    WORK.set(WORK.get() + 1);
}

impl Inline {
    fn run(&mut self, job: Job) {
        #[cfg(test)]
        count_work();
        let generator = self.generator.as_deref().expect("staged terrain");
        if let Job::MapWork(search) = job {
            if let Some(request) = search.run(generator) {
                self.worker.handle(request);
            }
            return;
        }
        let worker = RefCell::new(&mut self.worker);
        let done = job.run(generator, &mut self.scratch, &|spots, claim| {
            worker.borrow_mut().claim_spawner(spots, claim)
        });
        self.worker.handle(Request::Generated(done));
        self.worker.advance();
    }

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
            #[cfg(test)]
            count_work();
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
        // No worker can claim queued lighting after shutdown. Return those
        // chunks as decorated partials through the ordinary promotion inbox.
        if self.loans.is_some() {
            while self.worker.in_flight_prelights != 0 {
                let Generation::Staged(pipeline) = &self.worker.generation else {
                    unreachable!()
                };
                match pipeline.take_job() {
                    Some(Job::Prelight(pos, seq, region, _)) => {
                        self.worker.handle(Request::Prelit(pos, seq, region, None));
                    }
                    // A search can get a turn before the last light job.
                    Some(Job::MapWork(_)) => continue,
                    _ => unreachable!(),
                }
            }
        }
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
    pub(in crate::world) fn new(
        dir: PathBuf,
        options: impl Into<glowberry_anvil::RegionOptions>,
        limit: usize,
    ) -> Self {
        Self::Disk(glowberry_anvil::RegionStorage::new(dir, options, limit))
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

    pub(in crate::world) fn read_into(
        &mut self,
        x: i32,
        z: i32,
        scratch: &mut glowberry_anvil::ReadScratch,
    ) -> glowberry_anvil::Result<bool> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Disk(disk) => disk.read_into(x, z, scratch),
            Self::Memory {
                files,
                dimension,
                entities,
            } => match files.read_chunk(*dimension, *entities, x, z)? {
                Some(bytes) => {
                    scratch.set_bytes(&bytes);
                    Ok(true)
                }
                None => Ok(false),
            },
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
    pub(in crate::world) fn sync(&mut self) -> glowberry_anvil::Result<()> {
        match self {
            Self::Disk(disk) => disk.sync(),
            Self::Memory { .. } => Ok(()),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn close_all(&mut self) {
        if let Self::Disk(disk) = self {
            disk.close_all()
        }
    }

    pub(super) fn memory(&self) -> Option<(&Files, Dimension)> {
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
            #[cfg(unix)]
            Request::CheckDiskSpace => {}
            Request::File(file) => files.save_level(file),
            Request::RemoveMapFrame(id, pos) => {
                if let Some(file) = files
                    .map_file(id)
                    .and_then(|map| map.without_frame(id, pos))
                {
                    files.save_level(file);
                }
            }
            Request::Structures(errand) => errand.run(files),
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
                    waiting_for_bed: false,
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
            } => files.save_player(uuid, data.data, statistics, *advancements),
            other => return Some(other),
        }
        None
    }
}
