//! Server settings. Defaults match vanilla's `server.properties` where vanilla
//! has an equivalent; environment variables override them for now.

use std::{env, net::SocketAddr, path::PathBuf};

pub struct Config {
    pub bind: SocketAddr,
    pub motd: String,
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
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 25565)),
            motd: "A PatinaMC server".into(),
            max_players: 20,
            view_distance: 10,
            simulation_distance: 10,
            compression_threshold: patinamc_protocol::frame::DEFAULT_COMPRESSION_THRESHOLD,
            online_mode: true,
            session_server: "https://sessionserver.mojang.com".into(),
            world: "world".into(),
        }
    }
}

impl Config {
    /// Defaults, with `PATINAMC_BIND`, `PATINAMC_MOTD`, `PATINAMC_VIEW_DISTANCE`,
    /// `PATINAMC_ONLINE_MODE` and `PATINAMC_WORLD` applied.
    pub fn from_env() -> Result<Self, String> {
        let mut config = Self::default();
        if let Ok(bind) = env::var("PATINAMC_BIND") {
            config.bind = bind.parse().map_err(|e| format!("PATINAMC_BIND: {e}"))?;
        }
        if let Ok(motd) = env::var("PATINAMC_MOTD") {
            config.motd = motd;
        }
        if let Ok(distance) = env::var("PATINAMC_VIEW_DISTANCE") {
            config.view_distance = distance
                .parse()
                .ok()
                .filter(|d| (2..=32).contains(d))
                .ok_or("PATINAMC_VIEW_DISTANCE must be 2 to 32")?;
        }
        if let Ok(online) = env::var("PATINAMC_ONLINE_MODE") {
            config.online_mode = online
                .parse()
                .map_err(|_| "PATINAMC_ONLINE_MODE must be true or false")?;
        }
        if let Some(world) = env::var_os("PATINAMC_WORLD") {
            config.world = world.into();
        }
        Ok(config)
    }
}
