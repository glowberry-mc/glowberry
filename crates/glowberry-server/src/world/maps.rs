//! Map ids belong to the level. Only the IO worker handles pixels, even
//! when a player extends a map from another dimension.

use std::{collections::VecDeque, sync::mpsc::Sender};
#[cfg(not(target_arch = "wasm32"))]
use std::{fs, io, path::Path};

use glowberry_nbt::{Compound, Tag};
#[cfg(not(target_arch = "wasm32"))]
use glowberry_nbt::{Limits, read_gzip_file, write_gzip_file};

use super::{FastSet, LevelFile, Request};

pub(super) const DIRECTORY: &str = "data/minecraft/maps";
const CACHE_SIZE: usize = 128;
const EXPLORED: &str = "glowberry:explored";

impl super::World {
    /// A failed search spends neither a map id nor a structure reference.
    pub(crate) fn exploration_map(
        &mut self,
        origin: glowberry_protocol::packets::block::BlockPos,
        target: glowberry_data::villagers::MapTarget,
    ) -> Option<Compound> {
        use super::{Dimension, chunk::ChunkPos, storage};

        if self.dimension != Dimension::Overworld || !self.state().generate_structures {
            return None;
        }
        let from = ChunkPos::of_block(origin);
        let known = |id: &str, pos: ChunkPos| {
            target.skip_known
                && self
                    .state()
                    .level
                    .data
                    .compound(EXPLORED)
                    .and_then(|starts| starts.long_array(id))
                    .is_some_and(|starts| starts.binary_search(&pack(pos)).is_ok())
        };
        let saved = |pos: ChunkPos, id: &str| {
            self.loaded(pos)
                .and_then(|chunk| storage::structure_start(chunk, id))
                .is_some_and(|start| {
                    start.str("id").is_none_or(|saved| saved == id)
                        && start
                            .list("Children")
                            .is_some_and(|pieces| !pieces.is_empty())
                        && (!target.skip_known || start.int("references").unwrap_or(0) == 0)
                })
        };
        let (structure, pos) = if let Some(generator) = &self.overworld {
            generator.exploration_target(from, target, |id, pos| {
                !known(id, pos) && (self.loaded(pos).is_none() || saved(pos, id))
            })?
        } else {
            // Flat worlds only have starts when imported from another world.
            self.chunks
                .keys()
                .filter_map(|pos| {
                    let id = target
                        .structures
                        .iter()
                        .copied()
                        .find(|id| saved(pos, id))?;
                    Some((id, pos))
                })
                .min_by_key(|&(_, pos)| {
                    let dx = i64::from(pos.x) - i64::from(from.x);
                    let dz = i64::from(pos.z) - i64::from(from.z);
                    (dx * dx + dz * dz, pos.x, pos.z)
                })?
        };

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
        if target.skip_known {
            if let Some(chunk) = self.chunks.get_mut(&pos) {
                storage::reference_for_map(chunk, structure);
            }
            // A normal world's generator can find the same start again
            // while its chunk is on disk, or before it has ever loaded.
            if self.overworld.is_some() {
                let level = &mut self.state_mut().level.data;
                if level.compound(EXPLORED).is_none() {
                    level.insert(EXPLORED, Compound::new());
                }
                let explored = level.compound_mut(EXPLORED).unwrap();
                let mut starts = explored.long_array(structure).unwrap_or_default().to_vec();
                let key = pack(pos);
                starts.insert(starts.partition_point(|&p| p < key), key);
                explored.insert(structure, starts);
            }
        }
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

fn pack(pos: super::chunk::ChunkPos) -> i64 {
    i64::from(pos.x as u32) | (i64::from(pos.z) << 32)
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
        if id < 0 || id > self.last || self.last == i32::MAX {
            return Some(false);
        }
        if let Some((_, header)) = self.headers.iter().find(|(key, _)| *key == id) {
            return Some(header.as_ref().is_some_and(|map| map.scale < 4));
        }
        if self.pending.len() < CACHE_SIZE
            && self.pending.insert(id)
            && self.files.send(Request::LoadMap(id)).is_err()
        {
            self.pending.remove(&id);
            return Some(false);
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
