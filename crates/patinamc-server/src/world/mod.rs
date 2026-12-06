//! World state, owned by the game thread.
//!
//! Chunks live in vanilla's 26.3 layout under the world folder:
//! `level.dat`, then `dimensions/minecraft/overworld/region/r.<x>.<z>.mca`.
//! Loading and saving happen on the chunk IO thread (`io.rs`); the game
//! thread asks for chunks, installs them once they arrive and hands over
//! chunks to save.
//!
//! Light is settled once per tick by the light engine, after new chunks are
//! installed, so every chunk is lit before it is sent.

pub mod chunk;
pub mod flat;
mod io;
pub mod palette;
mod storage;

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    hash::{BuildHasherDefault, Hasher},
    io::Write,
    path::{Path, PathBuf},
};

use bytes::Bytes;
use chunk::{Chunk, ChunkPos, LIGHT_HEIGHT, MIN_Y};
use flat::FlatGenerator;
use io::{Io, Request};
use patinamc_anvil::{LevelData, level::Spawn};
use patinamc_data::{BlockState, block};
use patinamc_data::{VERSION_NAME, WORLD_VERSION};
use patinamc_nbt::Limits;
use patinamc_protocol::{
    encode,
    packets::{block::BlockPos, play::LightUpdate},
};
use tracing::{error, info};

/// Chunk positions hash with a rotate and a multiply: the light engine
/// looks chunks up for every voxel it crosses a chunk border into.
#[derive(Default)]
pub struct ChunkHasher(u64);

impl Hasher for ChunkHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(u64::from(b)));
    }

    fn write_i32(&mut self, value: i32) {
        self.write_u64(u64::from(value as u32));
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}


/// The loaded chunks, as the light engine sees them.

impl LightWorld for Loaded<'_> {
    type Chunk = Chunk;

    fn chunk(&self, x: i32, z: i32) -> Option<&Chunk> {
        self.0.get(&ChunkPos { x, z })
    }

    fn chunk_mut(&mut self, x: i32, z: i32) -> Option<&mut Chunk> {
        self.0.get_mut(&ChunkPos { x, z })
    }
}

pub struct World {
    /// Asked of the IO thread and not back yet.
    loading: HashSet<ChunkPos>,
    /// On disk but unreadable. Shown as empty and never saved, so the stored
    /// copy survives for repair.
    failed: HashSet<ChunkPos>,
    io: Io,
    level: LevelData,
    /// Game time in ticks, as `level.dat` stores it.
    time: i64,
    spawn: Spawn,
    flat: bool,
    /// Held for as long as the world is open.
    _lock: File,
}

impl World {
    /// Opens the world in `dir`, creating a flat one if there is none.
    pub fn open(dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let lock = lock(dir)?;
        let generator = FlatGenerator::classic();
        let level = match LevelData::read(dir) {
            Ok(Some(level)) => {
                let version = level.data_version();
                if version != Some(WORLD_VERSION) {
                    return Err(format!(
                        "{} was saved with data version {version:?}, but PatinaMC only reads \
                         {WORLD_VERSION} ({VERSION_NAME}). Open it in vanilla {VERSION_NAME} \
                         once to upgrade it",
                        dir.display()
                    ));
                }
                level
            }
            Ok(None) => {
                let name = dir
                    .file_name()
                    .map_or("world".into(), |n| n.to_string_lossy());
                let spawn = Spawn {
                    pos: [0, generator.surface_y(), 0],
                    yaw: 0.0,
                    pitch: 0.0,
                };
                let mut level = LevelData::new(&name, VERSION_NAME, WORLD_VERSION, spawn);
                level.mark_saved(0, BRAND);
                level
                    .write(dir)
                    .map_err(|e| format!("writing level.dat: {e}"))?;
                info!(path = %dir.display(), "created a new flat world");
                level
            }
            Err(e) => return Err(format!("reading level.dat in {}: {e}", dir.display())),
        };
        let spawn = level.spawn().unwrap_or(Spawn {
            pos: [0, generator.surface_y(), 0],
            yaw: 0.0,
            pitch: 0.0,
        });
        Ok(Self {
            loading: HashSet::new(),
            failed: HashSet::new(),
            io: Io::start(dir.to_owned(), generator),
            time: level.time(),
            level,
            spawn,
            flat: is_flat(dir),
            _lock: lock,
        })
    }

    pub fn spawn(&self) -> Spawn {
        self.spawn
    }

    /// Whether the client should treat this as a superflat world, which
    /// moves its horizon and void fog.
    pub fn is_flat(&self) -> bool {
        self.flat
    }

    pub fn sea_level(&self) -> i32 {
        if self.flat { -63 } else { 63 }
    }

