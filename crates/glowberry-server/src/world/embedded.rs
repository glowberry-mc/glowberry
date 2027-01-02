//! A world folder owned entirely by the host. Only the IO workers see the
//! working copy. The host can export a checkpoint or take the final save.

#[cfg(all(test, feature = "embedded"))]
pub(crate) use super::storage::save_bytes;
use super::*;
#[cfg(all(test, feature = "embedded"))]
pub(crate) use jobs::HEADER;
pub(super) mod jobs;
mod transfer;
use crate::player_data::Statistics;
use glowberry_anvil::region::MemoryRegion;
use glowberry_nbt::{Compound, Limits, Tag};
pub use jobs::{WorldgenJob, WorldgenReply, WorldgenWorker};
use std::sync::{Mutex, MutexGuard};

/// World-relative file names use forward slashes on every platform.
pub type WorldFiles = HashMap<String, Vec<u8>>;

#[derive(Default)]
struct Store {
    external_worldgen: Option<u64>,
    files: WorldFiles,
    regions: HashMap<String, MemoryRegion>,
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

fn dimension_path(dimension: Dimension, path: &str) -> String {
    let (namespace, name) = dimension.id().split_once(':').unwrap();
    format!("dimensions/{namespace}/{name}/{path}")
}

fn player_path(uuid: u128) -> String {
    format!("players/data/{}.dat", uuid::Uuid::from_u128(uuid))
}

impl Files {
    pub(super) fn external_worldgen(&self) -> Option<u64> {
        self.store().external_worldgen
    }

    pub(crate) fn new(files: WorldFiles, external_worldgen: Option<u64>) -> Self {
        Self(Arc::new(Mutex::new(Store {
            files,
            external_worldgen,
            ..Store::default()
        })))
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.0.try_lock().expect("one owner of the embedded world")
    }

    pub(crate) fn snapshot(&self) -> Result<WorldFiles, String> {
        let store = self.store();
        if let Some(error) = &store.error {
            return Err(error.clone());
        }
        let mut files = store.files.clone();
        for (path, region) in &store.regions {
            files.insert(path.clone(), region.to_bytes());
        }
        Ok(files)
    }

    pub(crate) fn finish(self) -> Result<WorldFiles, String> {
        let Store {
            mut files,
            regions,
            error,
            ..
        } = Arc::into_inner(self.0)
            .expect("every dimension has closed")
            .into_inner()
            .unwrap();
        if let Some(error) = error {
            return Err(error);
        }
        for (path, region) in regions {
            files.insert(path, region.to_bytes());
        }
        Ok(files)
    }

    pub(super) fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.store().files.get(path).cloned()
    }

    pub(super) fn set_file(&self, path: &str, bytes: Vec<u8>) {
        self.store().files.insert(path.to_owned(), bytes);
    }

    pub(super) fn paths(&self) -> Vec<String> {
        self.store().files.keys().cloned().collect()
    }

    fn root(&self, path: &str) -> Result<Option<Compound>, String> {
        let store = self.store();
        let Some(bytes) = store.files.get(path) else {
            return Ok(None);
        };
        glowberry_nbt::read_disk_gzip(bytes.as_slice(), Limits::level_data())
            .map_err(|e| format!("{path}: {e}"))?
            .1
            .into_compound()
            .map(Some)
            .ok_or_else(|| format!("{path} has no root compound"))
    }

    fn data(&self, path: &str) -> Result<Option<Compound>, String> {
        let Some(mut root) = self.root(path)? else {
            return Ok(None);
        };
        if root.int("DataVersion") != Some(WORLD_VERSION) {
            return Err(format!("unsupported version of {path}"));
        }
        root.remove("data")
            .and_then(Tag::into_compound)
            .map(Some)
            .ok_or_else(|| format!("missing data in {path}"))
    }

