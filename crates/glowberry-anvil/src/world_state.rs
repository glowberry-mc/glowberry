//! `data/minecraft/world_clocks.dat` and `data/minecraft/weather.dat`:
//! vanilla's persisted day/night clock and weather state.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use glowberry_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

/// Runtime state of a single world clock (`total_ticks`, `partial_tick`, `rate`, `paused`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockState {
    pub total_ticks: i64,
    pub partial_tick: f32,
    pub rate: f32,
    pub paused: bool,
}

impl ClockState {
    pub const DEFAULT: Self = Self {
        total_ticks: 0,
        partial_tick: 0.0,
        rate: 1.0,
        paused: false,
    };

    /// Advances this clock by one server tick, matching vanilla's `f32` partial
    /// tick accumulation.
    #[inline]
    pub fn advance(&mut self) {
        if self.paused {
            return;
        }
        if self.rate == 1.0 && self.partial_tick == 0.0 {
            self.total_ticks = self.total_ticks.saturating_add(1);
            return;
        }
        let acc = self.partial_tick + self.rate;
        let whole = acc.floor() as i64;
        self.total_ticks = self.total_ticks.saturating_add(whole);
        self.partial_tick = acc - whole as f32;
    }

    /// The client-visible advancement rate for `SetTime`.
    #[inline]
    pub fn effective_rate(&self, advance_time: bool) -> f32 {
        if self.paused || !advance_time {
            0.0
        } else {
            self.rate
        }
    }
}

impl Default for ClockState {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `data/minecraft/world_clocks.dat`.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldClocks {
    pub data: Compound,
    pub data_version: i32,
}

impl WorldClocks {
    pub fn new(data_version: i32) -> Self {
        let data = Compound::new()
            .with(
                "minecraft:overworld",
                Compound::new().with("total_ticks", 0i64),
            )
            .with(
                "minecraft:the_end",
                Compound::new().with("total_ticks", 0i64),
            );
        Self { data, data_version }
    }

    fn path(world: &Path) -> PathBuf {
        world.join("data/minecraft/world_clocks.dat")
    }

    pub fn read(world: &Path) -> Result<Option<Self>> {
        read_saved_data(&Self::path(world))
            .map(|opt| opt.map(|(data, data_version)| Self { data, data_version }))
    }

    pub fn write(&self, world: &Path) -> Result<()> {
        write_saved_data(&Self::path(world), &self.data, self.data_version)
    }

    pub fn state(&self, clock: &str) -> ClockState {
        let Some(c) = self.data.compound(clock) else {
            return ClockState::DEFAULT;
        };
        ClockState {
            total_ticks: c.long("total_ticks").unwrap_or(0).max(0),
            partial_tick: c
                .float("partial_tick")
                .filter(|p| p.is_finite() && *p >= 0.0)
                .unwrap_or(0.0),
            rate: c
                .float("rate")
                .filter(|r| r.is_finite() && *r > 0.0)
                .unwrap_or(1.0),
            paused: c.bool("paused").unwrap_or(false),
        }
    }

    pub fn set_state(&mut self, id: &str, state: ClockState) {
        let clock = if let Some(clock) = self.data.compound_mut(id) {
            clock
        } else {
            self.data.insert(id, Compound::new());
            self.data.compound_mut(id).expect("just inserted")
        };
        if let Some(total) = clock.get_mut("total_ticks") {
            *total = Tag::Long(state.total_ticks);
        } else {
            clock.insert("total_ticks", state.total_ticks);
        }
        if state.partial_tick != 0.0 {
            if let Some(pt) = clock.get_mut("partial_tick") {
                *pt = Tag::Float(state.partial_tick);
            } else {
                clock.insert("partial_tick", state.partial_tick);
            }
        } else {
            clock.remove("partial_tick");
        }
        if state.paused {
            if let Some(p) = clock.get_mut("paused") {
                *p = Tag::Byte(1);
            } else {
                clock.insert("paused", Tag::Byte(1));
            }
        } else {
            clock.remove("paused");
        }
        if state.rate != 1.0 {
            if let Some(r) = clock.get_mut("rate") {
                *r = Tag::Float(state.rate);
            } else {
                clock.insert("rate", state.rate);
            }
        } else {
            clock.remove("rate");
        }
    }

