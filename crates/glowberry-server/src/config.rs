//! Startup settings from `server.properties`, with environment overrides.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt::Write as _,
    net::{Ipv4Addr, SocketAddr},
    ops::Range,
    path::PathBuf,
    time::Duration,
};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    env, fs,
    io::{self, Write as _},
    net::ToSocketAddrs,
    path::Path,
};

use glowberry_anvil::{Compression, Difficulty};
use glowberry_protocol::packets::play::GameMode;
use serde::{Deserialize, de::IgnoredAny};

const FILE: &str = "server.properties";

#[derive(Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub motd: Live<String>,
    pub contact: Option<String>,
    pub max_players: Live<usize>,
    /// Answer server lists at all.
    pub status_replies: Live<bool>,
    /// Answer pings from clients older than the current protocol.
    pub legacy_status: bool,
    /// Leave names out of the server list.
    pub hide_online_players: Live<bool>,
    /// Name players' addresses in the log.
    pub log_ips: bool,
    /// Ask the session server whether a player authenticated from the
    /// address they connect from.
    pub prevent_proxy_connections: bool,
    /// Packets a second before a client is disconnected. Zero has no limit.
    pub rate_limit: u32,
    /// New connections per source address before throttling. Zero disables it.
    pub connection_burst: u32,
    /// Chunks around each player that are sent to the client.
    pub view_distance: Live<u8>,
    /// Chunks around each player that tick.
    pub simulation_distance: Live<u8>,
    /// Packets at least this big are compressed.
    pub compression_threshold: Option<usize>,
    /// Encrypt connections and check players with Mojang's session server, as
    /// vanilla's `online-mode` does. Off, players get offline UUIDs and no skins.
    pub online_mode: bool,
    /// Lifetime of the advertised X25519 key. Zero gives each login its own.
    pub key_rotation_period_seconds: u32,
    /// Comma-separated IDs supplied in the handshake query.
    pub allowed_connection_ids: Box<str>,
    pub enforce_secure_profile: bool,
    /// Let in players whom another server sent here.
    pub accepts_transfers: Live<bool>,
    pub resource_pack: PackSettings,
    pub bug_report_link: String,
    /// Ask players to accept the text in `codeofconduct/`.
    pub code_of_conduct: bool,
    pub(crate) certificate_keys: Vec<Vec<u8>>,
    pub chat_spam_threshold_seconds: i32,
    pub command_spam_threshold_seconds: i32,
    pub text_filtering_config: String,
    pub text_filtering_version: i32,
    pub allow_flight: Live<bool>,
    /// Minutes without a sign of life before a player is disconnected. Zero
    /// or less never does.
    pub player_idle_timeout: Live<i32>,
    /// Seconds without a player before the world stands still. Zero or less
    /// never does.
    pub pause_when_empty_seconds: Live<i32>,
    /// The longest a tick may take in milliseconds before the watchdog ends
    /// the server. `None` runs no watchdog.
    pub max_tick_time: Option<Duration>,
    /// Neighbour updates one block change may set off. Negative has no limit.
    pub max_chained_neighbour_updates: i32,
    /// How far away players see entities, as a percentage of the usual.
    pub entity_broadcast_range: Live<u16>,
    pub whitelist_enabled: bool,
    pub enforce_whitelist: Live<bool>,
    pub broadcast_console_to_ops: bool,
    pub rcon: Option<Rcon>,
    pub broadcast_rcon_to_ops: bool,
    /// The UDP port for server details, when `enable-query` is on.
    pub query_port: Option<u16>,
    pub management: Option<Management>,
    /// Seconds between status notices to management clients. Zero sends none.
    pub status_heartbeat_interval: Live<u32>,
    pub op_permission_level: Live<u8>,
    /// What data pack functions may run.
    pub function_permission_level: u8,
    pub max_world_size: i32,
    pub spawn_protection: Live<u32>,
    pub difficulty: Difficulty,
    /// Where `hasJoined` lives. Not a setting: tests point it at a fake.
    pub session_server: String,
    /// The world folder, vanilla's `level-name`.
    pub world: PathBuf,
    /// The generator for a new world, vanilla's `level-type`. An existing
    /// world keeps the one it was made with.
    pub level_type: LevelType,
    /// The layers and biome of a new flat world, vanilla's
    /// `generator-settings`. JSON that has only been checked to be an object,
    /// since other types and existing worlds ignore it. Emptied once the
    /// world is open.
    pub generator_settings: String,
    /// A new world gets a chest of supplies by its spawn. Vanilla takes this
    /// from the command line only.
    pub bonus_chest: bool,
    /// The seed for a new world, vanilla's `level-seed`: random when `None`.
    pub seed: Option<i64>,
    /// Whether a new world gets structures, vanilla's `generate-structures`.
    /// An existing world keeps the setting it was made with.
    pub generate_structures: bool,
    /// Opt in to the End while the dragon fight is missing.
    pub experimental_end: bool,
    /// Threads that generate terrain for chunks not on disk yet.
    pub worldgen_threads: usize,
    /// Runs the world's IO and generation on the thread that ticks it, so a
    /// test gets the same result however busy the machine is. The files are
    /// still the ones in `world`.
    #[cfg(test)]
    pub inline_io: bool,
    /// The game mode new players start in, vanilla's `gamemode`.
    pub game_mode: GameMode,
    /// Apply the default mode on every login, vanilla’s `force-gamemode`.
    pub force_game_mode: Live<bool>,
    /// Enable `hardcore` when creating a world. Existing worlds keep their setting.
    pub hardcore: bool,
    /// How chunks are compressed as they are saved. Reading takes any kind.
    pub region_compression: Compression,
    /// Wait for each chunk to reach the disk.
    pub sync_chunk_writes: bool,
    /// Data packs a new world starts with, and those it starts without.
    pub initial_enabled_packs: Vec<String>,
    pub initial_disabled_packs: Vec<String>,
    /// Shows tick time, chunk generation and memory under the player list,
    /// for watching a test server. Vanilla has no such thing.
    pub tab_stats: bool,
    /// Only a running server writes changes made by commands to this file.
    pub properties_path: Option<PathBuf>,
}

