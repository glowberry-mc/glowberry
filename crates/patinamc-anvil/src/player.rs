//! A player's file, `players/data/<uuid>.dat`: one gzipped compound with the
//! player entity's saved fields.
//!
//! The model is the compound itself with accessors for the keys PatinaMC
//! reads and sets. Every other key (health, food, experience, recipes,
//! attributes, ender chest, anything unknown) is written back as it was read.
//! Items stay as saved item NBT; turning them into stacks is the server's job.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use patinamc_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerData {
    pub data: Compound,
}

/// Vanilla 26.3's `respawn` compound on a player file.
#[derive(Clone, Debug, PartialEq)]
pub struct RespawnPoint {
    pub pos: [i32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub dimension: String,
    pub forced: bool,
}

/// The `abilities` compound, with vanilla's defaults for missing keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Abilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub may_fly: bool,
    pub instabuild: bool,
    pub may_build: bool,
    pub fly_speed: f32,
    pub walk_speed: f32,
}

impl Default for Abilities {
    fn default() -> Self {
        Self {
            invulnerable: false,
            flying: false,
            may_fly: false,
            instabuild: false,
            may_build: true,
            fly_speed: 0.05,
            walk_speed: 0.1,
        }
    }
}

/// Health, hunger and falling, with vanilla's defaults for missing keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Survival {
    /// `Health`.
    pub health: f32,
    /// `foodLevel`.
    pub food: i32,
    /// `foodSaturationLevel`.
    pub saturation: f32,
    /// `foodExhaustionLevel`.
    pub exhaustion: f32,
    /// `foodTickTimer`.
    pub food_timer: i32,
    /// `fall_distance`.
    pub fall_distance: f64,
    /// `DeathTime`: ticks into the death animation.
    pub death_time: i16,
}

impl Default for Survival {
    fn default() -> Self {
        Self {
            health: 20.0,
            food: 20,
            saturation: 5.0,
            exhaustion: 0.0,
            food_timer: 0,
            fall_distance: 0.0,
            death_time: 0,
        }
    }
}

/// The folder vanilla 26.3 keeps player files in.
pub fn folder(world: &Path) -> PathBuf {
    world.join("players/data")
}

impl PlayerData {
    /// A file for a player who has never joined. Vanilla fills in defaults
    /// for every key left out.
    pub fn new(uuid: u128, data_version: i32) -> Self {
        let words = (0..4)
            .map(|i| (uuid >> (96 - 32 * i)) as u32 as i32)
            .collect::<Vec<_>>();
        Self {
            data: Compound::new()
                .with("DataVersion", data_version)
                .with("UUID", words),
        }
    }

