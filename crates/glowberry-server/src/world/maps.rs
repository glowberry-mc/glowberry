//! The level owns the map index. Dimensions share the live pixels, while
//! the overworld IO queue orders loads, snapshots and id reservations.

mod chest;
mod raster;
mod tracking;

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    task::Poll,
};
#[cfg(not(target_arch = "wasm32"))]
use std::{fs, io, path::Path};

use glowberry_nbt::{Compound, Tag};
#[cfg(not(target_arch = "wasm32"))]
use glowberry_nbt::{Limits, read_gzip_file, write_gzip_file};

use glowberry_data::villagers::MapTarget;
use glowberry_protocol::packets::block::BlockPos;
use glowberry_structures::Structures;

use super::{LevelFile, Request, World, chunk::ChunkPos, storage};
use tracking::Active;

pub(super) const DIRECTORY: &str = "data/minecraft/maps";
const CACHE_SIZE: usize = 128;

/// A search resumes at the next grid cell after a spent reference.
#[derive(Clone, Copy)]
pub(super) struct Query {
    from: BlockPos,
    pub target: MapTarget,
    checked: usize,
    pub assemble: Option<ChunkPos>,
}

pub(super) struct Candidate {
    pub pos: ChunkPos,
    pub starts: Vec<Arc<glowberry_structures::Start>>,
    checked: usize,
}

impl Query {
    pub(super) fn locate(
        mut self,
        structures: &Structures,
        terrain: &impl glowberry_structures::Terrain,
    ) -> Option<Candidate> {
        if let Some(pos) = self.assemble {
            let starts = structures.starts_in(terrain, (pos.x, pos.z));
            // A different member of the weighted set can win this cell.
            if starts
                .iter()
                .any(|s| self.target.structures.contains(&s.id()))
            {
                return Some(Candidate {
                    pos,
                    starts,
                    checked: self.checked,
                });
            }
        }
        let BlockPos { x, z, .. } = self.from;
        // Rings hold strongholds alone, and the nearest is either there
        // or a world without them saved the chunk.
        let ring = (self.checked == 0)
            .then(|| structures.nearest_in_rings(terrain, [x, z], self.target.structures))
            .flatten();
        let (x, z) = if let Some(pos) = ring {
            self.checked = 1;
            pos
        } else {
            structures.exploration_candidate(
                terrain,
                (x >> 4, z >> 4),
                self.target,
                &mut self.checked,
            )?
        };
        Some(Candidate {
            pos: ChunkPos { x, z },
            starts: Vec::new(),
            checked: self.checked,
        })
    }
}

pub(super) struct Locate {
    pub query: Query,
    pub reply: Sender<Option<Candidate>>,
    /// A dolphin's place in the queue. The job keeps it even once the
    /// dolphin has lost interest.
    _turn: Option<Turn>,
}

/// Held by the one landmark search that may be out at a time.
type Turn = Arc<()>;

pub(super) enum Work {
    Locate(Box<Locate>),
    Outline(Box<Header>, Sender<MapFile>),
    Biome(super::locate::BiomeSearch),
    Structure(super::locate::Layout),
}

impl Work {
    pub fn run(self, generator: &dyn super::generation::Staged) -> Option<Request> {
        match self {
            Self::Locate(search) => search.run(generator),
            Self::Outline(header, reply) => {
                let mut file = MapFile::blank(*header);
                generator.outline(&mut file);
                let _ = reply.send(file);
                None
            }
            Self::Biome(search) => search
                .run(generator)
                .map(|rest| Request::MapWork(Self::Biome(rest))),
            Self::Structure(layout) => {
                layout.run(|plan, seed| generator.lay_out(plan, seed));
                None
            }
        }
    }
}

