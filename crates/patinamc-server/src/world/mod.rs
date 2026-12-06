//! World state, owned by the game thread.
//!
//! Chunks live in vanilla's 26.3 layout under the world folder:
//! `level.dat`, then `dimensions/minecraft/overworld/region/r.<x>.<z>.mca`.
//! Loading and saving happen on the chunk IO thread (`io.rs`); the game
//! thread asks for chunks, installs them once they arrive and hands over
//! chunks to save.

pub mod chunk;
pub mod flat;
mod io;
pub mod palette;
mod storage;

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use chunk::{Chunk, ChunkPos};
use flat::FlatGenerator;
use io::{Io, Loaded, Request};
use patinamc_anvil::{LevelData, level::Spawn};
use patinamc_data::{VERSION_NAME, WORLD_VERSION};
use patinamc_nbt::Limits;
use tracing::{error, info};

pub struct World {
    chunks: HashMap<ChunkPos, Chunk>,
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
            chunks: HashMap::new(),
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

    /// Advances game time and installs chunks the IO thread has finished.
    pub fn tick(&mut self) {
        self.time += 1;
        for loaded in self.io.loaded() {
            match loaded {
                Loaded::Chunk(pos, chunk) => {
                    self.loading.remove(&pos);
                    self.chunks.insert(pos, *chunk);
                }
                Loaded::Failed(pos) => {
                    self.loading.remove(&pos);
                    self.failed.insert(pos);
                    self.chunks.insert(pos, Chunk::empty());
                }
            }
        }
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
            let chunk = self.chunks.remove(&pos).expect("listed above");
            if !self.failed.remove(&pos) && chunk.dirty {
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
            if chunk.dirty && !self.failed.contains(&pos) {
                chunk.dirty = false;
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
        for (pos, chunk) in self.chunks.drain() {
            if chunk.dirty && !failed.contains(&pos) {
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
