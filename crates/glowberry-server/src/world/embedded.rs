//! A world folder owned entirely by the host. Only the IO workers see the
//! working copy. The host can take the files back after the final save.

use super::*;
use glowberry_anvil::region::MemoryRegion;
use glowberry_nbt::{Compound, Limits, Tag};
use std::sync::{Mutex, MutexGuard};

pub type WorldFiles = HashMap<PathBuf, Vec<u8>>;

#[derive(Default)]
struct Store {
    files: WorldFiles,
    regions: HashMap<PathBuf, MemoryRegion>,
    error: Option<String>,
}

/// World is Send for the standalone game thread. Here the dimensions all
/// run on the caller's thread and no two accesses can overlap.
#[derive(Clone, Default)]
pub(crate) struct Files(Arc<Mutex<Store>>);

const SETTINGS: &str = "data/minecraft/world_gen_settings.dat";
const CLOCKS: &str = "data/minecraft/world_clocks.dat";
const WEATHER: &str = "data/minecraft/weather.dat";
const RULES: &str = "data/minecraft/game_rules.dat";

fn folder(dimension: Dimension) -> PathBuf {
    dimension.folder(Path::new(""))
}

fn player_path(uuid: u128) -> PathBuf {
    PathBuf::from(format!("players/data/{}.dat", uuid::Uuid::from_u128(uuid)))
}

impl Files {
    pub(crate) fn new(files: WorldFiles) -> Self {
        Self(Arc::new(Mutex::new(Store {
            files,
            ..Store::default()
        })))
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.0.try_lock().expect("one owner of the embedded world")
    }

    pub(crate) fn finish(self) -> Result<WorldFiles, String> {
        let Store {
            mut files,
            regions,
            error,
        } = Arc::into_inner(self.0)
            .expect("every dimension has closed")
            .into_inner()
            .unwrap();
        if let Some(error) = error {
            return Err(error);
        }
        for (path, region) in regions {
            files.insert(path, region.into_bytes());
        }
        Ok(files)
    }

    fn root(&self, path: &Path) -> Result<Option<Compound>, String> {
        let store = self.store();
        let Some(bytes) = store.files.get(path) else {
            return Ok(None);
        };
        glowberry_nbt::read_disk_gzip(bytes.as_slice(), Limits::level_data())
            .map_err(|e| format!("{}: {e}", path.display()))?
            .1
            .into_compound()
            .map(Some)
            .ok_or_else(|| format!("{} has no root compound", path.display()))
    }

    fn data(&self, path: &str) -> Result<Compound, String> {
        let mut root = self
            .root(Path::new(path))?
            .ok_or_else(|| format!("missing {path}"))?;
        if root.int("DataVersion") != Some(WORLD_VERSION) {
            return Err(format!("unsupported version of {path}"));
        }
        root.remove("data")
            .and_then(Tag::into_compound)
            .ok_or_else(|| format!("missing data in {path}"))
    }

    fn write(&self, path: impl Into<PathBuf>, root: Compound) {
        let mut bytes = Vec::new();
        match glowberry_nbt::write_disk_gzip(&mut bytes, "", &Tag::compound(root)) {
            Ok(()) => {
                self.store().files.insert(path.into(), bytes);
            }
            Err(e) => self.store().error = Some(e.to_string()),
        }
    }

    fn write_data(&self, path: &str, data: Compound) {
        self.write(
            path,
            Compound::new()
                .with("DataVersion", WORLD_VERSION)
                .with("data", data),
        );
    }

    pub(super) fn save_level(&self, file: LevelFile) {
        match file {
            LevelFile::Level(level) => {
                self.write("level.dat", Compound::new().with("Data", level.data))
            }
            LevelFile::GameRules(rules) => self.write_data(RULES, rules.data),
            LevelFile::Clocks(clocks) => self.write_data(CLOCKS, clocks.data),
            LevelFile::Weather(weather) => self.write_data(WEATHER, weather.to_data()),
        }
    }

    pub(super) fn save_portals(&self, dimension: Dimension, blocks: Vec<i32>) {
        self.write(
            folder(dimension).join("data/glowberry/portals.dat"),
            Compound::new().with("blocks", Tag::int_array(blocks)),
        );
    }

    pub(super) fn player(&self, uuid: u128) -> Result<Option<PlayerData>, String> {
        Ok(self
            .root(&player_path(uuid))?
            .map(|data| PlayerData { data }))
    }

    pub(super) fn save_player(&self, uuid: u128, player: PlayerData) {
        self.write(player_path(uuid), player.data);
    }

    pub(super) fn read_chunk(
        &self,
        dimension: Dimension,
        entities: bool,
        x: i32,
        z: i32,
    ) -> glowberry_anvil::Result<Option<Vec<u8>>> {
        let mut store = self.store();
        let Some((region, files, dir)) = store.region(dimension, entities, x, z, false)? else {
            return Ok(None);
        };
        region.read(x, z, || {
            files
                .get(&dir.join(format!("c.{x}.{z}.mcc")))
                .cloned()
                .ok_or(std::io::ErrorKind::NotFound.into())
        })
    }