    pub fn sync_from<'a>(&mut self, entries: impl IntoIterator<Item = (&'a str, ClockState)>) {
        for (id, state) in entries {
            self.set_state(id, state);
        }
    }

    /// Whether this saved compound holds any clock or per-clock key beyond the
    /// known clocks and standard fields, so callers only keep the raw NBT when
    /// lossless saving needs it.
    pub fn has_extra(&self, known: &[&str]) -> bool {
        self.data.iter().any(|(id, tag)| {
            !known.contains(&id)
                || tag.as_compound().is_none_or(|c| {
                    c.iter().any(|(k, _)| {
                        !matches!(k, "total_ticks" | "partial_tick" | "rate" | "paused")
                    })
                })
        })
    }

    pub fn overworld_ticks(&self) -> i64 {
        self.ticks("minecraft:overworld")
    }

    fn ticks(&self, clock: &str) -> i64 {
        self.data
            .compound(clock)
            .and_then(|c| c.long("total_ticks"))
            .unwrap_or(0)
    }

    /// Both clocks run even when nobody is in their dimensions. The End's
    /// fixed sky comes from its dimension type, so it isn't tied to this clock.
    pub fn advance(&mut self) {
        for clock in ["minecraft:overworld", "minecraft:the_end"] {
            let mut st = self.state(clock);
            st.advance();
            self.set_state(clock, st);
        }
    }
}

/// `data/minecraft/weather.dat`.
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherData {
    pub clear_weather_time: i32,
    pub rain_time: i32,
    pub raining: bool,
    pub thunder_time: i32,
    pub thundering: bool,
    pub data_version: i32,
}

impl WeatherData {
    pub fn new(data_version: i32) -> Self {
        Self {
            clear_weather_time: 0,
            rain_time: 12_000,
            raining: false,
            thunder_time: 12_000,
            thundering: false,
            data_version,
        }
    }

    fn path(world: &Path) -> PathBuf {
        world.join("data/minecraft/weather.dat")
    }

    pub fn read(world: &Path) -> Result<Option<Self>> {
        let Some((data, data_version)) = read_saved_data(&Self::path(world))? else {
            return Ok(None);
        };
        Ok(Some(Self::from_data(&data, data_version)))
    }

    pub fn from_data(data: &Compound, data_version: i32) -> Self {
        Self {
            clear_weather_time: data.int("clear_weather_time").unwrap_or(0),
            rain_time: data.int("rain_time").unwrap_or(12_000),
            raining: data.bool("raining").unwrap_or(false),
            thunder_time: data.int("thunder_time").unwrap_or(12_000),
            thundering: data.bool("thundering").unwrap_or(false),
            data_version,
        }
    }

    pub fn write(&self, world: &Path) -> Result<()> {
        write_saved_data(&Self::path(world), &self.to_data(), self.data_version)
    }

    pub fn to_data(&self) -> Compound {
        Compound::new()
            .with("clear_weather_time", self.clear_weather_time)
            .with("rain_time", self.rain_time)
            .with("raining", self.raining)
            .with("thunder_time", self.thunder_time)
            .with("thundering", self.thundering)
    }
}

/// Reads the data compound and its version from a level saved data file.
pub fn read_saved_data(path: &Path) -> Result<Option<(Compound, i32)>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let (_, root) = glowberry_nbt::read_disk_gzip(BufReader::new(file), Limits::level_data())?;
    let mut root = root
        .into_compound()
        .ok_or_else(|| Error::corrupt(format!("{} is not a compound", path.display())))?;
    let data_version = root.int("DataVersion").unwrap_or(0);
    let data = root
        .remove("data")
        .and_then(Tag::into_compound)
        .ok_or_else(|| Error::corrupt(format!("{} has no data compound", path.display())))?;
    Ok(Some((data, data_version)))
}