/// A setting the management server can change while the server runs.
pub struct Live<T>(std::sync::RwLock<T>);

impl<T: Clone> Live<T> {
    pub fn get(&self) -> T {
        self.0.read().expect("setting lock poisoned").clone()
    }

    pub fn set(&self, value: T) {
        *self.0.write().expect("setting lock poisoned") = value;
    }
}

impl<T: Clone> Clone for Live<T> {
    fn clone(&self) -> Self {
        self.get().into()
    }
}

impl<T> From<T> for Live<T> {
    fn from(value: T) -> Self {
        Self(value.into())
    }
}

/// The server resource pack, as written. There is none without a `url`.
#[derive(Clone)]
pub struct PackSettings {
    pub url: String,
    pub id: String,
    pub sha1: String,
    /// A JSON text component.
    pub prompt: String,
    /// Disconnect players who decline it.
    pub required: bool,
}

/// Commands over TCP, when `enable-rcon` is on.
#[derive(Clone)]
pub struct Rcon {
    pub port: u16,
    pub password: Secret,
}

/// The JSON-RPC API, when `management-server-enabled` is on.
#[derive(Clone)]
pub struct Management {
    pub host: String,
    /// Zero picks a free port.
    pub port: u16,
    pub secret: Secret,
    /// Sites whose pages may connect.
    pub origins: Vec<String>,
    /// `None` serves plain text.
    pub tls: Option<Keystore>,
}

/// A certificate and its key, in a PKCS#12 file.
#[derive(Clone)]
pub struct Keystore {
    pub path: PathBuf,
    pub password: Secret,
}

impl Management {
    /// Fails without repeating the secret, which might be half right.
    fn check_secret(&self) -> Result<(), String> {
        let secret = &self.secret.0;
        let valid = secret.len() == 40 && secret.bytes().all(|c| c.is_ascii_alphanumeric());
        if valid || secret.is_empty() {
            Ok(())
        } else {
            Err("management-server-secret must be 40 letters and digits".into())
        }
    }
}

/// A password that stays out of logs: `Debug` hides it and nothing prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// As vanilla makes them: 40 letters and digits.
    #[cfg(not(target_arch = "wasm32"))]
    fn generate() -> Self {
        const ALPHABET: &[u8; 62] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let mut secret = String::new();
        while secret.len() < 40 {
            let mut bytes = [0; 64];
            getrandom::fill(&mut bytes).expect("reading random bytes");
            // Drop what would favour the start of the alphabet.
            let even = bytes.iter().filter(|byte| **byte < 248);
            secret.extend(even.map(|byte| char::from(ALPHABET[usize::from(byte % 62)])));
        }
        secret.truncate(40);
        Self(secret)
    }

    /// For a program that reads a password as one line.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn line(&self) -> String {
        format!("{}\n", self.0)
    }

    pub fn is_blank(&self) -> bool {
        self.0.is_empty()
    }

    /// Takes the same time wherever a guess goes wrong and whatever its length.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn matches(&self, guess: &[u8]) -> bool {
        use ring::{hmac, rand};
        let key = hmac::Key::generate(hmac::HMAC_SHA256, &rand::SystemRandom::new())
            .expect("reading random bytes");
        !self.is_blank()
            && hmac::verify(&key, guess, hmac::sign(&key, self.0.as_bytes()).as_ref()).is_ok()
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Vanilla's world types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LevelType {
    Normal,
    Flat,
    LargeBiomes,
    Amplified,
    SingleBiomeSurface,
    FlatAllDimensions,
    Debug,
}

impl LevelType {
    /// Reads `level-type` as vanilla does: case-insensitive, with or without
    /// the `minecraft:` namespace. An unknown type falls back to normal with
    /// a warning. That includes the old names of a few.
    fn parse(key: &str, value: &str) -> Self {
        let value = value.to_lowercase();
        let name = value.strip_prefix("minecraft:").unwrap_or(&value);
        match name {
            "normal" => Self::Normal,
            "flat" => Self::Flat,
            "large_biomes" => Self::LargeBiomes,
            "amplified" => Self::Amplified,
            "single_biome_surface" => Self::SingleBiomeSurface,
            "flat_all_dimensions" => Self::FlatAllDimensions,
            "debug_all_block_states" => Self::Debug,
            _ => {
                tracing::warn!("unknown {key} {value:?}, using normal");
                Self::Normal
            }
        }
    }
}

/// Checks `generator-settings` as vanilla does: a JSON object, or nothing at
/// all. Whatever follows the object is ignored.
fn check_generator_settings(key: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Ok(());
    }
    let problem = match IgnoredAny::deserialize(&mut serde_json::Deserializer::from_str(value)) {
        Ok(_) if value.trim_start().starts_with('{') => return Ok(()),
        Ok(_) => "it is another kind of value".to_owned(),
        Err(e) => e.to_string(),
    };
    Err(format!("{key} must be a JSON object: {problem}"))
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

#[cfg(not(target_arch = "wasm32"))]
impl Default for Config {
    fn default() -> Self {
        Self::read(
            &mut Properties::default(),
            |_| None,
            default_worldgen_threads,
        )
        .expect("valid server defaults")
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn default_worldgen_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    worldgen_workers(cores)
}

/// Keep two workers available for bursts when the host has room for both.
#[cfg(not(target_arch = "wasm32"))]
fn worldgen_workers(cores: usize) -> usize {
    (cores / 2).clamp(2, 4).min(cores)
}

impl Config {
    pub(crate) fn secure_chat(&self) -> bool {
        self.online_mode && self.enforce_secure_profile && !self.certificate_keys.is_empty()
    }