    pub(super) fn write_chunk(
        &self,
        dimension: Dimension,
        entities: bool,
        x: i32,
        z: i32,
        nbt: Option<&[u8]>,
    ) -> glowberry_anvil::Result<()> {
        let now = crate::host::system_time()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        let mut store = self.store();
        let Some((region, files, dir)) = store.region(dimension, entities, x, z, nbt.is_some())?
        else {
            return Ok(());
        };
        let external = dir.join(format!("c.{x}.{z}.mcc"));
        match region.replace(x, z, now, nbt) {
            Some(bytes) => files.insert(external, bytes),
            None => files.remove(&external),
        };
        Ok(())
    }
}

impl Store {
    fn region(
        &mut self,
        dimension: Dimension,
        entities: bool,
        x: i32,
        z: i32,
        create: bool,
    ) -> glowberry_anvil::Result<Option<(&mut MemoryRegion, &mut WorldFiles, PathBuf)>> {
        let dir = folder(dimension).join(if entities { "entities" } else { "region" });
        let path = dir.join(format!("r.{}.{}.mca", x >> 5, z >> 5));
        let region = match self.regions.entry(path) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let region = match self.files.get(entry.key()) {
                    Some(bytes) => MemoryRegion::from_bytes(bytes)?,
                    None if create => MemoryRegion::default(),
                    None => return Ok(None),
                };
                self.files.remove(entry.key());
                entry.insert(region)
            }
        };
        Ok(Some((region, &mut self.files, dir)))
    }
}

impl World {
    pub(crate) fn complete_login(&mut self) {
        let read = self.io.joining_player();
        self.state_mut().players_read.push(read);
    }

    pub(crate) fn is_embedded(&self) -> bool {
        self.io.is_inline()
    }

    pub(crate) fn embedded(
        config: &Config,
        files: Files,
        game_rules: GameRules,
    ) -> Result<Self, String> {
        let (level, terrain, seed, generate_structures, game_rules, clocks, weather) =
            if let Some(mut root) = files.root(Path::new("level.dat"))? {
                let data = root
                    .remove("Data")
                    .and_then(Tag::into_compound)
                    .ok_or("missing level data")?;
                let level = LevelData { data };
                if level.data_version() != Some(WORLD_VERSION) {
                    return Err("unsupported embedded world version".into());
                }
                let settings = WorldGenSettings {
                    data: files.data(SETTINGS)?,
                    data_version: WORLD_VERSION,
                };
                let (terrain, seed) = saved_terrain(Path::new("embedded world"), &settings)?;
                (
                    level,
                    terrain,
                    seed,
                    settings.generates_structures(),
                    GameRules {
                        data: files.data(RULES)?,
                        data_version: WORLD_VERSION,
                    },
                    WorldClocks {
                        data: files.data(CLOCKS)?,
                        data_version: WORLD_VERSION,
                    },
                    WeatherData::from_data(&files.data(WEATHER)?, WORLD_VERSION),
                )
            } else {
                if !files.store().files.is_empty() {
                    return Err("missing level.dat".into());
                }
                let seed = config.seed.expect("embedded seed");
                let (terrain, settings, spawn) = new_terrain(config, seed);
                files.write_data(SETTINGS, settings.data);
                let mut level = LevelData::new("world", VERSION_NAME, WORLD_VERSION, spawn);
                level.set_difficulty(config.difficulty);
                (
                    level,
                    terrain,
                    seed,
                    config.generate_structures,
                    game_rules,
                    WorldClocks::new(WORLD_VERSION),
                    WeatherData::new(WORLD_VERSION),
                )
            };
        let spawn = level.spawn().ok_or("missing spawn")?;
        let mut world = Self::in_memory(
            files,
            Dimension::Overworld,
            terrain,
            Arc::new(MobRegistry::vanilla()),
            Arc::new(crate::block::Rules::vanilla()),
        );
        let rain_level = if weather.raining { 1.0 } else { 0.0 };
        let thunder_level = if weather.thundering { 1.0 } else { 0.0 };
        world.time = level.time();
        world.state = Some(Box::new(LevelState {
            seed,
            spawn,
            flat: world.overworld.is_none(),
            generate_structures,
            worldgen_threads: 0,
            game_rules,
            sky_darken: sky::darken(clocks.overworld_ticks(), rain_level, thunder_level),
            clocks,
            weather,
            rain_level,
            thunder_level,
            players_read: Vec::new(),
            files: world.io.requests(),
            _lock: None,
            level,
            packs: Default::default(),
        }));
        world.difficulty_changed(world.difficulty());
        Ok(world)
    }

    pub(super) fn in_memory(
        files: Files,
        dimension: Dimension,
        terrain: Terrain,
        mobs: Arc<MobRegistry>,
        rules: Arc<crate::block::Rules>,
    ) -> Self {
        let overworld = match &terrain {
            Terrain::Normal(generator) => Some(generator.clone()),
            _ => None,
        };
        let staged = terrain.staged();
        let portals = files
            .root(&folder(dimension).join("data/glowberry/portals.dat"))
            .ok()
            .flatten()
            .and_then(|data| data.int_array("blocks").map(portals::Portals::from_blocks))
            .unwrap_or_default();
        let io = Io::in_memory(files, dimension, terrain, mobs.clone());
        let mut world = Self::empty(dimension, PathBuf::new(), io, mobs, rules, portals);
        world.overworld = overworld;
        world.staged = staged;
        world
    }
}