/// Writes a versioned level saved data file by atomic rename.
pub fn write_saved_data(path: &Path, data: &Compound, data_version: i32) -> Result<()> {
    let dir = path.parent().expect("path has parent");
    fs::create_dir_all(dir)?;
    let temp = path.with_extension("dat.tmp");
    let root = Compound::new()
        .with("data", data.clone())
        .with("DataVersion", data_version);
    let mut file = File::create(&temp)?;
    glowberry_nbt::write_disk_gzip(&mut file, "", &Tag::compound(root))?;
    file.flush()?;
    file.sync_all()?;
    fs::rename(&temp, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_keep_the_versioned_gzip_layout() {
        use crate::{GameRules, WorldGenSettings};
        let dir = std::env::temp_dir().join(format!("glowberry-settings-{}", std::process::id()));
        let data = Compound::new()
            .with("mod:unknown", 42i64)
            .with("enabled", true);
        let data_version = 5023;
        GameRules {
            data: data.clone(),
            data_version,
        }
        .write(&dir)
        .unwrap();
        WorldGenSettings {
            data: data.clone(),
            data_version,
        }
        .write(&dir)
        .unwrap();

        let root = Compound::new()
            .with("data", data)
            .with("DataVersion", data_version);
        let mut expected = Vec::new();
        glowberry_nbt::write_disk_gzip(&mut expected, "", &Tag::compound(root)).unwrap();
        for name in ["game_rules.dat", "world_gen_settings.dat"] {
            assert_eq!(
                fs::read(dir.join("data/minecraft").join(name)).unwrap(),
                expected
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn advancing_keeps_clock_order_and_unknown_data() {
        let mut clocks = WorldClocks {
            data: Compound::new()
                .with(
                    "minecraft:the_end",
                    Compound::new()
                        .with("mod:before", "end")
                        .with("total_ticks", 72i64),
                )
                .with("mod:clock", Compound::new().with("total_ticks", 123i64))
                .with(
                    "minecraft:overworld",
                    Compound::new()
                        .with("total_ticks", 24i64)
                        .with("mod:after", "overworld"),
                ),
            data_version: 5023,
        };
        clocks.advance();
        assert_eq!(clocks.overworld_ticks(), 25);
        assert_eq!(clocks.ticks("minecraft:the_end"), 73);
        assert_eq!(clocks.ticks("mod:clock"), 123);
        let keys = |compound: &Compound| {
            compound
                .iter()
                .map(|(key, _)| key.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(&clocks.data),
            ["minecraft:the_end", "mod:clock", "minecraft:overworld"]
        );
        let end = clocks.data.compound("minecraft:the_end").unwrap();
        assert_eq!(keys(end), ["mod:before", "total_ticks"]);
        assert_eq!(end.str("mod:before"), Some("end"));
        let overworld = clocks.data.compound("minecraft:overworld").unwrap();
        assert_eq!(keys(overworld), ["total_ticks", "mod:after"]);
        assert_eq!(overworld.str("mod:after"), Some("overworld"));
    }

    #[test]
    fn clocks_and_weather_round_trip() {
        let dir =
            std::env::temp_dir().join(format!("glowberry-world-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let mut clocks = WorldClocks::new(5023);
        clocks.set_state(
            "minecraft:overworld",
            ClockState {
                total_ticks: 6000,
                ..ClockState::DEFAULT
            },
        );
        clocks.write(&dir).unwrap();
        let read_clocks = WorldClocks::read(&dir).unwrap().unwrap();
        assert_eq!(read_clocks.overworld_ticks(), 6000);

        let weather = WeatherData {
            clear_weather_time: 0,
            rain_time: 4000,
            raining: true,
            thunder_time: 2000,
            thundering: true,
            data_version: 5023,
        };
        weather.write(&dir).unwrap();
        let read_weather = WeatherData::read(&dir).unwrap().unwrap();
        assert_eq!(read_weather, weather);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clock_state_rate_pause_and_nbt_omits_defaults() {
        let mut clock = ClockState {
            total_ticks: 0,
            partial_tick: 0.0,
            rate: 0.3,
            paused: false,
        };
        for _ in 0..12 {
            clock.advance();
        }
        assert_eq!(clock.total_ticks, 3);
        assert_eq!(clock.partial_tick.to_bits(), 0.60000026_f32.to_bits());

        clock.paused = true;
        clock.advance();
        assert_eq!(clock.total_ticks, 3);
        assert_eq!(clock.effective_rate(true), 0.0);
        clock.paused = false;
        assert_eq!(clock.effective_rate(true), 0.3);
        assert_eq!(clock.effective_rate(false), 0.0);

        let mut saved = WorldClocks::new(5023);
        saved.set_state(
            "minecraft:overworld",
            ClockState {
                total_ticks: 12502,
                partial_tick: 0.5,
                rate: 2.5,
                paused: true,
            },
        );
        let ow = saved.data.compound("minecraft:overworld").unwrap();
        assert_eq!(ow.long("total_ticks"), Some(12502));
        assert_eq!(ow.float("partial_tick"), Some(0.5));
        assert_eq!(ow.float("rate"), Some(2.5));
        assert_eq!(ow.bool("paused"), Some(true));
        assert_eq!(
            saved.state("minecraft:overworld"),
            ClockState {
                total_ticks: 12502,
                partial_tick: 0.5,
                rate: 2.5,
                paused: true,
            }
        );

        // Resetting back to defaults removes optional keys.
        saved.set_state(
            "minecraft:overworld",
            ClockState {
                total_ticks: 12510,
                partial_tick: 0.0,
                rate: 1.0,
                paused: false,
            },
        );
        let ow = saved.data.compound("minecraft:overworld").unwrap();
        assert_eq!(ow.long("total_ticks"), Some(12510));
        assert!(ow.get("partial_tick").is_none());
        assert!(ow.get("rate").is_none());
        assert!(ow.get("paused").is_none());
    }
}