    /// No host environment, address lookup or CPU count probe.
    #[cfg(any(test, feature = "embedded"))]
    pub fn local_defaults() -> Self {
        Self::read(&mut Properties::default(), |_| None, || 0).expect("valid server defaults")
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(write_defaults: bool) -> Result<Self, String> {
        Self::load_at(Path::new(FILE), write_defaults, |key| env::var_os(key))
    }

    /// The settings in a file, whatever the environment says.
    #[cfg(test)]
    pub(crate) fn from_file(path: &Path) -> Result<Self, String> {
        Self::load_at(path, false, |_| None)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_at(
        path: &Path,
        write_defaults: bool,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, String> {
        let mut properties = Properties::open(path)?;
        let mut config = Self::read(&mut properties, env, default_worldgen_threads)?;
        for key in properties.entries.keys() {
            tracing::warn!(property = ?key, "unknown server property");
        }
        if write_defaults {
            if !properties.missing.is_empty() {
                properties.append_missing();
                if let Err(error) = properties.save(path) {
                    tracing::warn!("{error}");
                }
            }
            config.properties_path = Some(path.to_owned());
            if let Some(management) = &mut config.management
                && management.secret.is_blank()
            {
                let secret = Secret::generate();
                management.secret = secret.clone();
                config.save_property("management-server-secret", &secret.0)?;
            }
        }
        Ok(config)
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn load_for_test(path: &Path, write_defaults: bool) -> Result<Self, String> {
        Self::load_at(path, write_defaults, |_| None)
    }

    fn read(
        file: &mut Properties,
        env: impl Fn(&str) -> Option<OsString>,
        default_threads: fn() -> usize,
    ) -> Result<Self, String> {
        let env_text = |key: &str| env(key).and_then(|value| value.into_string().ok());
        let address = file.take("server-ip", "");
        let port = file.take("server-port", "25565");
        let bind = if let Some(bind) = env_text("GLOWBERRY_BIND") {
            bind.parse().map_err(|e| format!("GLOWBERRY_BIND: {e}"))?
        } else {
            let port = parse("server-port", &port)?;
            let address = address.trim();
            let address = address
                .strip_prefix('[')
                .and_then(|inner| inner.strip_suffix(']'))
                .unwrap_or(address);
            if address.is_empty() {
                SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))
            } else {
                #[cfg(target_arch = "wasm32")]
                return Err("server-ip cannot be resolved on an embedded host".into());
                #[cfg(not(target_arch = "wasm32"))]
                (address, port)
                    .to_socket_addrs()
                    .map_err(|e| format!("server-ip: {e}"))?
                    .next()
                    .ok_or("server-ip did not resolve to an address")?
            }
        };
        let mut get = |key, default, override_key| {
            let value = file.take(key, default);
            match env_text(override_key) {
                Some(value) => (override_key, value),
                None => (key, value),
            }
        };
        let (_, motd) = get("motd", "A Minecraft Server", "GLOWBERRY_MOTD");
        let (_, contact) = get("status-contact-details", "", "GLOWBERRY_CONTACT");
        let (key, distance) = get("view-distance", "10", "GLOWBERRY_VIEW_DISTANCE");
        let view_distance = distance_in_chunks(key, &distance)?;
        let (key, online) = get("online-mode", "true", "GLOWBERRY_ONLINE_MODE");
        let online_mode = boolean(key, &online)?;
        let (key, flight) = get("allow-flight", "false", "GLOWBERRY_ALLOW_FLIGHT");
        let allow_flight = boolean(key, &flight)?;
        let (key, burst) = get("connection-burst", "8", "GLOWBERRY_CONNECTION_BURST");
        let connection_burst = parse(key, &burst)?;
        let (key, level_type) = get("level-type", "minecraft:normal", "GLOWBERRY_LEVEL_TYPE");
        let level_type = LevelType::parse(key, &level_type);
        let (key, generator_settings) =
            get("generator-settings", "{}", "GLOWBERRY_GENERATOR_SETTINGS");
        check_generator_settings(key, &generator_settings)?;
        let (_, seed) = get("level-seed", "", "GLOWBERRY_SEED");
        let (key, structures) = get(
            "generate-structures",
            "true",
            "GLOWBERRY_GENERATE_STRUCTURES",
        );
        let generate_structures = boolean(key, &structures)?;
        let (_, game_mode) = get("gamemode", "survival", "GLOWBERRY_GAMEMODE");
        let (key, value) = get("force-gamemode", "false", "GLOWBERRY_FORCE_GAMEMODE");
        let force_game_mode = boolean(key, &value)?;
        let (key, value) = get("hardcore", "false", "GLOWBERRY_HARDCORE");
        let hardcore = boolean(key, &value)?;
        let (_, whitelist) = get("white-list", "true", "GLOWBERRY_WHITELIST");
        let (key, value) = get("enforce-whitelist", "false", "GLOWBERRY_ENFORCE_WHITELIST");
        let enforce_whitelist = boolean(key, &value)?;
        let (key, value) = get(
            "broadcast-console-to-ops",
            "true",
            "GLOWBERRY_BROADCAST_CONSOLE_TO_OPS",
        );
        let broadcast_console_to_ops = boolean(key, &value)?;
        let (key, value) = get("op-permission-level", "4", "GLOWBERRY_OP_PERMISSION_LEVEL");
        let op_permission_level = match parse::<i32>(key, &value) {
            Ok(level) => level.clamp(0, 4) as u8,
            Err(_) if key == "op-permission-level" => 4,
            Err(error) => return Err(error),
        };
        let (key, value) = get(
            "function-permission-level",
            "2",
            "GLOWBERRY_FUNCTION_PERMISSION_LEVEL",
        );
        let function_permission_level = parse::<i32>(key, &value)?.clamp(0, 4) as u8;
        let enabled = boolean("enable-rcon", &file.take("enable-rcon", "false"))?;
        let port = file.take("rcon.port", "25575");
        let password = Secret::from(file.take("rcon.password", ""));
        let rcon = enabled
            .then(|| parse("rcon.port", &port).map(|port| Rcon { port, password }))
            .transpose()?;
        let broadcast_rcon_to_ops = boolean(
            "broadcast-rcon-to-ops",
            &file.take("broadcast-rcon-to-ops", "true"),
        )?;
        let enabled = boolean("enable-query", &file.take("enable-query", "false"))?;
        let port = file.take("query.port", "25565");
        let query_port = enabled.then(|| parse("query.port", &port)).transpose()?;
        let management = Self::management(file, env_text)?;
        let heartbeat = file.take("status-heartbeat-interval", "0");
        let heartbeat = parse::<u32>("status-heartbeat-interval", &heartbeat)?;
        let world = file.take("level-name", "world");
        let compression = file.take(
            "network-compression-threshold",
            &glowberry_protocol::frame::DEFAULT_COMPRESSION_THRESHOLD.to_string(),
        );
        let compression_threshold =
            usize::try_from(parse::<i32>("network-compression-threshold", &compression)?).ok();
        let difficulty = file.take("difficulty", "easy");
        let difficulty = match difficulty.trim() {
            "0" => Difficulty::Peaceful,
            "1" => Difficulty::Easy,
            "2" => Difficulty::Normal,
            "3" => Difficulty::Hard,
            name => Difficulty::parse(name).unwrap_or_default(),
        };
        Ok(Self {
            bind,
            motd: motd.into(),
            contact: Some(contact).filter(|value| !value.is_empty()),
            max_players: parse::<i32>("max-players", &file.take("max-players", "20"))?
                .try_into()
                .map(usize::into)
                .map_err(|_| "max-players must be at least 0")?,
            status_replies: flag(file, "enable-status", true)?.into(),
            legacy_status: flag(file, "enable-legacy-status", true)?,
            hide_online_players: flag(file, "hide-online-players", false)?.into(),
            log_ips: flag(file, "log-ips", true)?,
            prevent_proxy_connections: flag(file, "prevent-proxy-connections", false)?,
            rate_limit: number::<i32>(file, "rate-limit", "0")?
                .max(0)
                .cast_unsigned(),
            connection_burst,
            view_distance: view_distance.into(),
            simulation_distance: distance_in_chunks(
                "simulation-distance",
                &file.take("simulation-distance", "10"),
            )?
            .into(),
            compression_threshold,
            online_mode,
            key_rotation_period_seconds: number::<i32>(file, "key-rotation-period-seconds", "60")?
                .max(0)
                .cast_unsigned(),
            allowed_connection_ids: file.take("allowed-connection-ids", "").into(),
            enforce_secure_profile: boolean(
                "enforce-secure-profile",
                &file.take("enforce-secure-profile", "true"),
            )?,
            accepts_transfers: boolean(
                "accepts-transfers",
                &file.take("accepts-transfers", "false"),
            )?
            .into(),
            resource_pack: PackSettings {
                url: file.take("resource-pack", ""),
                id: file.take("resource-pack-id", ""),
                sha1: file.take("resource-pack-sha1", ""),
                prompt: file.take("resource-pack-prompt", ""),
                required: boolean(
                    "require-resource-pack",
                    &file.take("require-resource-pack", "false"),
                )?,
            },
            bug_report_link: file.take("bug-report-link", ""),
            code_of_conduct: boolean(
                "enable-code-of-conduct",
                &file.take("enable-code-of-conduct", "false"),
            )?,
            certificate_keys: Vec::new(),
            chat_spam_threshold_seconds: parse(
                "chat-spam-threshold-seconds",
                &file.take("chat-spam-threshold-seconds", "10"),
            )?,
            command_spam_threshold_seconds: parse(
                "command-spam-threshold-seconds",
                &file.take("command-spam-threshold-seconds", "10"),
            )?,
            text_filtering_config: file.take("text-filtering-config", ""),
            text_filtering_version: parse(
                "text-filtering-version",
                &file.take("text-filtering-version", "0"),
            )?,
            allow_flight: allow_flight.into(),
            player_idle_timeout: number::<i32>(file, "player-idle-timeout", "0")?.into(),
            pause_when_empty_seconds: number::<i32>(file, "pause-when-empty-seconds", "60")?.into(),
            max_tick_time: match number::<i64>(file, "max-tick-time", "60000")? {
                ..=0 => None,
                millis => Some(Duration::from_millis(millis.cast_unsigned())),
            },
            max_chained_neighbour_updates: number(file, "max-chained-neighbor-updates", "1000000")?,
            entity_broadcast_range: broadcast_range(number(
                file,
                "entity-broadcast-range-percentage",
                "100",
            )?)
            .into(),
            enforce_whitelist: enforce_whitelist.into(),
            broadcast_console_to_ops,
            rcon,
            broadcast_rcon_to_ops,
            query_port,
            management,
            status_heartbeat_interval: heartbeat.into(),
            op_permission_level: op_permission_level.into(),
            function_permission_level,
            whitelist_enabled: whitelist.eq_ignore_ascii_case("true"),
            max_world_size: parse::<i32>(
                "max-world-size",
                &file.take("max-world-size", "29999984"),
            )?
            .clamp(1, crate::world::border::LIMIT),
            spawn_protection: parse::<i32>(
                "spawn-protection",
                &file.take("spawn-protection", "16"),
            )?
            .max(0)
            .cast_unsigned()
            .into(),
            difficulty,
            session_server: "https://sessionserver.mojang.com".into(),
            world: env("GLOWBERRY_WORLD").map_or_else(|| world.into(), PathBuf::from),
            level_type,
            generator_settings,
            bonus_chest: false,
            seed: parse_seed(&seed),
            generate_structures,
            experimental_end: env_text("GLOWBERRY_EXPERIMENTAL_END")
                .map(|value| boolean("GLOWBERRY_EXPERIMENTAL_END", &value))
                .transpose()?
                .unwrap_or(false),
            #[cfg(test)]
            inline_io: false,
            worldgen_threads: match env_text("GLOWBERRY_WORLDGEN_THREADS") {
                Some(value) => value
                    .parse()
                    .ok()
                    .filter(|t| (1..=64).contains(t))
                    .ok_or("GLOWBERRY_WORLDGEN_THREADS must be 1 to 64")?,
                None => default_threads(),
            },
            game_mode: parse_game_mode(&game_mode),
            force_game_mode: force_game_mode.into(),
            hardcore,
            region_compression: region_compression(
                &file.take("region-file-compression", "deflate"),
            ),
            sync_chunk_writes: flag(file, "sync-chunk-writes", true)?,
            initial_enabled_packs: pack_list(&file.take("initial-enabled-packs", "vanilla")),
            initial_disabled_packs: pack_list(&file.take("initial-disabled-packs", "")),
            tab_stats: env_text("GLOWBERRY_TAB_STATS")
                .map(|value| boolean("GLOWBERRY_TAB_STATS", &value))
                .transpose()?
                .unwrap_or(false),
            properties_path: None,
        })
    }

    fn management(
        file: &mut Properties,
        env_text: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Management>, String> {
        let mut take = |key, default| (key, file.take(key, default));
        let (key, enabled) = take("management-server-enabled", "false");
        let enabled = boolean(key, &enabled)?;
        let (_, host) = take("management-server-host", "localhost");
        let port = take("management-server-port", "0");
        let (_, secret) = take("management-server-secret", "");
        let (_, origins) = take("management-server-allowed-origins", "");
        let tls = take("management-server-tls-enabled", "true");
        let (_, path) = take("management-server-tls-keystore", "");
        let (_, password) = take("management-server-tls-keystore-password", "");
        if !enabled {
            return Ok(None);
        }
        let password = env_text("MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD").unwrap_or(password);
        let management = Management {
            host: host.trim().to_owned(),
            port: parse(port.0, &port.1)?,
            secret: secret.into(),
            origins: origins
                .split(',')
                .map(|origin| origin.trim().to_owned())
                .filter(|origin| !origin.is_empty())
                .collect(),
            tls: boolean(tls.0, &tls.1)?.then(|| Keystore {
                path: path.into(),
                password: password.into(),
            }),
        };
        management.check_secret()?;
        Ok(Some(management))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_property(&self, key: &str, value: &str) -> Result<(), String> {
        let Some(path) = &self.properties_path else {
            return Ok(());
        };
        let mut file = Properties::open(path)?;
        write_property(&mut file.missing, key, value);
        if let Some(entry) = file.entries.get(key) {
            file.original
                .replace_range(entry.lines.clone(), &file.missing);
        } else {
            file.append_missing();
        }
        file.save(path)
    }
}

fn parse<T: std::str::FromStr>(key: &str, value: &str) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    value.trim().parse().map_err(|e| format!("{key}: {e}"))
}

fn number<T: std::str::FromStr>(
    file: &mut Properties,
    key: &str,
    default: &str,
) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    parse(key, &file.take(key, default))
}

fn flag(file: &mut Properties, key: &str, default: bool) -> Result<bool, String> {
    boolean(key, &file.take(key, if default { "true" } else { "false" }))
}

/// Vanilla takes the nearest percentage it allows.
pub fn broadcast_range(percentage: i32) -> u16 {
    percentage.clamp(10, 1000) as u16
}

/// As in vanilla, a scheme it doesn't know is reported and deflate used.
fn region_compression(name: &str) -> Compression {
    Compression::from_name(name.trim()).unwrap_or_else(|| {
        tracing::error!(
            "invalid region-file-compression {name:?}, using deflate: it can be deflate, lz4 or none"
        );
        Compression::Deflate
    })
}

fn pack_list(names: &str) -> Vec<String> {
    let names = names.split(',').map(str::trim);
    names
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn distance_in_chunks(key: &str, value: &str) -> Result<u8, String> {
    value
        .trim()
        .parse()
        .ok()
        .filter(|d| (2..=32).contains(d))
        .ok_or_else(|| format!("{key} must be 2 to 32"))
}

fn boolean(key: &str, value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{key} must be true or false")),
    }
}

/// Keep the original text so adding defaults or changing one setting leaves
/// comments, unknown keys and formatting elsewhere intact.
#[derive(Default)]
struct Properties {
    original: String,
    entries: BTreeMap<String, Entry>,
    missing: String,
}

struct Entry {
    value: String,
    lines: Range<usize>,
}

impl Properties {
    #[cfg(not(target_arch = "wasm32"))]
    fn open(path: &Path) -> Result<Self, String> {
        let original = match fs::read(path) {
            Ok(bytes) => String::from_utf8(bytes).unwrap_or_else(|error| {
                // Modern vanilla tries UTF-8 first, then Latin-1 for older files.
                error.into_bytes().into_iter().map(char::from).collect()
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        let entries =
            Self::parse(&original).map_err(|e| format!("reading {}: {e}", path.display()))?;
        Ok(Self {
            original,
            entries,
            missing: String::new(),
        })
    }

    fn parse(original: &str) -> Result<BTreeMap<String, Entry>, &'static str> {
        let mut entries = BTreeMap::new();
        let mut rest = original;
        'properties: while !rest.is_empty() {
            let start = original.len() - rest.len();
            let mut line = next_line(&mut rest);
            let mut logical = String::new();
            loop {
                // A line containing only a continuation can leave the logical line empty.
                if logical.is_empty() && (line.is_empty() || line.starts_with(['#', '!'])) {
                    continue 'properties;
                }
                if line.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 0 {
                    logical.push_str(line);
                    break;
                }
                logical.push_str(&line[..line.len() - 1]);
                if rest.is_empty() {
                    break;
                }
                line = next_line(&mut rest);
            }
            let mut escaped = false;
            let split = logical
                .char_indices()
                .find_map(|(i, c)| {
                    let separator = !escaped && (space(c) || matches!(c, '=' | ':'));
                    escaped = !escaped && c == '\\';
                    separator.then_some(i)
                })
                .unwrap_or(logical.len());
            let (key, value) = logical.split_at(split);
            let value = value.trim_start_matches(space);
            let value = value
                .strip_prefix(['=', ':'])
                .unwrap_or(value)
                .trim_start_matches(space);
            entries.insert(
                unescape(key)?,
                Entry {
                    value: unescape(value)?,
                    lines: start..original.len() - rest.len(),
                },
            );
        }
        Ok(entries)
    }

    fn take(&mut self, key: &str, default: &str) -> String {
        self.entries.remove(key).map_or_else(
            || {
                write_property(&mut self.missing, key, default);
                default.into()
            },
            |entry| entry.value,
        )
    }

    fn append_missing(&mut self) {
        if self.original.is_empty() {
            self.original.push_str("# Minecraft server properties\n");
        } else {
            if !self.original.ends_with('\n') {
                self.original.push('\n');
            }
            // A blank line also closes a continuation at the end of the file.
            self.original.push('\n');
        }
        self.original.push_str(&self.missing);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save(&self, path: &Path) -> Result<(), String> {
        let write = || -> io::Result<()> {
            // The final target may not exist yet. Each relative link starts
            // in the directory of the link, even across a chain.
            let mut target = path.to_owned();
            for depth in 0..=40 {
                match fs::symlink_metadata(&target) {
                    Ok(meta) if !meta.is_symlink() => break,
                    Ok(_) if depth == 40 => {
                        return Err(io::Error::other("too many symbolic links"));
                    }
                    Ok(_) => {
                        let link = fs::read_link(&target)?;
                        target.pop();
                        target.push(link);
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                    Err(e) => return Err(e),
                }
            }
            crate::files::check_writable(&target)?;
            let mut temp =
                tempfile::NamedTempFile::new_in(target.parent().unwrap_or(Path::new(".")))?;
            temp.write_all(self.original.as_bytes())?;
            if let Ok(metadata) = target.metadata() {
                temp.as_file().set_permissions(metadata.permissions())?;
            }
            temp.as_file().sync_all()?;
            temp.persist(target)?;
            Ok(())
        };
        write().map_err(|e| format!("writing {}: {e}", path.display()))
    }
}

fn write_property(text: &mut String, key: &str, value: &str) {
    write!(text, "{key}=").unwrap();
    for (at, c) in value.char_indices() {
        match c {
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            ':' | '\\' => text.extend(['\\', c]),
            // Spaces before a value are dropped on reading.
            ' ' if at == 0 => text.push_str("\\ "),
            _ => text.push(c),
        }
    }
    text.push('\n');
}

fn next_line<'a>(rest: &mut &'a str) -> &'a str {
    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
    let (line, ending) = rest.split_at(end);
    *rest = ending
        .strip_prefix("\r\n")
        .or_else(|| ending.strip_prefix(['\r', '\n']))
        .unwrap_or(ending);
    line.trim_start_matches(space)
}

fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\x0c')
}

fn unescape(text: &str) -> Result<String, &'static str> {
    if !text.contains('\\') {
        return Ok(text.into());
    }
    let mut units = Vec::new();
    let mut chars = text.encode_utf16();
    while let Some(unit) = chars.next() {
        let unit = if unit == u16::from(b'\\') {
            match chars.next() {
                Some(0x75) => {
                    let mut codepoint = 0;
                    for _ in 0..4 {
                        let hex = chars
                            .next()
                            .and_then(|unit| char::from_u32(u32::from(unit)))
                            .and_then(|c| c.to_digit(16))
                            .ok_or("invalid Unicode escape")?;
                        codepoint = (codepoint << 4) | hex as u16;
                    }
                    codepoint
                }
                Some(0x74) => u16::from(b'\t'),
                Some(0x6e) => u16::from(b'\n'),
                Some(0x72) => u16::from(b'\r'),
                Some(0x66) => u16::from(b'\x0c'),
                Some(escaped) => escaped,
                None => break,
            }
        } else {
            unit
        };
        units.push(unit);
    }
    Ok(String::from_utf16_lossy(&units))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path =
                env::temp_dir().join(format!("glowberry-properties-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn worldgen_defaults_respect_available_cores() {
        assert_eq!(
            [1, 2, 3, 5, 6, 7, 8, 32].map(worldgen_workers),
            [1, 2, 2, 2, 3, 3, 4, 4]
        );
    }

    #[test]
    fn border_limits_match_vanilla() {
        let Some(dir) = std::env::var_os("GLOWBERRY_BORDER_TRACE") else {
            return;
        };
        let trace = fs::read_to_string(Path::new(&dir).join("vanilla.tsv")).unwrap();
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        for row in trace.lines().filter_map(|l| l.strip_prefix("limit\t")) {
            let mut fields = row.split('\t');
            let input = fields.next().unwrap();
            let limit = fields.next().unwrap().parse::<i32>().unwrap();
            fs::write(&path, format!("max-world-size={input}\n")).unwrap();
            assert_eq!(
                Config::load_at(&path, false, |_| None)
                    .unwrap()
                    .max_world_size,
                limit
            );
        }
    }

    #[test]
    fn first_start_writes_supported_vanilla_defaults() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        let config = Config::load_at(&path, true, |_| None).unwrap();
        assert_eq!(config.bind, "0.0.0.0:25565".parse().unwrap());
        assert_eq!(config.motd.get(), "A Minecraft Server");
        assert_eq!(config.contact, None);
        assert_eq!(config.max_players.get(), 20);
        assert_eq!(config.view_distance.get(), 10);
        assert_eq!(config.simulation_distance.get(), 10);
        assert_eq!(config.compression_threshold, Some(256));
        assert!(config.online_mode);
        assert!(config.whitelist_enabled);
        assert_eq!(config.max_world_size, 29_999_984);
        assert_eq!(config.spawn_protection.get(), 16);
        assert_eq!(config.difficulty, Difficulty::Easy);
        assert_eq!(config.world, Path::new("world"));
        assert_eq!(config.level_type, LevelType::Normal);
        assert_eq!(config.seed, None);
        assert!(config.generate_structures);
        assert_eq!(config.game_mode, GameMode::Survival);

        let original = fs::read_to_string(&path).unwrap();
        assert!(original.contains("server-ip=\n"));
        assert!(original.contains("level-type=minecraft\\:normal\n"));
        Config::load_at(&path, true, |_| None).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn values_are_trimmed_limited_and_refused_by_name() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        let load = |text: &str| {
            fs::write(&path, text).unwrap();
            Config::load_at(&path, false, |_| None)
        };
        let config = load("").unwrap();
        assert!(config.status_replies.get() && config.legacy_status && config.log_ips);
        assert!(config.sync_chunk_writes && !config.prevent_proxy_connections);
        assert_eq!(config.max_tick_time, Some(Duration::from_secs(60)));
        assert_eq!(config.pause_when_empty_seconds.get(), 60);
        assert_eq!(config.player_idle_timeout.get(), 0);
        assert_eq!(config.max_chained_neighbour_updates, 1_000_000);
        assert_eq!(config.entity_broadcast_range.get(), 100);
        assert_eq!(config.region_compression, Compression::Deflate);

        let config = load(concat!(
            "max-tick-time= -1 \n",
            "pause-when-empty-seconds=-5\n",
            "entity-broadcast-range-percentage=5\n",
            "region-file-compression=lz4 \n",
            "initial-enabled-packs=vanilla, file/a ,,\n",
        ))
        .unwrap();
        assert_eq!(config.max_tick_time, None);
        assert_eq!(config.pause_when_empty_seconds.get(), -5);
        assert_eq!(config.entity_broadcast_range.get(), 10);
        assert_eq!(config.region_compression, Compression::Lz4);
        assert_eq!(config.initial_enabled_packs, ["vanilla", "file/a"]);
        let odd = load("region-file-compression=zstd\n").unwrap();
        assert_eq!(odd.region_compression, Compression::Deflate);

        for key in [
            "enable-status",
            "rate-limit",
            "player-idle-timeout",
            "max-tick-time",
            "entity-broadcast-range-percentage",
        ] {
            let error = load(&format!("{key}=nonsense\n")).err().unwrap();
            assert!(error.contains(key), "{error}");
        }
    }

    #[test]
    fn management_makes_its_own_secret_and_refuses_a_weak_one() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        fs::write(&path, "management-server-enabled=true\n").unwrap();
        let first = Config::load_at(&path, true, |_| None).unwrap();
        let first = first.management.unwrap().secret;
        let again = Config::load_at(&path, true, |_| None).unwrap();
        assert!(!first.is_blank() && first == again.management.unwrap().secret);
        assert!(!format!("{first:?}").contains(&first.0));

        fs::write(
            &path,
            "management-server-enabled=true\nmanagement-server-secret=hunter22\n",
        )
        .unwrap();
        let error = Config::load_at(&path, false, |_| None).err().unwrap();
        assert!(error.contains("management-server-secret") && !error.contains("hunter22"));
    }