    /// Reads a player's file, or `None` if they have none. As in vanilla, a
    /// missing `.dat` falls back to `.dat_old`. A `.dat` that is there but
    /// can't be read is an error: the caller must leave it alone.
    pub fn read(world: &Path, uuid: u128) -> Result<Option<Self>> {
        let folder = folder(world);
        let name = hyphenated(uuid);
        for suffix in ["dat", "dat_old"] {
            let path = folder.join(format!("{name}.{suffix}"));
            let file = match File::open(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            // Vanilla reads player files without a size quota.
            let (_, root) =
                patinamc_nbt::read_disk_gzip(BufReader::new(file), Limits::unlimited())?;
            let data = root
                .into_compound()
                .ok_or_else(|| Error::corrupt(format!("{} is not a compound", path.display())))?;
            return Ok(Some(Self { data }));
        }
        Ok(None)
    }

    /// Writes the file the way vanilla replaces it: the new data goes to a
    /// temporary file first, the current file becomes `.dat_old`, then the
    /// new one takes its name.
    pub fn write(&self, world: &Path, uuid: u128) -> Result<()> {
        let folder = folder(world);
        fs::create_dir_all(&folder)?;
        let name = hyphenated(uuid);
        let temp = folder.join(format!("{name}.dat.tmp"));
        let mut file = File::create(&temp)?;
        patinamc_nbt::write_disk_gzip(&mut file, "", &Tag::compound(self.data.clone()))?;
        file.flush()?;
        file.sync_all()?;
        let current = folder.join(format!("{name}.dat"));
        match fs::rename(&current, folder.join(format!("{name}.dat_old"))) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        fs::rename(&temp, &current)?;
        Ok(())
    }

    pub fn data_version(&self) -> Option<i32> {
        self.data.int("DataVersion")
    }

    pub fn set_data_version(&mut self, data_version: i32) {
        self.data.insert("DataVersion", data_version);
    }

    pub fn pos(&self) -> Option<[f64; 3]> {
        match self.data.list("Pos")? {
            [Tag::Double(x), Tag::Double(y), Tag::Double(z)] => Some([*x, *y, *z]),
            _ => None,
        }
    }

    pub fn set_pos(&mut self, pos: [f64; 3]) {
        self.data.insert("Pos", pos.map(Tag::Double).to_vec());
    }

    /// Yaw then pitch, in degrees.
    pub fn rotation(&self) -> Option<[f32; 2]> {
        match self.data.list("Rotation")? {
            [Tag::Float(yaw), Tag::Float(pitch)] => Some([*yaw, *pitch]),
            _ => None,
        }
    }

    pub fn set_rotation(&mut self, rotation: [f32; 2]) {
        self.data
            .insert("Rotation", rotation.map(Tag::Float).to_vec());
    }

    pub fn dimension(&self) -> Option<&str> {
        self.data.str("Dimension")
    }

    pub fn set_dimension(&mut self, dimension: &str) {
        self.data.insert("Dimension", dimension);
    }

    /// Reads the player's `respawn` compound, if set.
    pub fn respawn(&self) -> Option<RespawnPoint> {
        let respawn = self.data.compound("respawn")?;
        let &[x, y, z] = respawn.int_array("pos")? else {
            return None;
        };
        Some(RespawnPoint {
            pos: [x, y, z],
            yaw: respawn.float("yaw").unwrap_or(0.0),
            pitch: respawn.float("pitch").unwrap_or(0.0),
            dimension: respawn
                .str("dimension")
                .unwrap_or("minecraft:overworld")
                .to_owned(),
            forced: respawn.bool("forced").unwrap_or(false),
        })
    }

    /// Writes vanilla 26.3's `respawn` compound onto the player file.
    pub fn set_respawn(&mut self, respawn: Option<&RespawnPoint>) {
        match respawn {
            Some(point) => {
                let compound = Compound::new()
                    .with("pos", point.pos.to_vec())
                    .with("yaw", point.yaw)
                    .with("pitch", point.pitch)
                    .with("dimension", point.dimension.as_str())
                    .with("forced", point.forced);
                self.data.insert("respawn", compound);
            }
            None => {
                self.data.remove("respawn");
            }
        }
    }

    /// `playerGameType`, as a game mode id.
    pub fn game_mode(&self) -> Option<i32> {
        self.data.int("playerGameType")
    }

    pub fn set_game_mode(&mut self, mode: i32) {
        self.data.insert("playerGameType", mode);
    }

    /// `previousPlayerGameType`: what `/gamemode` switches back from.
    pub fn previous_game_mode(&self) -> Option<i32> {
        self.data.int("previousPlayerGameType")
    }

    pub fn set_previous_game_mode(&mut self, mode: Option<i32>) {
        match mode {
            Some(mode) => {
                self.data.insert("previousPlayerGameType", mode);
            }
            None => {
                self.data.remove("previousPlayerGameType");
            }
        }
    }

    pub fn abilities(&self) -> Abilities {
        let default = Abilities::default();
        let Some(saved) = self.data.compound("abilities") else {
            return default;
        };
        let flag = |key, default| saved.get(key).and_then(Tag::as_bool).unwrap_or(default);
        let speed = |key, default| saved.get(key).and_then(Tag::as_float).unwrap_or(default);
        Abilities {
            invulnerable: flag("invulnerable", default.invulnerable),
            flying: flag("flying", default.flying),
            may_fly: flag("mayfly", default.may_fly),
            instabuild: flag("instabuild", default.instabuild),
            may_build: flag("mayBuild", default.may_build),
            fly_speed: speed("flySpeed", default.fly_speed),
            walk_speed: speed("walkSpeed", default.walk_speed),
        }
    }

    pub fn set_abilities(&mut self, abilities: Abilities) {
        let mut saved = self
            .data
            .remove("abilities")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        saved.insert("invulnerable", abilities.invulnerable);
        saved.insert("flying", abilities.flying);
        saved.insert("mayfly", abilities.may_fly);
        saved.insert("instabuild", abilities.instabuild);
        saved.insert("mayBuild", abilities.may_build);
        saved.insert("flySpeed", abilities.fly_speed);
        saved.insert("walkSpeed", abilities.walk_speed);
        self.data.insert("abilities", saved);
    }

    pub fn survival(&self) -> Survival {
        let default = Survival::default();
        let data = &self.data;
        Survival {
            health: data.float("Health").unwrap_or(default.health),
            food: data.int("foodLevel").unwrap_or(default.food),
            saturation: data
                .float("foodSaturationLevel")
                .unwrap_or(default.saturation),
            exhaustion: data
                .float("foodExhaustionLevel")
                .unwrap_or(default.exhaustion),
            food_timer: data.int("foodTickTimer").unwrap_or(default.food_timer),
            fall_distance: data
                .double("fall_distance")
                .unwrap_or(default.fall_distance),
            death_time: data.short("DeathTime").unwrap_or(default.death_time),
        }
    }

    pub fn set_survival(&mut self, survival: Survival) {
        let data = &mut self.data;
        data.insert("Health", survival.health);
        data.insert("foodLevel", survival.food);
        data.insert("foodSaturationLevel", survival.saturation);
        data.insert("foodExhaustionLevel", survival.exhaustion);
        data.insert("foodTickTimer", survival.food_timer);
        data.insert("fall_distance", survival.fall_distance);
        data.insert("DeathTime", survival.death_time);
    }

    /// The hotbar slot in hand, 0 to 8.
    pub fn selected_slot(&self) -> Option<i32> {
        self.data.int("SelectedItemSlot")
    }

    pub fn set_selected_slot(&mut self, slot: i32) {
        self.data.insert("SelectedItemSlot", slot);
    }

    /// The `Inventory` list: each saved item with its `Slot`, 0 to 8 for the
    /// hotbar and 9 to 35 for the rest. Entries without a slot are skipped.
    pub fn inventory(&self) -> impl Iterator<Item = (u8, &Compound)> {
        self.data
            .list("Inventory")
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| {
                let entry = entry.as_compound()?;
                Some((u8::try_from(entry.byte("Slot")?).ok()?, entry))
            })
    }

