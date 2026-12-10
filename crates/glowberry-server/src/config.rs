//! Server settings. Defaults match vanilla's `server.properties` where vanilla
//! has an equivalent; environment variables override them for now.

use std::{env, net::SocketAddr, path::PathBuf};

use glowberry_protocol::packets::play::GameMode;

#[derive(Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub motd: String,
    pub contact: Option<String>,
    pub max_players: usize,
    /// Chunks around each player that are sent to the client.
    pub view_distance: u8,
    /// Chunks around each player that tick.
    pub simulation_distance: u8,
    /// Packets at least this big are compressed.
    pub compression_threshold: usize,
    /// Encrypt connections and check players with Mojang's session server, as
    /// vanilla's `online-mode` does. Off, players get offline UUIDs and no skins.
    pub online_mode: bool,
    /// Where `hasJoined` lives. Not a setting: tests point it at a fake.
    pub session_server: String,
    /// The world folder, vanilla's `level-name`.
    pub world: PathBuf,
    /// The generator for a new world, vanilla's `level-type`. An existing
    /// world keeps the one it was made with.
    pub level_type: LevelType,
    /// The seed for a new world, vanilla's `level-seed`: random when `None`.
    pub seed: Option<i64>,
    /// Whether a new world gets structures, vanilla's `generate-structures`.
    /// An existing world keeps the setting it was made with.
    pub generate_structures: bool,
    /// Temporary opt-in while new End chunks generate as void.
    pub experimental_end: bool,
    /// Threads that generate terrain for chunks not on disk yet.
    pub worldgen_threads: usize,
    /// The game mode new players start in, vanilla's `gamemode`.
    pub game_mode: GameMode,
    /// Shows tick time, chunk generation and memory under the player list,
    /// for watching a test server. Vanilla has no such thing.
    pub tab_stats: bool,
}

/// The world types Glowberry can generate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LevelType {
    Normal,
    Flat,
}

impl LevelType {
    /// Reads `level-type` as vanilla does: case-insensitive, with or without
    /// the `minecraft:` namespace, and `default` as the old name of `normal`.
    /// An unknown type falls back to normal with a warning, as in vanilla;
    /// vanilla types Glowberry can't generate yet are refused.
    pub fn parse(value: &str) -> Result<Self, String> {
        let value = value.to_lowercase();
        let name = value.strip_prefix("minecraft:").unwrap_or(&value);
        match name {
            "normal" | "default" => Ok(Self::Normal),
            "flat" => Ok(Self::Flat),
            "large_biomes"
            | "largebiomes"
            | "amplified"
            | "single_biome_surface"
            | "debug_all_block_states" => Err(format!(
                "GLOWBERRY_LEVEL_TYPE: Glowberry can't generate {value} worlds yet, only normal and flat"
            )),
            _ => {
                tracing::warn!("unknown GLOWBERRY_LEVEL_TYPE {value:?}, using normal");
                Ok(Self::Normal)
            }
        }
    }
}

/// Reads `gamemode` as vanilla does: a name or a numeric id, falling back
/// to survival.
pub fn parse_game_mode(value: &str) -> GameMode {
    let value = value.trim();
    value
        .parse()
        .ok()
        .and_then(GameMode::from_id)
        .or_else(|| GameMode::from_name(value))
        .unwrap_or(GameMode::Survival)
}

/// Reads `level-seed` as vanilla does: blank means random, a whole number is
/// used as it is, and any other text is hashed the way Java hashes strings.
pub fn parse_seed(value: &str) -> Option<i64> {
    // Java's trim, which drops control characters as well as spaces.
    let value = value.trim_matches(|c: char| c <= ' ');
    if value.is_empty() {
        return None;
    }
    // Java's Long.parseLong takes a sign but no other decoration.
    if let Ok(seed) = value.parse() {
        return Some(seed);
    }
    let hash = value.encode_utf16().fold(0i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    });
    Some(i64::from(hash))
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 25565)),
            motd: "A Glowberry server".into(),
            contact: None,
            max_players: 20,
            view_distance: 10,
            simulation_distance: 10,
            compression_threshold: glowberry_protocol::frame::DEFAULT_COMPRESSION_THRESHOLD,
            online_mode: true,
            session_server: "https://sessionserver.mojang.com".into(),
            world: "world".into(),
            level_type: LevelType::Normal,
            seed: None,
            generate_structures: true,
            experimental_end: false,
            worldgen_threads: default_worldgen_threads(),
            game_mode: GameMode::Survival,
            tab_stats: false,
        }
    }
}

/// A quarter of the cores, from one to four. Generation comes in bursts
/// when players join or explore, and a shared machine has other work for the
/// rest. Two workers finished about 19 chunks per second on a shared i7-6700K
/// in the seed 42 pregeneration benchmark, including light and saves.
fn default_worldgen_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    (cores / 4).clamp(1, 4)
}