    /// Advances game time, installs chunks the IO thread has finished and
    /// settles light.
    pub fn tick(&mut self) {
        self.time += 1;
        for loaded in self.io.loaded() {
            let pos = match loaded {
                io::Loaded::Chunk(pos, chunk) => {
                    self.chunks.insert(pos, *chunk);
                    pos
                }
                io::Loaded::Failed(pos) => {
                    self.failed.insert(pos);
                    self.chunks.insert(pos, Chunk::empty());
                    pos
                }
            };
            self.loading.remove(&pos);
            self.light.chunk_loaded(pos.x, pos.z);
        }
        self.light.drain(&mut Loaded(&mut self.chunks));
    }

    /// A chunk that is already loaded, without asking for it to load.
    pub fn loaded(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.get(&pos)
    }

    /// The block at a world position. Outside the world, or in a chunk that
    /// isn't loaded, that is void air.
    pub fn block(&self, pos: BlockPos) -> BlockState {
        if !(MIN_Y..MIN_Y + chunk::HEIGHT).contains(&pos.y) {
            return block::VOID_AIR;
        }
        self.chunks
            .get(&ChunkPos::of_block(pos))
            .map_or(block::VOID_AIR, |chunk| {
                chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
            })
    }

    /// Sets a block and queues its light, which settles on the next tick.
    /// Returns the block that was there, or `None` if the chunk isn't loaded
    /// or the position is outside the world.
    ///
    /// Every block change in the world goes through here.
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        if !(MIN_Y..MIN_Y + chunk::HEIGHT).contains(&pos.y) {
            return None;
        }
        let chunk = self.chunks.get_mut(&ChunkPos::of_block(pos))?;
        let old = chunk.set_block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize, state);
        if old != state {
            self.light.block_changed(pos.x, pos.y, pos.z);
        }
        Some(old)
    }

    /// `light_update` packets for chunks whose light changed since the last
    /// call, for those `wanted` asks for. Each is encoded once, to be sent to
    /// every player that needs it.
    pub fn light_updates(
        &mut self,
        mut wanted: impl FnMut(ChunkPos) -> bool,
    ) -> Vec<(ChunkPos, Bytes)> {
        let mut updates = Vec::new();
        for [x, z] in self.light.changed_chunks() {
            let pos = ChunkPos { x, z };
            let Some(chunk) = self.chunks.get_mut(&pos) else {
                continue;
            };
            let changed = chunk.light.take_changed();
            if changed != [0, 0] && wanted(pos) {
                let light = chunk.light.packet_data(changed);
                updates.push((
                    pos,
                    encode(&LightUpdate {
                        x,
                        z,
                        light: &light,
                    }),
                ));
            }
        }
        updates
    }

    /// The chunk if it is loaded. If not, starts loading it.
    pub fn chunk(&mut self, pos: ChunkPos) -> Option<&Chunk> {
        if !self.chunks.contains_key(&pos) {
            if self.loading.insert(pos) {
                self.io.send(Request::Load(pos));
            }
            return None;
        }
        self.chunks.get(&pos)
    }

    pub fn loaded_chunks(&self) -> usize {
        self.chunks.len()
    }

    /// Unloads every chunk `keep` says no one needs, saving those that changed.
    pub fn unload_unless(&mut self, mut keep: impl FnMut(ChunkPos) -> bool) {
        let unload: Vec<_> = self.chunks.keys().copied().filter(|&p| !keep(p)).collect();
        for pos in unload {
            let mut chunk = self.chunks.remove(&pos).expect("listed above");
            if !self.failed.remove(&pos) && chunk.needs_saving() {
                self.io.send(Request::Save {
                    pos,
                    chunk: Box::new(chunk),
                    time: self.time,
                });
            }
        }
    }

    /// Saves every changed chunk and `level.dat`, as vanilla's autosave and
    /// `save-all` do. The game thread only copies the chunks; building the
    /// NBT and writing happen on the IO thread.
    pub fn save_all(&mut self) {
        let mut saved = 0;
        for (&pos, chunk) in &mut self.chunks {
            if chunk.needs_saving() && !self.failed.contains(&pos) {
                self.io.send(Request::Save {
                    pos,
                    chunk: Box::new(chunk.clone()),
                    time: self.time,
                });
                saved += 1;
            }
        }
        self.save_level();
        info!(chunks = saved, "saving the world");
    }

    fn save_level(&mut self) {
        self.level.mark_saved(self.time, BRAND);
        self.io.send(Request::Level(Box::new(self.level.clone())));
    }

    /// Saves everything and waits for it to reach the disk.
    pub fn shutdown(mut self) {
        let failed = std::mem::take(&mut self.failed);
        let mut saved = 0;
        for (pos, mut chunk) in self.chunks.drain() {
            if chunk.needs_saving() && !failed.contains(&pos) {
                self.io.send(Request::Save {
                    pos,
                    chunk: Box::new(chunk),
                    time: self.time,
                });
                saved += 1;
            }
        }
        self.save_level();
        info!(chunks = saved, "saving the world before stopping");
        self.io.finish();
        if !failed.is_empty() {
            error!(
                chunks = failed.len(),
                "some chunks failed to load this session and were left as they were on disk"
            );
        }
    }
}