    /// Replaces the `Inventory` list. Each item gets its `Slot` key added.
    pub fn set_inventory(&mut self, items: impl IntoIterator<Item = (u8, Compound)>) {
        let list: Vec<Tag> = items
            .into_iter()
            .map(|(slot, item)| Tag::compound(item.with("Slot", slot as i8)))
            .collect();
        self.data.insert("Inventory", list);
    }

    /// The `equipment` map, by slot name (`head`, `chest`, `legs`, `feet`,
    /// `offhand`, `body`, `saddle`).
    pub fn equipment(&self) -> impl Iterator<Item = (&str, &Compound)> {
        self.data
            .compound("equipment")
            .into_iter()
            .flat_map(Compound::iter)
            .filter_map(|(slot, item)| Some((slot, item.as_compound()?)))
    }

    /// Replaces the `equipment` map, leaving it out when empty as vanilla does.
    pub fn set_equipment<'a>(&mut self, items: impl IntoIterator<Item = (&'a str, Compound)>) {
        let equipment = items
            .into_iter()
            .fold(Compound::new(), |map, (slot, item)| map.with(slot, item));
        if equipment.is_empty() {
            self.data.remove("equipment");
        } else {
            self.data.insert("equipment", equipment);
        }
    }
}

/// A UUID as vanilla names files: lowercase hex in 8-4-4-4-12 groups.
fn hyphenated(uuid: u128) -> String {
    let hex = format!("{uuid:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: u128 = 0x40f5db53_a47a_33ee_b1f6_db0e20deded4;

    #[test]
    fn names_files_and_uuids_as_vanilla_does() {
        assert_eq!(hyphenated(UUID), "40f5db53-a47a-33ee-b1f6-db0e20deded4");
        // The words vanilla wrote for this player.
        let new = PlayerData::new(UUID, 5023);
        assert_eq!(
            new.data.int_array("UUID"),
            Some(&[1089854291, -1535495186, -1309222130, 551476948][..])
        );
    }

    #[test]
    fn writes_replace_the_file_and_keep_the_last_one() {
        let world = std::env::temp_dir().join(format!("patinamc-player-{}", std::process::id()));
        assert_eq!(PlayerData::read(&world, UUID).unwrap(), None);

        let mut player = PlayerData::new(UUID, 5023);
        player.data.insert("foodLevel", 7);
        player.set_pos([1.5, 64.0, -2.5]);
        player.write(&world, UUID).unwrap();
        player.set_pos([3.5, 70.0, -2.5]);
        player.write(&world, UUID).unwrap();

        let read = PlayerData::read(&world, UUID).unwrap().unwrap();
        assert_eq!(read, player);
        assert_eq!(read.data.int("foodLevel"), Some(7));
        let folder = folder(&world);
        let name = hyphenated(UUID);
        fs::remove_file(folder.join(format!("{name}.dat"))).unwrap();
        // With the file gone, the previous save is used.
        let old = PlayerData::read(&world, UUID).unwrap().unwrap();
        assert_eq!(old.pos(), Some([1.5, 64.0, -2.5]));

        // A damaged file is an error, not a fresh player.
        fs::write(folder.join(format!("{name}.dat")), b"not gzip").unwrap();
        assert!(PlayerData::read(&world, UUID).is_err());
        fs::remove_dir_all(world).unwrap();
    }

    #[test]
    fn abilities_keep_unknown_keys_and_default_like_vanilla() {
        let mut player = PlayerData::new(UUID, 5023);
        assert_eq!(player.abilities(), Abilities::default());
        player
            .data
            .insert("abilities", Compound::new().with("modded", 1i8));
        let abilities = Abilities {
            flying: true,
            ..Abilities::default()
        };
        player.set_abilities(abilities);
        assert_eq!(player.abilities(), abilities);
        assert_eq!(
            player.data.compound("abilities").unwrap().byte("modded"),
            Some(1)
        );
    }

    #[test]
    fn inventory_slots_are_bytes() {
        let mut player = PlayerData::new(UUID, 5023);
        let stone = Compound::new()
            .with("id", "minecraft:stone")
            .with("count", 64);
        player.set_inventory([(35, stone.clone())]);
        let saved = player.data.list("Inventory").unwrap()[0]
            .as_compound()
            .unwrap();
        assert_eq!(saved.get("Slot"), Some(&Tag::Byte(35)));
        let (slot, item) = player.inventory().next().unwrap();
        assert_eq!((slot, item.str("id")), (35, Some("minecraft:stone")));
    }

    /// Reads a file vanilla 26.3 wrote and writes it back unchanged.
    /// `PATINAMC_VANILLA_PLAYER` points at the `.dat` file.
    #[test]
    fn vanilla_player_round_trips() {
        let Ok(path) = std::env::var("PATINAMC_VANILLA_PLAYER") else {
            eprintln!("skipped: PATINAMC_VANILLA_PLAYER is not set");
            return;
        };
        let path = PathBuf::from(path);
        let uuid = u128::from_str_radix(
            &path.file_stem().unwrap().to_str().unwrap().replace('-', ""),
            16,
        )
        .unwrap();
        let world = path.parent().unwrap().parent().unwrap().parent().unwrap();
        let player = PlayerData::read(world, uuid).unwrap().unwrap();
        assert!(player.pos().is_some());
        assert!(player.rotation().is_some());
        assert!(player.dimension().is_some());
        assert!(player.game_mode().is_some());
        assert!(player.selected_slot().is_some());

        let copy =
            std::env::temp_dir().join(format!("patinamc-vanilla-player-{}", std::process::id()));
        player.write(&copy, uuid).unwrap();
        assert_eq!(PlayerData::read(&copy, uuid).unwrap(), Some(player));
        fs::remove_dir_all(copy).unwrap();
    }
}