impl Config {
    /// Defaults, with `GLOWBERRY_BIND`, `GLOWBERRY_MOTD`, `GLOWBERRY_CONTACT`, `GLOWBERRY_VIEW_DISTANCE`,
    /// `GLOWBERRY_ONLINE_MODE`, `GLOWBERRY_WORLD`, `GLOWBERRY_LEVEL_TYPE`,
    /// `GLOWBERRY_SEED`, `GLOWBERRY_GENERATE_STRUCTURES`, `GLOWBERRY_EXPERIMENTAL_END`,
    /// `GLOWBERRY_WORLDGEN_THREADS`, `GLOWBERRY_GAMEMODE` and `GLOWBERRY_TAB_STATS`
    /// applied.
    pub fn from_env() -> Result<Self, String> {
        let mut config = Self::default();
        if let Ok(bind) = env::var("GLOWBERRY_BIND") {
            config.bind = bind.parse().map_err(|e| format!("GLOWBERRY_BIND: {e}"))?;
        }
        if let Ok(motd) = env::var("GLOWBERRY_MOTD") {
            config.motd = motd;
        }
        config.contact = env::var("GLOWBERRY_CONTACT")
            .ok()
            .filter(|value| !value.is_empty());
        if let Ok(distance) = env::var("GLOWBERRY_VIEW_DISTANCE") {
            config.view_distance = distance
                .parse()
                .ok()
                .filter(|d| (2..=32).contains(d))
                .ok_or("GLOWBERRY_VIEW_DISTANCE must be 2 to 32")?;
        }
        if let Ok(online) = env::var("GLOWBERRY_ONLINE_MODE") {
            config.online_mode = online
                .parse()
                .map_err(|_| "GLOWBERRY_ONLINE_MODE must be true or false")?;
        }
        if let Some(world) = env::var_os("GLOWBERRY_WORLD") {
            config.world = world.into();
        }
        if let Ok(level_type) = env::var("GLOWBERRY_LEVEL_TYPE") {
            config.level_type = LevelType::parse(&level_type)?;
        }
        if let Ok(seed) = env::var("GLOWBERRY_SEED") {
            config.seed = parse_seed(&seed);
        }
        if let Ok(structures) = env::var("GLOWBERRY_GENERATE_STRUCTURES") {
            config.generate_structures = structures
                .parse()
                .map_err(|_| "GLOWBERRY_GENERATE_STRUCTURES must be true or false")?;
        }
        if let Ok(end) = env::var("GLOWBERRY_EXPERIMENTAL_END") {
            config.experimental_end = end
                .parse()
                .map_err(|_| "GLOWBERRY_EXPERIMENTAL_END must be true or false")?;
        }
        if let Ok(threads) = env::var("GLOWBERRY_WORLDGEN_THREADS") {
            config.worldgen_threads = threads
                .parse()
                .ok()
                .filter(|&t| (1..=64).contains(&t))
                .ok_or("GLOWBERRY_WORLDGEN_THREADS must be 1 to 64")?;
        }
        if let Ok(mode) = env::var("GLOWBERRY_GAMEMODE") {
            config.game_mode = parse_game_mode(&mode);
        }
        if let Ok(stats) = env::var("GLOWBERRY_TAB_STATS") {
            config.tab_stats = stats
                .parse()
                .map_err(|_| "GLOWBERRY_TAB_STATS must be true or false")?;
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_parse_like_vanilla() {
        // Vanilla 26.3 saved this seed for `level-seed=patina`.
        assert_eq!(parse_seed("patina"), Some(-995_360_679));
        assert_eq!(
            parse_seed(" -4172144997902289642\t"),
            Some(-4_172_144_997_902_289_642)
        );
        assert_eq!(parse_seed("+7"), Some(7));
        assert_eq!(parse_seed("   "), None);
    }

    #[test]
    fn game_modes_parse_like_vanilla() {
        assert_eq!(parse_game_mode("creative"), GameMode::Creative);
        assert_eq!(parse_game_mode("3"), GameMode::Spectator);
        assert_eq!(parse_game_mode("Creative"), GameMode::Survival);
        assert_eq!(parse_game_mode("7"), GameMode::Survival);
    }

    #[test]
    fn level_types_parse_like_vanilla() {
        assert_eq!(LevelType::parse("normal"), Ok(LevelType::Normal));
        assert_eq!(LevelType::parse("Minecraft:Flat"), Ok(LevelType::Flat));
        assert_eq!(LevelType::parse("default"), Ok(LevelType::Normal));
        assert!(LevelType::parse("amplified").is_err());
        assert_eq!(LevelType::parse("nonsense"), Ok(LevelType::Normal));
    }
}