impl Locate {
    /// Send the cheap biome match to IO first. A repeat map can skip
    /// dozens of saved villages without waiting a game tick for each one.
    pub fn run(mut self: Box<Self>, generator: &dyn super::generation::Staged) -> Option<Request> {
        let found = generator.locate(self.query);
        if let Some(candidate) = &found
            && candidate.starts.is_empty()
        {
            self.query.checked = candidate.checked;
            self.query.assemble = None;
            return Some(Request::InspectMap(self, candidate.pos));
        }
        let _ = self.reply.send(found);
        None
    }

    pub fn saved(self, pos: ChunkPos) {
        let _ = self.reply.send(Some(Candidate {
            pos,
            starts: Vec::new(),
            checked: self.query.checked,
        }));
    }
}

pub(super) enum Reference {
    /// The start is there to use, under this id.
    Available(&'static str),
    Taken,
    /// Generation or a queued write already owns the chunk.
    Load,
}

enum Waiting {
    Searching(Receiver<Option<Candidate>>),
    Saving(Receiver<Reference>, ChunkPos),
    Loading(ChunkPos),
    Drawing(Receiver<MapFile>, ChunkPos),
}

pub(crate) struct Search {
    query: Query,
    waiting: Waiting,
    turn: Option<Turn>,
}

impl Search {
    #[cfg(test)]
    pub(crate) fn loading(at: ChunkPos) -> Self {
        let target = MapTarget {
            structures: &[],
            decoration: "",
            radius: 0,
            zoom: 0,
            skip_known: false,
        };
        Self {
            query: Query {
                from: BlockPos::new(at.x << 4, 0, at.z << 4),
                target,
                checked: 0,
                assemble: None,
            },
            waiting: Waiting::Loading(at),
            turn: None,
        }
    }

    /// Keep an in-flight destination when an unrelated player's view moves.
    pub fn load_view(&self) -> Option<super::View> {
        match self.waiting {
            Waiting::Loading(center) => Some(super::View { center, radius: 1 }),
            _ => None,
        }
    }
}

impl World {
    pub(crate) fn searches_maps(&self) -> bool {
        self.dimension == super::Dimension::Overworld
            && self.state().generate_structures
            && self.staged.is_some()
            && self.state().maps.last != i32::MAX
    }

    fn locate(&self, query: Query, turn: Option<Turn>) -> Waiting {
        let (reply, result) = channel();
        self.io.send(Request::MapWork(Work::Locate(Box::new(Locate {
            query,
            reply,
            _turn: turn,
        }))));
        Waiting::Searching(result)
    }

    /// Looks for a landmark to swim to. `None` until the last such search
    /// has left the workers, so any number of dolphins queue one job.
    pub(crate) fn search_landmark(&self, origin: BlockPos, target: MapTarget) -> Option<Search> {
        let turn = &self.state().maps.landmark;
        (Arc::strong_count(turn) == 1).then(|| self.search(origin, target, Some(Arc::clone(turn))))
    }

    pub(crate) fn search_map(&self, origin: BlockPos, target: MapTarget) -> Search {
        self.search(origin, target, None)
    }

    fn search(&self, origin: BlockPos, target: MapTarget, turn: Option<Turn>) -> Search {
        let query = Query {
            from: origin,
            target,
            checked: 0,
            assemble: None,
        };
        Search {
            query,
            waiting: self.locate(query, turn.clone()),
            turn,
        }
    }

