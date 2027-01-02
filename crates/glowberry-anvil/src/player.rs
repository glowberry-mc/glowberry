//! A player's file, `players/data/<uuid>.dat`: one gzipped compound with the
//! player entity's saved fields.
//!
//! The model is the compound itself with accessors for the keys Glowberry
//! reads and sets. Every other key (health, food, experience, recipes,
//! attributes, anything unknown) is written back as it was read.
//! Items stay as saved item NBT; turning them into stacks is the server's job.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use glowberry_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerData {
    pub data: Compound,
}

/// Vanilla's `respawn` compound on a player file.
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

/// The `recipeBook` compound: what the player has learnt, which of those
/// the book still marks as new, and how each of the four books was left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedRecipeBook {
    /// `recipes`: recipe ids.
    pub recipes: Vec<String>,
    /// `toBeDisplayed`: recipe ids still highlighted.
    pub highlighted: Vec<String>,
    /// Open then filtering, for the crafting, furnace, blast furnace and
    /// smoker books.
    pub settings: [[bool; 2]; 4],
}

/// The flag keys of each book's settings, open then filtering.
const BOOK_FLAGS: [[&str; 2]; 4] = [
    ["isGuiOpen", "isFilteringCraftable"],
    ["isFurnaceGuiOpen", "isFurnaceFilteringCraftable"],
    [
        "isBlastingFurnaceGuiOpen",
        "isBlastingFurnaceFilteringCraftable",
    ],
    ["isSmokerGuiOpen", "isSmokerFilteringCraftable"],
];

/// The folder vanilla keeps player files in.
pub fn folder(world: &Path) -> PathBuf {
    world.join("players/data")
}

// Gzip decoding also returns IO errors, but without an OS error code.
fn os_error(error: &Error) -> bool {
    matches!(error, Error::Io(e) | Error::Nbt(glowberry_nbt::Error::Io(e)) if e.raw_os_error().is_some())
}

fn preserve(current: &Path, copy: &Path) -> std::io::Result<()> {
    // Vanilla's session lock is independent on Linux. Claim the name exclusively.
    let saved = match fs::hard_link(current, copy) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {
            let mut source = File::open(current)?;
            let mut target = File::create_new(copy)?;
            std::io::copy(&mut source, &mut target).and_then(|_| target.sync_all())
        }
    };
    finish_preservation(current, copy, saved)
}

