//! Map ids belong to the level. Only the IO worker handles pixels, even
//! when a player extends a map from another dimension.

use std::{
    collections::VecDeque,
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
use glowberry_protocol::packets::{
    block::BlockPos,
    inventory::{MapDecoration, MapItemData},
};
use glowberry_structures::Structures;

use super::{FastSet, LevelFile, Request, World, chunk::ChunkPos, storage};

pub(super) const DIRECTORY: &str = "data/minecraft/maps";
const CACHE_SIZE: usize = 128;

/// A search resumes at the next grid cell after a spent reference.
#[derive(Clone, Copy)]
pub(super) struct Query {
    from: ChunkPos,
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
        let (x, z) = structures.exploration_candidate(
            terrain,
            (self.from.x, self.from.z),
            self.target,
            &mut self.checked,
        )?;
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
    Available,
    Taken,
    /// Generation or a queued write already owns the chunk.
    Load,
}

enum Waiting {
    Searching(Receiver<Option<Candidate>>),
    Saving(Receiver<Reference>, ChunkPos),
    Loading(ChunkPos),
}

pub(crate) struct Search {
    query: Query,
    waiting: Waiting,
}

impl Search {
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

    fn locate(&self, query: Query) -> Waiting {
        let (reply, result) = channel();
        self.io
            .send(Request::Locate(Box::new(Locate { query, reply })));
        Waiting::Searching(result)
    }

    pub(crate) fn search_map(&self, origin: BlockPos, target: MapTarget) -> Search {
        let query = Query {
            from: ChunkPos::of_block(origin),
            target,
            checked: 0,
            assemble: None,
        };
        Search {
            query,
            waiting: self.locate(query),
        }
    }

    /// Only the game thread may change loaded starts. The IO thread checks
    /// and stamps unloaded ones in queue order, before any later load.
    pub(crate) fn poll_map(&mut self, search: &mut Search) -> Poll<Option<Compound>> {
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
                Ok(Reference::Available) => return Poll::Ready(self.exploration_map(*pos, target)),
                Ok(Reference::Taken) => return self.next_candidate(search),
                Ok(Reference::Load) => *pos,
            },
            Waiting::Loading(pos) => *pos,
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
        Poll::Ready(self.exploration_map(pos, target))
    }

    fn next_candidate(&self, search: &mut Search) -> Poll<Option<Compound>> {
        search.waiting = self.locate(search.query);
        Poll::Pending
    }

    fn exploration_map(&mut self, pos: ChunkPos, target: MapTarget) -> Option<Compound> {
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
        };
        let id = self.maps().create(map, false)?;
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
    pending: FastSet<i32>,
}

impl Maps {
    pub(super) fn new(last: i32, files: Sender<Request>) -> Self {
        Self {
            last,
            files,
            headers: VecDeque::new(),
            pending: FastSet::default(),
        }
    }

    pub(super) fn loaded(&mut self, id: i32, header: Option<Header>) {
        self.pending.remove(&id);
        if self.headers.len() == CACHE_SIZE {
            self.headers.pop_front();
        }
        self.headers.push_back((id, header));
    }

    /// None means the table must wait for a reply. Limit outstanding
    /// requests as well as cached results, retrying on the next menu sync.
    pub(crate) fn can_extend(&mut self, id: i32) -> Option<bool> {
        if self.last == i32::MAX {
            return Some(false);
        }
        self.header(id)
            .map(|header| header.is_some_and(|map| map.scale < 4))
    }

    pub(crate) fn decorations(&mut self, id: i32, markers: &Compound) -> Option<MapItemData> {
        let map = self.header(id)??;
        let types = glowberry_data::StaticRegistry::get("minecraft:map_decoration_type")?;
        let axis = |block: f64, centre: i32| {
            let offset = (block - f64::from(centre)) / f64::from(1 << map.scale);
            (offset.abs() <= 63.0).then_some((2.0 * offset + 0.5) as i8)
        };
        let decorations = markers
            .iter()
            .filter_map(|(_, tag)| {
                let marker = tag.as_compound()?;
                Some(MapDecoration {
                    kind: types.id_of(marker.str("type")?)? as i32,
                    x: axis(marker.double("x")?, map.x)?,
                    z: axis(marker.double("z")?, map.z)?,
                    rotation: ((marker.float("rotation")? / 22.5).round() as i8) & 15,
                })
            })
            .collect();
        Some(MapItemData {
            id,
            scale: map.scale,
            decorations,
        })
    }

    fn header(&mut self, id: i32) -> Option<Option<&Header>> {
        if id < 0 || id > self.last {
            return Some(None);
        }
        if let Some((_, header)) = self.headers.iter().find(|(key, _)| *key == id) {
            return Some(header.as_ref());
        }
        if self.pending.len() < CACHE_SIZE
            && self.pending.insert(id)
            && self.files.send(Request::LoadMap(id)).is_err()
        {
            self.pending.remove(&id);
            return Some(None);
        }
        None
    }

    pub(crate) fn extend(&mut self, source: i32, shift: bool) -> Option<i32> {
        let index = self.headers.iter().position(|(id, _)| *id == source)?;
        let map = self.headers[index].1.as_ref()?.extended()?;
        // Keep the source for the next craft in the same quick move.
        let end = self.headers.len() - 1;
        self.headers.swap(index, end);
        self.create(map, shift)
    }

    fn create(&mut self, map: Header, shift: bool) -> Option<i32> {
        let first = self.last.checked_add(1)?;
        // Quick move processes both the moved stack and its copy. Only
        // the first id reaches the player, but both maps persist.
        let last = first.checked_add(i32::from(shift))?;
        let save = MapSave {
            first,
            last,
            map: map.clone(),
        };
        self.files
            .send(Request::File(LevelFile::Maps(Box::new(save))))
            .ok()?;
        self.last = last;
        self.loaded(first, Some(map));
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
        })
    }

    fn extended(&self) -> Option<Self> {
        if self.scale >= 4 {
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

pub(super) struct MapSave {
    pub(super) first: i32,
    pub(super) last: i32,
    map: Header,
}

impl MapSave {
    pub(super) fn data(&self) -> Compound {
        let mut data = Compound::new()
            .with("dimension", self.map.dimension.as_ref())
            .with("scale", self.map.scale)
            .with("xCenter", self.map.x)
            .with("zCenter", self.map.z)
            .with("colors", Tag::byte_array(vec![0; 128 * 128]));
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
        write_gzip_file(dir.join("last_id.dat"), "", &root(self.counter()))?;
        Ok(())
    }
}

pub(super) fn file_id(name: &str) -> Option<i32> {
    name.strip_suffix(".dat")?.parse().ok()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read(world: &Path, id: i32) -> Option<Header> {
    let path = world.join(DIRECTORY).join(format!("{id}.dat"));
    let (_, root) = read_gzip_file(path, Limits::network()).ok()?;
    Header::decode(root.as_compound()?.compound("data")?)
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