    pub(crate) fn poll_map(&mut self, search: &mut Search) -> Poll<Option<Compound>> {
        if let Waiting::Drawing(result, pos) = &search.waiting {
            return match result.try_recv() {
                Ok(file) => Poll::Ready(self.exploration_map(*pos, search.query.target, file)),
                Err(TryRecvError::Empty) => Poll::Pending,
                Err(TryRecvError::Disconnected) => Poll::Ready(None),
            };
        }
        match self.poll_start(search) {
            Poll::Ready(Some((pos, _))) => self.draw_map(search, pos),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }

    /// The chunk and id of the start a search settles on.
    ///
    /// Only the game thread may change loaded starts. The IO thread checks
    /// and stamps unloaded ones in queue order, before any later load.
    pub(crate) fn poll_start(
        &mut self,
        search: &mut Search,
    ) -> Poll<Option<(ChunkPos, &'static str)>> {
        let target = search.query.target;
        let pos = match &search.waiting {
            Waiting::Searching(result) => {
                let candidate = match result.try_recv() {
                    Ok(Some(found)) => found,
                    Ok(None) | Err(TryRecvError::Disconnected) => return Poll::Ready(None),
                    Err(TryRecvError::Empty) => return Poll::Pending,
                };
                let pos = candidate.pos;
                search.query.checked = candidate.checked;
                if self.loaded(pos).is_none() && !self.is_loading(pos) {
                    let (reply, result) = channel();
                    self.io
                        .send(Request::MapReference(Box::new(candidate), target, reply));
                    search.waiting = Waiting::Saving(result, pos);
                    return Poll::Pending;
                }
                pos
            }
            Waiting::Saving(result, pos) => match result.try_recv() {
                Err(TryRecvError::Empty) => return Poll::Pending,
                Err(TryRecvError::Disconnected) => return Poll::Ready(None),
                Ok(Reference::Available(id)) => return Poll::Ready(Some((*pos, id))),
                Ok(Reference::Taken) => return self.next_candidate(search),
                Ok(Reference::Load) => *pos,
            },
            Waiting::Loading(pos) => *pos,
            Waiting::Drawing(..) => unreachable!("only maps are drawn"),
        };
        let Some(chunk) = self.chunk(pos) else {
            search.waiting = Waiting::Loading(pos);
            return Poll::Pending;
        };
        let Some(&id) = target.structures.iter().find(|id| {
            storage::structure_start(chunk, id)
                .is_some_and(|start| usable(start, id, target.skip_known))
        }) else {
            return self.next_candidate(search);
        };
        if target.skip_known {
            storage::reference_for_map(self.chunks.get_mut(&pos).unwrap(), id);
        }
        Poll::Ready(Some((pos, id)))
    }

    fn next_candidate<T>(&self, search: &mut Search) -> Poll<Option<T>> {
        search.waiting = self.locate(search.query, search.turn.clone());
        Poll::Pending
    }

    // Only the winning destination needs a biome survey. Send the pixels
    // straight on to the save queue when the worker returns them.
    fn draw_map(&self, search: &mut Search, pos: ChunkPos) -> Poll<Option<Compound>> {
        let target = search.query.target;
        let (x, z) = (pos.x * 16, pos.z * 16);
        let span = 128_i32 << target.zoom;
        let centre = |pos: i32| (pos + 64).div_euclid(span) * span + span / 2 - 64;
        let map = Header {
            dimension: self.dimension.id().into(),
            scale: target.zoom as i8,
            x: centre(x),
            z: centre(z),
            tracking: None,
            unlimited: Some(1),
            locked: false,
        };
        let (reply, result) = channel();
        self.io
            .send(Request::MapWork(Work::Outline(Box::new(map), reply)));
        search.waiting = Waiting::Drawing(result, pos);
        Poll::Pending
    }

    fn exploration_map(
        &mut self,
        pos: ChunkPos,
        target: MapTarget,
        file: MapFile,
    ) -> Option<Compound> {
        let (x, z) = (pos.x * 16, pos.z * 16);
        let id = self
            .maps()
            .reserve(file.header.clone(), false, Some(file))?;
        let marker = Compound::new()
            .with("type", target.decoration)
            .with("x", f64::from(x))
            .with("z", f64::from(z))
            .with("rotation", 180.0_f32);
        Some(Compound::new().with("minecraft:map_id", id).with(
            "minecraft:map_decorations",
            Compound::new().with("+", marker),
        ))
    }
}

pub(super) fn usable(start: &Compound, id: &str, skip_known: bool) -> bool {
    // Current starts use the compound key alone. Older starts may also
    // store the id or the INVALID sentinel inside the record.
    start.str("id").is_none_or(|saved| saved == id)
        && start
            .list("Children")
            .is_some_and(|pieces| !pieces.is_empty())
        && (!skip_known || start.int("references").unwrap_or(0) == 0)
}

pub(crate) struct Maps {
    last: i32,
    files: Sender<Request>,
    // Remember missing maps too, so a grid edit doesn't keep retrying them.
    headers: VecDeque<(i32, Option<Header>)>,
    // True when a queued frame removal overtook this read.
    pending: HashMap<i32, bool>,
    active: HashMap<i32, Active>,
    chests: Vec<chest::Chest>,
    landmark: Turn,
}

impl Maps {
    pub(super) fn new(last: i32, files: Sender<Request>) -> Self {
        Self {
            last,
            files,
            headers: VecDeque::new(),
            pending: HashMap::new(),
            active: HashMap::new(),
            chests: Vec::new(),
            landmark: Turn::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn evict(&mut self, id: i32) {
        self.active.remove(&id);
        self.headers.retain(|(key, _)| *key != id);
    }

    pub(super) fn loaded(&mut self, id: i32, data: Option<MapFile>) {
        if self.pending.remove(&id) == Some(true) {
            self.request(id);
            return;
        }
        let header = data.as_ref().map(|file| file.header.clone());
        if let Some(file) = data {
            self.active.entry(id).or_insert_with(|| Active::new(file));
        }
        self.remember(id, header);
    }

    fn remember(&mut self, id: i32, header: Option<Header>) {
        self.headers.retain(|(key, _)| *key != id);
        if self.headers.len() == CACHE_SIZE {
            self.headers.pop_front();
        }
        self.headers.push_back((id, header));
    }

    /// None means the table must wait for a reply. Limit outstanding
    /// requests as well as cached results, retrying on the next menu sync.
    pub(crate) fn can_extend(&mut self, id: i32) -> Option<bool> {
        let result = self.cached_extension(id);
        if result.is_none() {
            self.request(id);
        }
        result
    }

    pub(super) fn cached_extension(&self, id: i32) -> Option<bool> {
        if self.last == i32::MAX {
            return Some(false);
        }
        self.cached_header(id)
            .map(|header| header.is_some_and(|map| !map.locked && map.scale < 4))
    }

    /// An empty map centres on the grid with its first edge at -64.
    pub(crate) fn survey(&mut self, dimension: &str, pos: BlockPos) -> Option<i32> {
        let centre = |n: i32| (n + 64).div_euclid(128) * 128;
        let header = Header {
            dimension: dimension.into(),
            x: centre(pos.x),
            z: centre(pos.z),
            scale: 0,
            tracking: None,
            unlimited: None,
            locked: false,
        };
        let id = self.create(header.clone(), false)?;
        self.active.insert(id, Active::new(MapFile::blank(header)));
        Some(id)
    }

    fn open(&mut self, id: i32) -> Option<&mut Active> {
        if !self.active.contains_key(&id) {
            if !matches!(self.cached_header(id), Some(None)) {
                self.request(id);
            }
            return None;
        }
        self.active.get_mut(&id)
    }

    pub(crate) fn has_header(&mut self, id: i32) -> bool {
        match self.cached_header(id) {
            Some(header) => header.is_some(),
            None => {
                self.request(id);
                false
            }
        }
    }

    pub(crate) fn can_lock(&mut self, id: i32) -> bool {
        self.last != i32::MAX
            && self.open(id).is_some_and(|map| {
                map.keep = true;
                !map.file.header.locked
            })
    }

    pub(crate) fn lock(&mut self, source: i32) -> Option<i32> {
        let mut file = self.open(source)?.file.clone();
        if file.header.locked {
            return None;
        }
        file.header.locked = true;
        file.extra.remove("frames");
        let id = self.reserve(file.header.clone(), false, Some(file.clone()))?;
        self.active.insert(id, Active::new(file));
        Some(id)
    }

    pub(super) fn save(&mut self) {
        for (&id, active) in &mut self.active {
            if active.dirty {
                let save = MapSave {
                    first: id,
                    last: id,
                    map: active.file.header.clone(),
                    content: Some(active.file.clone()),
                    allocate: false,
                };
                if self
                    .files
                    .send(Request::File(LevelFile::Maps(Box::new(save))))
                    .is_ok()
                {
                    active.dirty = false;
                }
            }
        }
    }

    fn cached_header(&self, id: i32) -> Option<Option<&Header>> {
        if id < 0 || id > self.last {
            return Some(None);
        }
        if let Some(map) = self.active.get(&id) {
            return Some(Some(&map.file.header));
        }
        if let Some(index) = self.headers.iter().position(|(key, _)| *key == id) {
            let header = &self.headers[index].1;
            return Some(header.as_ref());
        }
        None
    }

    fn request(&mut self, id: i32) {
        if self.pending.len() < CACHE_SIZE
            && let std::collections::hash_map::Entry::Vacant(entry) = self.pending.entry(id)
            && self.files.send(Request::LoadMap(id)).is_ok()
        {
            entry.insert(false);
        }
    }

    pub(crate) fn extend(&mut self, source: i32, shift: bool) -> Option<i32> {
        if let Some(active) = self.active.get(&source) {
            return self.create(active.file.header.extended()?, shift);
        }
        let index = self.headers.iter().position(|(id, _)| *id == source)?;
        let map = self.headers[index].1.as_ref()?.extended()?;
        // Keep the source for the next craft in the same quick move.
        let end = self.headers.len() - 1;
        self.headers.swap(index, end);
        self.create(map, shift)
    }

    fn create(&mut self, map: Header, shift: bool) -> Option<i32> {
        self.reserve(map, shift, None)
    }

    fn reserve(&mut self, map: Header, shift: bool, content: Option<MapFile>) -> Option<i32> {
        let first = self.last.checked_add(1)?;
        // Quick move processes both the moved stack and its copy. Only
        // the first id reaches the player, but both maps persist.
        let last = first.checked_add(i32::from(shift))?;
        let save = MapSave {
            first,
            last,
            map: map.clone(),
            content,
            allocate: true,
        };
        self.files
            .send(Request::File(LevelFile::Maps(Box::new(save))))
            .ok()?;
        self.last = last;
        self.remember(first, Some(map));
        Some(first)
    }
}

#[derive(Clone)]
pub(super) struct Header {
    dimension: Box<str>,
    scale: i8,
    x: i32,
    z: i32,
    tracking: Option<i8>,
    unlimited: Option<i8>,
    locked: bool,
}

impl Header {
    pub(super) fn decode(data: &Compound) -> Option<Self> {
        let scale = data.get("scale").map_or(Some(0), Tag::as_byte)?;
        (0..=4).contains(&scale).then_some(())?;
        Some(Self {
            dimension: data.str("dimension")?.into(),
            scale,
            x: data.int("xCenter")?,
            z: data.int("zCenter")?,
            tracking: data.byte("trackingPosition"),
            unlimited: data.byte("unlimitedTracking"),
            locked: data.byte("locked").unwrap_or(0) != 0,
        })
    }

    fn extended(&self) -> Option<Self> {
        if self.locked || self.scale >= 4 {
            return None;
        }
        let scale = self.scale + 1;
        let span = 128_i64 << scale;
        let centre = |pos: i32| {
            let cell = (i64::from(pos) + 64).div_euclid(span);
            (cell * span + span / 2 - 64) as i32
        };
        Some(Self {
            scale,
            x: centre(self.x),
            z: centre(self.z),
            ..self.clone()
        })
    }
}

#[derive(Clone)]
pub(super) struct MapFile {
    header: Header,
    pixels: Box<[u8; 128 * 128]>,
    extra: Compound,
}

impl MapFile {
    fn blank(header: Header) -> Self {
        Self {
            header,
            pixels: Box::new([0; 128 * 128]),
            extra: Compound::new(),
        }
    }

    pub(super) fn decode(mut data: Compound) -> Option<Self> {
        let header = Header::decode(&data)?;
        let pixels = match data.remove("colors") {
            Some(Tag::ByteArray(bytes)) => bytes
                .iter()
                .map(|&b| b as u8)
                .collect::<Vec<_>>()
                .into_boxed_slice()
                .try_into()
                .ok()?,
            None => Box::new([0; 128 * 128]),
            _ => return None,
        };
        for key in [
            "dimension",
            "scale",
            "xCenter",
            "zCenter",
            "locked",
            "trackingPosition",
            "unlimitedTracking",
        ] {
            data.remove(key);
        }
        Some(Self {
            header,
            pixels,
            extra: data,
        })
    }
}

pub(super) struct MapSave {
    content: Option<MapFile>,
    pub(super) allocate: bool,
    pub(super) first: i32,
    pub(super) last: i32,
    map: Header,
}

impl MapSave {
    pub(super) fn data(&self) -> Compound {
        let mut data = self
            .content
            .as_ref()
            .map(|f| f.extra.clone())
            .unwrap_or_default()
            .with("dimension", self.map.dimension.as_ref())
            .with("scale", self.map.scale)
            .with("xCenter", self.map.x)
            .with("zCenter", self.map.z)
            .with(
                "colors",
                Tag::byte_array(self.content.as_ref().map_or_else(
                    || vec![0; 128 * 128],
                    |f| f.pixels.iter().map(|&b| b as i8).collect(),
                )),
            );
        if self.map.locked {
            data.insert("locked", 1_i8);
        }
        if let Some(value) = self.map.tracking {
            data.insert("trackingPosition", value);
        }
        if let Some(value) = self.map.unlimited {
            data.insert("unlimitedTracking", value);
        }
        data
    }

    pub(super) fn counter(&self) -> Compound {
        Compound::new().with("map", self.last)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn write(&self, world: &Path) -> glowberry_anvil::Result<()> {
        let dir = world.join(DIRECTORY);
        fs::create_dir_all(&dir)?;
        let root = |data: Compound| {
            Tag::compound(
                Compound::new()
                    .with("DataVersion", glowberry_data::WORLD_VERSION)
                    .with("data", data),
            )
        };
        let map = root(self.data());
        for id in self.first..=self.last {
            write_gzip_file(dir.join(format!("{id}.dat")), "", &map)?;
        }
        if self.allocate {
            write_gzip_file(dir.join("last_id.dat"), "", &root(self.counter()))?;
        }
        Ok(())
    }
}

pub(super) fn file_id(name: &str) -> Option<i32> {
    name.strip_suffix(".dat")?.parse().ok()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read(world: &Path, id: i32) -> Option<MapFile> {
    let path = world.join(DIRECTORY).join(format!("{id}.dat"));
    let (_, root) = read_gzip_file(path, Limits::network()).ok()?;
    MapFile::decode(root.into_compound()?.remove("data")?.into_compound()?)
}

/// A crash can leave a new map on disk ahead of the counter.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn last_id(world: &Path) -> glowberry_anvil::Result<i32> {
    let dir = world.join(DIRECTORY);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(-1),
        Err(e) => return Err(e.into()),
    };
    let mut last = -1;
    for entry in entries {
        let entry = entry?;
        if let Some(id) = entry.file_name().to_str().and_then(file_id) {
            last = last.max(id);
        }
    }
    let counter = dir.join("last_id.dat");
    if counter.try_exists()? {
        let (_, root) = read_gzip_file(counter, Limits::network())?;
        let saved = root
            .as_compound()
            .and_then(|root| root.compound("data"))
            .and_then(|data| data.int("map"))
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        last = last.max(saved);
    }
    Ok(last)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