    fn write(&self, path: impl Into<String>, root: Compound) {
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

    fn last_map_id(&self) -> Result<i32, String> {
        let dir = maps::DIRECTORY;
        let counter = self
            .data(&format!("{dir}/last_id.dat"))?
            .and_then(|data| data.int("map"))
            .unwrap_or(-1);
        let prefix = format!("{dir}/");
        Ok(self
            .store()
            .files
            .keys()
            .filter_map(|path| maps::file_id(path.strip_prefix(&prefix)?))
            .fold(counter, i32::max))
    }

    pub(super) fn map_file(&self, id: i32) -> Option<maps::MapFile> {
        let data = self.data(&format!("{}/{id}.dat", maps::DIRECTORY)).ok()??;
        maps::MapFile::decode(data)
    }

    pub(super) fn save_level(&self, file: LevelFile) {
        match file {
            LevelFile::Sequences(data) => self.write_data(sequences::FILE, data),
            LevelFile::SavedData(path, data) => self.write_data(path, data),
            LevelFile::CommandStorage(path, data) => self.write_data(&path, data),
            LevelFile::Trader(data) => self.write_data(super::trader::FILE, data),
            LevelFile::EndFight(data) => self.write_data(dragon_fight::FILE, *data),
            LevelFile::Maps(save) => {
                let dir = maps::DIRECTORY;
                for id in save.first..=save.last {
                    self.write_data(&format!("{dir}/{id}.dat"), save.data());
                }
                if save.allocate {
                    self.write_data(&format!("{dir}/last_id.dat"), save.counter());
                }
            }
            LevelFile::Level(level) => {
                self.write("level.dat", Compound::new().with("Data", level.data))
            }
            LevelFile::GameRules(rules) => self.write_data(RULES, rules.data),
            LevelFile::Clocks(clocks) => self.write_data(CLOCKS, clocks.data),
            LevelFile::Weather(weather) => self.write_data(WEATHER, weather.to_data()),
        }
    }

    pub(super) fn save_dimension_data(&self, dimension: Dimension, file: &str, data: Compound) {
        self.write_data(&dimension_path(dimension, file), data);
    }

    pub(super) fn save_portals(&self, dimension: Dimension, blocks: Vec<i32>) {
        self.write(
            dimension_path(dimension, "data/glowberry/portals.dat"),
            Compound::new().with("blocks", Tag::int_array(blocks)),
        );
    }

    pub(super) fn player(&self, uuid: u128) -> Result<Option<PlayerData>, String> {
        let path = player_path(uuid);
        let read = |path: &str| {
            self.root(path)
                .map(|root| root.map(|data| PlayerData { data }))
                .map_err(glowberry_anvil::Error::Corrupt)
        };
        PlayerData::read_with_backup(
            uuid,
            read(&path),
            || read(&format!("{path}_old")),
            |copy| {
                let copy = format!("players/data/{copy}");
                let mut store = self.store();
                if store.files.contains_key(&copy) {
                    return Err(std::io::ErrorKind::AlreadyExists.into());
                }
                let bytes = store
                    .files
                    .remove(&path)
                    .ok_or(std::io::ErrorKind::NotFound)?;
                store.files.insert(copy, bytes);
                Ok(())
            },
            crate::host::system_time,
        )
        .map_err(|e| e.to_string())
    }

    pub(super) fn statistics(&self, uuid: u128) -> Statistics {
        Statistics::decode(Ok(self
            .store()
            .files
            .get(&Statistics::path(uuid))
            .map(Vec::as_slice)))
    }

    pub(super) fn advancements(&self, uuid: u128) -> Box<crate::advancements::Saved> {
        use crate::advancements::Saved;
        Box::new(Saved::decode(Ok(self
            .store()
            .files
            .get(&Saved::path(uuid))
            .map(Vec::as_slice))))
    }
    pub(super) fn save_player(
        &self,
        uuid: u128,
        player: PlayerData,
        statistics: Statistics,
        advancements: crate::advancements::Saved,
    ) {
        self.write(player_path(uuid), player.data);
        let mut store = self.store();
        if let Some(bytes) = advancements.encode() {
            store
                .files
                .insert(crate::advancements::Saved::path(uuid), bytes);
        }
        let path = Statistics::path(uuid);
        match statistics.merge(store.files.get(&path).map(Vec::as_slice)) {
            Ok(Some(bytes)) => {
                store.files.insert(path, bytes);
            }
            Ok(None) => {}
            Err(e) => store.error = Some(format!("saving {path}: {e}")),
        }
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
                .get(&format!("{dir}/c.{x}.{z}.mcc"))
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
        let external = format!("{dir}/c.{x}.{z}.mcc");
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
    ) -> glowberry_anvil::Result<Option<(&mut MemoryRegion, &mut WorldFiles, String)>> {
        let dir = dimension_path(dimension, if entities { "entities" } else { "region" });
        let path = format!("{dir}/r.{}.{}.mca", x >> 5, z >> 5);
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
    pub(crate) fn take_worldgen_job(&mut self, peaceful: bool) -> Option<WorldgenJob> {
        self.io.take_job(peaceful)
    }

    pub(crate) fn complete_worldgen_job(&mut self, bytes: &[u8]) -> bool {
        self.io.complete_job(bytes)
    }

    pub(crate) fn has_worldgen_loans(&self) -> bool {
        self.io.has_loans()
    }

    pub(crate) fn snapshot_partials(&mut self, files: &Files) -> Result<(), String> {
        self.io.snapshot_partials(files, self.dimension)
    }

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
        mut game_rules: GameRules,
    ) -> Result<Self, String> {
        let (level, generators, game_rules, clocks, weather) =
            if let Some(mut root) = files.root("level.dat")? {
                let data = root
                    .remove("Data")
                    .and_then(Tag::into_compound)
                    .ok_or("missing level data")?;
                let level = LevelData { data };
                if level.data_version() != Some(WORLD_VERSION) {
                    return Err("unsupported embedded world version".into());
                }
                let dir = Path::new("embedded world");
                crate::packs::check_features(dir, &level)?;
                // Embedded worlds have no pack source to load the trade layer from.
                if crate::packs::has_feature(&level, crate::packs::TRADES) {
                    return Err("embedded worlds cannot load minecraft:trade_rebalance".into());
                }
                let settings = WorldGenSettings {
                    data: files
                        .data(SETTINGS)?
                        .ok_or_else(|| format!("missing {SETTINGS}"))?,
                    data_version: WORLD_VERSION,
                };
                let generators = Generators::saved(&settings)
                    .map_err(|e| format!("can't open {}: {e}", dir.display()))?;
                (
                    level,
                    generators,
                    match files.data(RULES)? {
                        Some(data) => GameRules {
                            data,
                            data_version: WORLD_VERSION,
                        },
                        None => GameRules::new(WORLD_VERSION),
                    },
                    match files.data(CLOCKS)? {
                        Some(data) => WorldClocks {
                            data,
                            data_version: WORLD_VERSION,
                        },
                        None => WorldClocks::new(WORLD_VERSION),
                    },
                    match files.data(WEATHER)? {
                        Some(data) => WeatherData::from_data(&data, WORLD_VERSION),
                        None => WeatherData::new(WORLD_VERSION),
                    },
                )
            } else {
                if !files.store().files.is_empty() {
                    return Err("missing level.dat".into());
                }
                let seed = config.seed.expect("embedded seed");
                let (generators, settings) = new_generators(config, seed)?;
                let level = generators.new_level("world", config, &settings);
                files.write_data(SETTINGS, settings.data);
                let mut clocks = WorldClocks::new(WORLD_VERSION);
                if generators.is_debug() {
                    debug::stand_still(&mut game_rules, &mut clocks);
                }
                (
                    level,
                    generators,
                    game_rules,
                    clocks,
                    WeatherData::new(WORLD_VERSION),
                )
            };
        let Generators {
            terrain,
            sources,
            seed,
            structures,
        } = generators;
        Self::in_memory(
            files,
            Dimension::Overworld,
            terrain,
            seed,
            Arc::new(MobRegistry::vanilla()),
            Arc::new(crate::block::Rules::for_world(crate::packs::has_feature(
                &level,
                crate::packs::WIRES,
            ))),
            Homes::new(Dimension::Overworld),
        )
        .with_level(
            level,
            (sources, seed, structures),
            game_rules,
            (clocks, weather),
            config.max_world_size,
        )
    }

    fn with_level(
        mut self,
        level: LevelData,
        (sources, seed, generate_structures): (preset::Sources, i64, bool),
        game_rules: GameRules,
        (clocks, weather): (WorldClocks, WeatherData),
        max_world_size: i32,
    ) -> Result<Self, String> {
        let spawn = level.spawn().ok_or("missing spawn")?;
        let rain_level = if weather.raining { 1.0 } else { 0.0 };
        let thunder_level = if weather.thundering { 1.0 } else { 0.0 };
        self.time = level.time();
        let (sequences, save_sequences) =
            sequences::load(self.io.files().expect("inline IO").data(sequences::FILE));
        let (clocks, clocks_extra) = Self::load_clock_states(clocks);
        let overworld_clock_id = Dimension::Overworld
            .default_clock_id()
            .expect("overworld has default clock") as usize;
        self.state = Some(Box::new(LevelState {
            improved_carts: crate::packs::improved_carts(&level),
            seed,
            spawn,
            flat: sources[0].is_flat(),
            debug: sources[0] == Source::Debug,
            bonus_chest: bonus_chest::planned(&level),
            others: preset::others(sources),
            generate_structures,
            #[cfg(not(target_arch = "wasm32"))]
            worldgen_threads: 0,
            spawn_monsters: monsters_enabled(&game_rules),
            fluid_sources: fluid::Sources::from_rules(&game_rules),
            game_rules,
            sky_darken: sky::darken(
                clocks[overworld_clock_id].total_ticks,
                rain_level,
                thunder_level,
            ),
            clocks,
            clocks_extra,
            test_settings: None,
            overworld_clock_id,
            weather,
            structures: structures::Shelf::new(self.io.requests()),
            storage: {
                let files = self.io.files().expect("inline IO");
                let names: Vec<_> = files
                    .store()
                    .files
                    .keys()
                    .filter_map(|key| {
                        key.strip_prefix("data/")?
                            .strip_suffix("/command_storage.dat")
                            .map(str::to_owned)
                    })
                    .collect();
                super::command_storage::Storage::load(names.into_iter(), |path| files.data(path))
            },
            board: super::scoreboard::Board::load(|path| {
                self.io.files().expect("inline IO").data(path)
            }),
            border_time: smallvec::smallvec![self.time; Dimension::registered().len()],
            borders: super::border::Border::load(self.time, max_world_size, |path| {
                self.io.files().expect("inline IO").data(path)
            }),
            trader: super::trader::TraderClock::load(
                self.io
                    .files()
                    .expect("inline IO")
                    .data(super::trader::FILE),
            ),
            schedule: super::schedule::Schedule::load(
                self.io
                    .files()
                    .expect("inline IO")
                    .data(super::schedule::FILE),
            ),
            // An embedded world has no packs.
            functions: Default::default(),
            rain_level,
            thunder_level,
            players_read: Vec::new(),
            #[cfg(unix)]
            low_disk_space: false,
            sequences,
            save_sequences,
            sequences_changed: false,
            held_sequences: Default::default(),
            stopwatches: super::stopwatches::Stopwatches::load(
                self.io
                    .files()
                    .expect("inline IO")
                    .data(super::stopwatches::FILE),
            ),
            maps: Maps::new(
                self.io
                    .files()
                    .expect("inline IO")
                    .last_map_id()
                    .unwrap_or_else(|error| {
                        // As natively: exhaust the id space rather than risk a collision.
                        tracing::warn!(%error, "cannot read map ids, disabling map extension");
                        i32::MAX
                    }),
                self.io.requests(),
            ),
            files: self.io.requests(),
            #[cfg(not(target_arch = "wasm32"))]
            _lock: None,
            level,
            packs: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            mods: Path::new(crate::packs::MODS_DIR).into(),
            #[cfg(not(target_arch = "wasm32"))]
            pack_entries: None,
        }));
        self.difficulty_changed(self.difficulty());
        Ok(self)
    }

    pub(super) fn embedded_forced(files: &Files, dimension: Dimension) -> forced::Forced {
        files
            .data(&dimension_path(dimension, forced::FILE))
            .ok()
            .flatten()
            .map(|data| forced::Forced::decode(&data))
            .unwrap_or_default()
    }

    pub(super) fn in_memory(
        files: Files,
        dimension: Dimension,
        terrain: Terrain,
        seed: i64,
        mobs: Arc<MobRegistry>,
        rules: Arc<crate::block::Rules>,
        homes: Homes,
    ) -> Self {
        let overworld = terrain.overworld();
        let sea_level = terrain.sea_level();
        let staged = terrain.staged();
        let portals = files
            .root(&dimension_path(dimension, "data/glowberry/portals.dat"))
            .ok()
            .flatten()
            .and_then(|data| data.int_array("blocks").map(portals::Portals::from_blocks))
            .unwrap_or_default();
        let lodestones = files
            .data(&dimension_path(dimension, lodestones::FILE))
            .ok()
            .flatten()
            .map(|data| lodestones::Lodestones::decode(&data))
            .unwrap_or_default();
        let forced = Self::embedded_forced(&files, dimension);
        let claims = files
            .data(&dimension_path(dimension, claims::FILE))
            .ok()
            .flatten()
            .map(|data| claims::Claims::decode(&data))
            .unwrap_or_default();
        let raids = files
            .data(&dimension_path(dimension, raids::FILE))
            .ok()
            .flatten()
            .map(|data| raids::Raids::decode(&data))
            .unwrap_or_default();
        let fight = (dimension == Dimension::End)
            .then(|| Fight::load(files.data(dragon_fight::FILE), seed))
            .flatten();
        let io = Io::in_memory(files, dimension, terrain, seed, mobs.clone(), homes.clone());
        let mut world = Self::empty(
            dimension,
            #[cfg(not(target_arch = "wasm32"))]
            PathBuf::new(),
            io,
            mobs,
            rules,
            portals,
            homes,
        );
        world.claims = claims;
        world.raids = raids;
        world.lodestones = lodestones;
        world.forced = forced;
        world.fight = fight;
        world.overworld = overworld;
        world.staged = staged;
        world.sea_level = sea_level;
        world
    }
}

#[test]
fn embedded_player_recovery_keeps_both_generations() {
    let files = Files::new(WorldFiles::new(), None);
    let path = player_path(42);
    let old = format!("{path}_old");
    let data = PlayerData::new(42, WORLD_VERSION);
    files.write(&old, data.data.clone());
    let good = files.file(&old);
    assert_eq!(files.player(42).unwrap(), Some(data.clone()));
    for byte in [1, 2] {
        files.set_file(&path, vec![byte]);
        assert_eq!(files.player(42).unwrap(), Some(data.clone()));
        assert!(files.file(&path).is_none());
        assert_eq!(files.file(&old), good);
    }
    let mut kept: Vec<_> = files
        .paths()
        .iter()
        .filter(|p| p.contains("_corrupted_"))
        .map(|p| files.file(p).unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, [vec![1], vec![2]]);
}