    #[test]
    fn saved_values_read_back_whatever_they_hold() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        let config = Config::load_at(&path, true, |_| None).unwrap();
        for motd in [
            "  two spaces",
            "a\\b: c=d #e",
            "line\nmotd=other\r\n\t!",
            "\\",
        ] {
            config.save_property("motd", motd).unwrap();
            let saved = Config::load_at(&path, false, |_| None).unwrap();
            assert_eq!(saved.motd.get(), motd);
        }
    }

    #[test]
    fn missing_properties_target_is_created_through_relative_links() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        let settings = dir.0.join("settings");
        fs::create_dir(&settings).unwrap();
        let link = settings.join("active");
        symlink("settings/active", &path).unwrap();
        symlink("new.properties", &link).unwrap();
        Config::load_at(&path, true, |_| None).unwrap();
        assert!(settings.join("new.properties").is_file());
        assert!(path.is_symlink() && link.is_symlink());
        let properties = Properties::open(&path).unwrap();
        fs::remove_file(&link).unwrap();
        symlink("../server.properties", &link).unwrap();
        assert!(properties.save(&path).is_err());
        assert!(path.is_symlink() && link.is_symlink());
    }

    #[test]
    fn rewrite_preserves_symlinks_modes_unknown_properties_and_comments() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        let target = dir.0.join("managed.properties");
        let original = concat!(
            "! Keep this comment\r\n",
            "motd: Old message\r\n",
            "m\\u006ftd = \\ leading\\n\\uD83C\\uDF52\\\r\n",
            "  berries\r\n",
            "unknown\\:option old value\r\n",
            "unknown\\:option = new value\r\n",
            "difficulty=normal\n",
            "tail=\\\r",
        );
        fs::write(&target, original).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        let previous = fs::File::open(&target).unwrap();
        symlink("managed.properties", &path).unwrap();
        let config = Config::load_at(&path, true, |_| None).unwrap();
        assert_eq!(config.motd.get(), " leading\n🍒berries");
        assert_eq!(config.difficulty, Difficulty::Normal);
        assert!(fs::read_to_string(&path).unwrap().starts_with(original));

        config.save_property("difficulty", "hard").unwrap();
        config.save_property("white-list", "false").unwrap();
        assert_eq!(
            fs::read_link(&path).unwrap(),
            Path::new("managed.properties")
        );
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(std::io::read_to_string(previous).unwrap(), original);
        let rewritten = fs::read_to_string(&target).unwrap();
        assert!(rewritten.starts_with(&original.replace("difficulty=normal", "difficulty=hard")));
        let entries = Properties::parse(&rewritten).unwrap();
        assert_eq!(entries["unknown:option"].value, "new value");
        assert_eq!(entries["tail"].value, "");
        assert_eq!(entries["white-list"].value, "false");
        assert_eq!(
            Config::load_at(&path, true, |_| None).unwrap().difficulty,
            Difficulty::Hard,
        );
    }

    #[test]
    fn defaults_are_used_when_the_file_cannot_be_created() {
        let dir = TestDir::new();
        let path = dir.0.join("missing").join(FILE);
        let config = Config::load_at(&path, true, |_| None).unwrap();
        assert_eq!(config.difficulty, Difficulty::Easy);
        assert!(config.save_property("difficulty", "hard").is_err());
    }

    #[test]
    fn empty_continuations_skip_blank_lines_and_comments() {
        let entries = Properties::parse(concat!(
            "\\\n",
            "  # ignored \\uXXXX\\\n",
            "first=yes\n",
            "\\\r\n",
            "  ! ignored\r\n",
            "\\\n",
            " \t\n",
            "second=\\\n",
            "  # kept\n",
        ))
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries["first"].value, "yes");
        assert_eq!(entries["second"].value, "# kept");
    }

    #[test]
    fn environment_overrides_file_without_changing_it() {
        let dir = TestDir::new();
        let path = dir.0.join(FILE);
        let original = concat!(
            "server-ip=127.0.0.1\n",
            "server-port=25570\n",
            "motd=From the file\n",
            "status-contact-details=Some details\n",
            "online-mode=true\n",
            "level-type=minecraft\\:flat\n",
            "level-seed=42\n",
            "simulation-distance=7\n",
            "network-compression-threshold=-1\n",
            "connection-burst=40\n",
        );
        fs::write(&path, original).unwrap();
        let config = Config::load_at(&path, true, |key| {
            match key {
                "GLOWBERRY_BIND" => Some("127.0.0.1:25599"),
                "GLOWBERRY_MOTD" => Some("From the environment"),
                "GLOWBERRY_CONTACT" => Some(""),
                "GLOWBERRY_ONLINE_MODE" => Some("false"),
                "GLOWBERRY_SEED" => Some(""),
                "GLOWBERRY_WHITELIST" => Some("false"),
                "GLOWBERRY_FORCE_GAMEMODE" | "GLOWBERRY_HARDCORE" => Some("true"),
                "GLOWBERRY_CONNECTION_BURST" => Some("0"),
                "GLOWBERRY_WORLDGEN_THREADS" => Some("1"),
                _ => None,
            }
            .map(OsString::from)
        })
        .unwrap();
        assert_eq!(config.bind, "127.0.0.1:25599".parse().unwrap());
        assert_eq!(config.motd.get(), "From the environment");
        assert_eq!(config.contact, None);
        assert!(!config.online_mode);
        assert!(!config.whitelist_enabled);
        assert_eq!(config.seed, None);
        assert_eq!(config.level_type, LevelType::Flat);
        assert_eq!(config.simulation_distance.get(), 7);
        assert_eq!(config.compression_threshold, None);
        assert!(config.hardcore && config.force_game_mode.get());
        assert_eq!(config.connection_burst, 0);
        assert_eq!(config.worldgen_threads, 1);

        let saved = Config::load_at(&path, true, |_| None).unwrap();
        assert_eq!(saved.bind, "127.0.0.1:25570".parse().unwrap());
        assert_eq!(saved.seed, Some(42));
        assert!(!saved.hardcore && !saved.force_game_mode.get());
        assert_eq!(saved.connection_burst, 40);
        assert_eq!(saved.worldgen_threads, default_worldgen_threads());
        assert!(saved.online_mode);
        assert!(saved.whitelist_enabled);
        assert!(fs::read_to_string(&path).unwrap().starts_with(original));
    }

    #[test]
    fn operator_level_keeps_zero_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let config = Config::load_at(&path, true, |_| None).unwrap();
        assert_eq!(config.op_permission_level.get(), 4);
        // Recorded from vanilla, which takes the nearest level.
        for (saved, level) in [("0", 0), ("-1", 0), ("1", 1), ("5", 4), ("invalid", 4)] {
            config.save_property("op-permission-level", saved).unwrap();
            let config = Config::load_at(&path, true, |_| None).unwrap();
            assert_eq!(config.op_permission_level.get(), level, "{saved}");
        }
    }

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
        for (name, level_type) in [
            ("normal", LevelType::Normal),
            ("Minecraft:Flat", LevelType::Flat),
            ("large_biomes", LevelType::LargeBiomes),
            // Vanilla's older names for the types are gone.
            ("largebiomes", LevelType::Normal),
            ("default", LevelType::Normal),
            ("other:flat", LevelType::Normal),
            ("", LevelType::Normal),
        ] {
            assert_eq!(LevelType::parse("level-type", name), level_type, "{name:?}");
        }
    }
}