fn finish_preservation(
    current: &Path,
    copy: &Path,
    saved: std::io::Result<()>,
) -> std::io::Result<()> {
    // Retire the damaged name before the next save can rotate it over the backup.
    if let Err(e) = saved.and_then(|()| fs::remove_file(current)) {
        if current.symlink_metadata().is_ok() {
            let _ = fs::remove_file(copy);
        }
        return Err(e);
    }
    Ok(())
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

    /// Recover a damaged file before admitting a player who can save again.
    pub fn read(world: &Path, uuid: u128) -> Result<Option<Self>> {
        let folder = folder(world);
        let name = hyphenated(uuid);
        let current = folder.join(format!("{name}.dat"));
        let primary = Self::read_file(&current);
        let missing = matches!(primary, Ok(None));
        Self::read_with_backup(
            uuid,
            primary,
            || {
                let old = Self::read_file(&folder.join(format!("{name}.dat_old")))?;
                // A dangling link also opens as missing, but would rotate over the backup.
                if missing && old.is_some() && current.is_symlink() {
                    return Err(Error::corrupt(format!(
                        "{name}.dat is a broken link, backup not used"
                    )));
                }
                Ok(old)
            },
            |copy| preserve(&current, &folder.join(copy)),
            std::time::SystemTime::now,
        )
    }

    fn read_file(path: &Path) -> Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let (_, root) = glowberry_nbt::read_disk_gzip(BufReader::new(file), Limits::unlimited())?;
        let data = root
            .into_compound()
            .ok_or_else(|| Error::corrupt(format!("{} is not a compound", path.display())))?;
        Ok(Some(Self { data }))
    }

    /// Disk and embedded worlds use the same recovery rules. On error the
    /// caller must leave the player files alone for the session.
    pub fn read_with_backup(
        uuid: u128,
        current: Result<Option<Self>>,
        backup: impl FnOnce() -> Result<Option<Self>>,
        keep: impl Fn(&str) -> std::io::Result<()>,
        now: impl FnOnce() -> std::time::SystemTime,
    ) -> Result<Option<Self>> {
        let damage = match current {
            Ok(Some(data)) => return Ok(Some(data)),
            Ok(None) => return backup(),
            Err(e) if os_error(&e) => return Err(e),
            Err(e) => e,
        };
        let name = hyphenated(uuid);
        let failed = |why: String| {
            Error::corrupt(format!(
                "{name}.dat damaged ({damage}), backup not used: {why}"
            ))
        };
        let data = match backup() {
            Ok(Some(data)) => data,
            Ok(None) => return Err(failed("missing .dat_old".into())),
            Err(e) if os_error(&e) => return Err(failed(format!("cannot read .dat_old ({e})"))),
            Err(e) => return Err(failed(format!("damaged .dat_old ({e})"))),
        };
        let instant = time::OffsetDateTime::from(now());
        let offset = time::UtcOffset::local_offset_at(instant).unwrap_or(time::UtcOffset::UTC);
        let stamp = instant
            .to_offset(offset)
            .format(time::macros::format_description!(
                "[year]-[month]-[day]_[hour]-[minute]-[second]"
            ))
            .map_err(|e| failed(e.to_string()))?;
        for n in 0..1000 {
            let copy = match n {
                0 => format!("{name}_corrupted_{stamp}.dat"),
                _ => format!("{name}_corrupted_{stamp}_{n}.dat"),
            };
            match keep(&copy) {
                Ok(()) => {
                    tracing::warn!(
                        "{name}.dat damaged ({damage}), using .dat_old, damaged file kept at players/data/{copy}"
                    );
                    return Ok(Some(data));
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(failed(format!(
                        "recovery failed ({e}). The damaged file is at {name}.dat or players/data/{copy}"
                    )));
                }
            }
        }
        Err(failed("no free damaged file name".into()))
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
        glowberry_nbt::write_disk_gzip(&mut file, "", &Tag::compound(self.data.clone()))?;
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

    pub fn seen_credits(&self) -> bool {
        self.data.bool("seenCredits").unwrap_or(false)
    }

    pub fn set_seen_credits(&mut self) {
        self.data.insert("seenCredits", true);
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

    /// Writes vanilla's `respawn` compound onto the player file.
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

    /// The `recipeBook` compound. Missing flags are off, as vanilla reads them.
    pub fn recipe_book(&self) -> Option<SavedRecipeBook> {
        let saved = self.data.compound("recipeBook")?;
        let ids = |key| {
            saved
                .list(key)
                .unwrap_or_default()
                .iter()
                .filter_map(|id| Some(id.as_str()?.to_owned()))
                .collect()
        };
        Some(SavedRecipeBook {
            recipes: ids("recipes"),
            highlighted: ids("toBeDisplayed"),
            settings: BOOK_FLAGS.map(|keys| keys.map(|key| saved.bool(key).unwrap_or(false))),
        })
    }

    /// Replaces the `recipeBook` compound. Vanilla leaves flags that are off
    /// out, and so does this.
    pub fn set_recipe_book(&mut self, book: &SavedRecipeBook) {
        let ids = |ids: &[String]| -> Vec<Tag> {
            ids.iter().map(|id| Tag::string(id.as_str())).collect()
        };
        let mut saved = Compound::new()
            .with("recipes", ids(&book.recipes))
            .with("toBeDisplayed", ids(&book.highlighted));
        for (keys, flags) in BOOK_FLAGS.iter().zip(book.settings) {
            for (key, on) in keys.iter().zip(flags) {
                if on {
                    saved.insert(*key, true);
                }
            }
        }
        self.data.insert("recipeBook", saved);
    }

    /// The `Inventory` list: each saved item with its `Slot`, 0 to 8 for the
    /// hotbar and 9 to 35 for the rest. Entries without a slot are skipped.
    pub fn inventory(&self) -> impl Iterator<Item = (u8, &Compound)> {
        self.slotted_items("Inventory")
    }

    pub fn ender_items(&self) -> impl Iterator<Item = (u8, &Compound)> {
        self.slotted_items("EnderItems")
    }

    fn slotted_items(&self, key: &str) -> impl Iterator<Item = (u8, &Compound)> {
        self.data
            .list(key)
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| {
                let entry = entry.as_compound()?;
                Some((u8::try_from(entry.byte("Slot")?).ok()?, entry))
            })
    }

    /// Replaces the `Inventory` list. Each item gets its `Slot` key added.
    pub fn set_inventory(&mut self, items: impl IntoIterator<Item = (u8, Compound)>) {
        self.set_slotted_items("Inventory", items);
    }

    pub fn set_ender_items(&mut self, items: impl IntoIterator<Item = (u8, Compound)>) {
        self.set_slotted_items("EnderItems", items);
    }

    fn set_slotted_items(&mut self, key: &str, items: impl IntoIterator<Item = (u8, Compound)>) {
        let list: Vec<Tag> = items
            .into_iter()
            .map(|(slot, item)| Tag::compound(item.with("Slot", slot as i8)))
            .collect();
        self.data.insert(key, list);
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
        let world = std::env::temp_dir().join(format!("glowberry-player-{}", std::process::id()));
        assert_eq!(PlayerData::read(&world, UUID).unwrap(), None);

        let mut player = PlayerData::new(UUID, 5023);
        player.data.insert("foodLevel", 7);
        assert!(!player.seen_credits());
        player.set_pos([1.5, 64.0, -2.5]);
        player.write(&world, UUID).unwrap();
        player.set_seen_credits();
        player.set_pos([3.5, 70.0, -2.5]);
        player.write(&world, UUID).unwrap();

        let read = PlayerData::read(&world, UUID).unwrap().unwrap();
        assert_eq!(read, player);
        assert_eq!(read.data.int("foodLevel"), Some(7));
        assert!(read.seen_credits());
        let folder = folder(&world);
        let name = hyphenated(UUID);
        fs::remove_file(folder.join(format!("{name}.dat"))).unwrap();
        // With the file gone, the previous save is used.
        let old = PlayerData::read(&world, UUID).unwrap().unwrap();
        assert_eq!(old.pos(), Some([1.5, 64.0, -2.5]));
        assert!(!old.seen_credits());

        // Two damaged files must not become a fresh writable player.
        fs::write(folder.join(format!("{name}.dat")), b"not gzip").unwrap();
        fs::write(folder.join(format!("{name}.dat_old")), b"also damaged").unwrap();
        assert!(PlayerData::read(&world, UUID).is_err());
        assert_eq!(
            fs::read(folder.join(format!("{name}.dat_old"))).unwrap(),
            b"also damaged"
        );
        fs::remove_dir_all(world).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn os_errors_leave_both_player_files_alone() {
        use std::os::unix::fs::symlink;
        let world =
            std::env::temp_dir().join(format!("glowberry-player-io-{}", std::process::id()));
        let player = PlayerData::new(UUID, 5023);
        player.write(&world, UUID).unwrap();
        let folder = folder(&world);
        let file = folder.join(format!("{}.dat", hyphenated(UUID)));
        let old = file.with_extension("dat_old");
        fs::rename(&file, &old).unwrap();
        let good = fs::read(&old).unwrap();

        // Following a loop fails even as root, unlike a permissions check.
        symlink(&file, &file).unwrap();
        let error = PlayerData::read(&world, UUID).unwrap_err();
        assert!(matches!(error, Error::Io(e) if e.raw_os_error().is_some()));
        assert_eq!(fs::read_link(&file).unwrap(), file);
        assert_eq!(fs::read(&old).unwrap(), good);
        fs::remove_file(&file).unwrap();

        // Opening a directory succeeds on Linux, then reading through gzip fails.
        fs::create_dir(&file).unwrap();
        let error = PlayerData::read(&world, UUID).unwrap_err();
        assert!(
            matches!(error, Error::Nbt(glowberry_nbt::Error::Io(e)) | Error::Io(e) if e.raw_os_error().is_some())
        );
        assert!(file.is_dir());
        assert_eq!(fs::read(&old).unwrap(), good);
        fs::remove_dir(&file).unwrap();

        fs::write(&file, b"broken").unwrap();
        fs::remove_file(&old).unwrap();
        symlink(&old, &old).unwrap();
        let error = PlayerData::read(&world, UUID).unwrap_err().to_string();
        assert!(!error.contains("damaged .dat_old"), "{error}");
        assert_eq!(fs::read(&file).unwrap(), b"broken");
        assert_eq!(fs::read_link(&old).unwrap(), old);
        assert_eq!(fs::read_dir(folder).unwrap().count(), 2);
        fs::remove_dir_all(world).unwrap();
    }

    #[test]
    fn failed_removal_keeps_the_copy_when_the_original_has_gone() {
        let dir = std::env::temp_dir().join(format!("glowberry-retire-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let current = dir.join("player.dat");
        let copy = dir.join("player_corrupted.dat");
        fs::write(&current, b"damaged").unwrap();
        fs::rename(&current, &copy).unwrap();
        let error = finish_preservation(&current, &copy, Ok(())).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
        assert_eq!(fs::read(copy).unwrap(), b"damaged");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recovery_refuses_to_save_when_the_damaged_file_cannot_be_kept() {
        let error = PlayerData::read_with_backup(
            UUID,
            Err(Error::corrupt("bad gzip")),
            || Ok(Some(PlayerData::new(UUID, 5023))),
            |_| Err(ErrorKind::PermissionDenied.into()),
            || std::time::UNIX_EPOCH,
        )
        .unwrap_err();
        assert!(error.to_string().contains("recovery failed"));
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

    #[test]
    fn recipe_books_are_saved_as_vanilla_saves_them() {
        let mut player = PlayerData::new(UUID, 5023);
        assert_eq!(player.recipe_book(), None);
        let mut book = SavedRecipeBook {
            recipes: vec![
                "minecraft:oak_planks".into(),
                "minecraft:crafting_table".into(),
            ],
            highlighted: vec!["minecraft:oak_planks".into()],
            ..SavedRecipeBook::default()
        };
        book.settings[0] = [true, false];
        book.settings[3] = [false, true];
        player.set_recipe_book(&book);
        assert_eq!(player.recipe_book(), Some(book));
        let saved = player.data.compound("recipeBook").unwrap();
        assert_eq!(saved.get("isGuiOpen"), Some(&Tag::Byte(1)));
        assert_eq!(saved.get("isSmokerFilteringCraftable"), Some(&Tag::Byte(1)));
        // Flags that are off are left out, as in vanilla's files.
        assert_eq!(saved.get("isFilteringCraftable"), None);
        assert_eq!(saved.entries().len(), 4);
        assert_eq!(
            saved.list("toBeDisplayed"),
            Some(&[Tag::string("minecraft:oak_planks")][..])
        );
    }

    /// Reads a file vanilla 26.3 wrote and writes it back unchanged.
    /// `GLOWBERRY_VANILLA_PLAYER` points at the `.dat` file.
    #[test]
    fn vanilla_player_round_trips() {
        let Ok(path) = std::env::var("GLOWBERRY_VANILLA_PLAYER") else {
            eprintln!("skipped: GLOWBERRY_VANILLA_PLAYER is not set");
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
            std::env::temp_dir().join(format!("glowberry-vanilla-player-{}", std::process::id()));
        player.write(&copy, uuid).unwrap();
        assert_eq!(PlayerData::read(&copy, uuid).unwrap(), Some(player));
        fs::remove_dir_all(copy).unwrap();
    }
}
