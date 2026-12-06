//! `data/minecraft/world_clocks.dat` and `data/minecraft/weather.dat`:
//! vanilla 26.3's persisted day/night clock and weather state.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use patinamc_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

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

    pub fn overworld_ticks(&self) -> i64 {
        self.data
            .compound("minecraft:overworld")
            .and_then(|c| c.long("total_ticks"))
            .unwrap_or(0)
    }

    pub fn set_overworld_ticks(&mut self, ticks: i64) {
        let mut overworld = self
            .data
            .remove("minecraft:overworld")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        overworld.insert("total_ticks", ticks);
        self.data.insert("minecraft:overworld", overworld);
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
        Ok(Some(Self {
            clear_weather_time: data.int("clear_weather_time").unwrap_or(0),
            rain_time: data.int("rain_time").unwrap_or(12_000),
            raining: data.bool("raining").unwrap_or(false),
            thunder_time: data.int("thunder_time").unwrap_or(12_000),
            thundering: data.bool("thundering").unwrap_or(false),
            data_version,
        }))
    }

    pub fn write(&self, world: &Path) -> Result<()> {
        let data = Compound::new()
            .with("clear_weather_time", self.clear_weather_time)
            .with("rain_time", self.rain_time)
            .with("raining", self.raining)
            .with("thunder_time", self.thunder_time)
            .with("thundering", self.thundering);
        write_saved_data(&Self::path(world), &data, self.data_version)
    }
}

fn read_saved_data(path: &Path) -> Result<Option<(Compound, i32)>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let (_, root) = patinamc_nbt::read_disk_gzip(BufReader::new(file), Limits::level_data())?;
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

fn write_saved_data(path: &Path, data: &Compound, data_version: i32) -> Result<()> {
    let dir = path.parent().expect("path has parent");
    fs::create_dir_all(dir)?;
    let temp = path.with_extension("dat.tmp");
    let root = Compound::new()
        .with("data", data.clone())
        .with("DataVersion", data_version);
    let mut file = File::create(&temp)?;
    patinamc_nbt::write_disk_gzip(&mut file, "", &Tag::compound(root))?;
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
    fn clocks_and_weather_round_trip() {
        let dir = std::env::temp_dir().join(format!("patinamc-world-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let mut clocks = WorldClocks::new(5023);
        clocks.set_overworld_ticks(6000);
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
}