/// Noted in `level.dat`'s `ServerBrands`, as vanilla does for modded servers.
const BRAND: &str = "patinamc";

/// Takes `session.lock` so a second PatinaMC can't open the same world.
///
/// This doesn't keep vanilla out: Java takes POSIX record locks and std takes
/// `flock` locks, which Linux keeps apart.
fn lock(dir: &Path) -> Result<File, String> {
    let path = dir.join("session.lock");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("opening {}: {e}", path.display()))?;
    file.try_lock()
        .map_err(|_| format!("{} is in use by another server", dir.display()))?;
    // Vanilla's lock file holds a snowman.
    file.write_all("\u{2603}".as_bytes())
        .and_then(|()| file.set_len(3))
        .map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(file)
}

/// Whether the overworld generator in `world_gen_settings.dat` is superflat.
/// A world without one is one PatinaMC created, which is flat.
fn is_flat(dir: &Path) -> bool {
    let path: PathBuf = dir.join("data/minecraft/world_gen_settings.dat");
    let Ok((_, root)) = patinamc_nbt::read_gzip_file(&path, Limits::level_data()) else {
        return true;
    };
    let generator = root
        .as_compound()
        .and_then(|r| r.compound("data"))
        .and_then(|d| d.compound("dimensions"))
        .and_then(|d| d.compound("minecraft:overworld"))
        .and_then(|o| o.compound("generator"))
        .and_then(|g| g.str("type"));
    generator.is_none_or(|kind| kind == "minecraft:flat")
}

#[cfg(test)]
mod tests {
    use patinamc_data::block;
    use patinamc_light::Channel;

    use super::*;

    /// A new world lights its chunks before they can be sent, a placed torch
    /// lights up on the next tick, and the change becomes a light update.
    #[test]
    fn chunks_are_lit_and_edits_relight() {
        let dir = std::env::temp_dir().join(format!("patinamc-light-world-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut world = World::open(&dir).unwrap();
        let positions: Vec<_> = (-1..=1)
            .flat_map(|x| (-1..=1).map(move |z| ChunkPos { x, z }))
            .collect();
        while positions.iter().any(|&p| world.chunk(p).is_none()) {
            std::thread::sleep(std::time::Duration::from_millis(5));
            world.tick();
        }
        let center = world.chunk(ChunkPos { x: 0, z: 0 }).unwrap();
        assert!(center.light.is_lit());
        // One array for the section holding the surface; every other layer
        // is uniform. Within the budget in docs/memory.md.
        let bytes = size_of::<patinamc_light::ChunkLight>() + center.light.heap_bytes();
        assert!(bytes <= 3400, "{bytes} bytes of light in a flat chunk");
        // Classic flat: grass at y -61, open sky from -60 up.
        assert_eq!(center.light.level(Channel::Sky, 3, -60, 3), 15);
        assert_eq!(center.light.level(Channel::Sky, 3, -61, 3), 0);
        // Chunks that arrived on different ticks lit into each other.
        world.light_updates(|_| true);

        assert_eq!(
            world.set_block(BlockPos::new(5, -60, 5), block::TORCH),
            Some(block::AIR)
        );
        world.tick();
        let center = world.chunk(ChunkPos { x: 0, z: 0 }).unwrap();
        assert_eq!(center.light.level(Channel::Block, 5, -60, 5), 14);
        assert_eq!(center.light.level(Channel::Block, 5, -59, 7), 11);
        // Torch light reaches 13 blocks: into the four chunks beside this one
        // and the one north-west, which is 12 steps from the torch.
        let mut updated: Vec<_> = world
            .light_updates(|_| true)
            .into_iter()
            .map(|(pos, _)| (pos.x, pos.z))
            .collect();
        updated.sort_unstable();
        assert_eq!(
            updated,
            [(-1, -1), (-1, 0), (0, -1), (0, 0), (0, 1), (1, 0)]
        );

        // Saved with isLightOn, so loading keeps the light as it was.
        let center = world.chunk(ChunkPos { x: 0, z: 0 }).unwrap();
        let data = storage::save(ChunkPos { x: 0, z: 0 }, center, 0);
        assert!(data.light_on);
        let loaded = storage::load(data).unwrap();
        assert!(loaded.light.is_lit());
        for y in [-62, -61, -60, -59, -50, 0, 319] {
            for channel in Channel::BOTH {
                assert_eq!(
                    loaded.light.level(channel, 5, y, 7),
                    center.light.level(channel, 5, y, 7),
                    "{channel:?} at y {y}"
                );
            }
        }

        world.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
