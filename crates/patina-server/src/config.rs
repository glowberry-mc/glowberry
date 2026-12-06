//! Server settings. Defaults match vanilla's `server.properties` where vanilla
//! has an equivalent; environment variables override them for now.

use std::{env, net::SocketAddr};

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
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 25565)),
            motd: "A Patina server".into(),
            max_players: 20,
            view_distance: 10,
            simulation_distance: 10,
            compression_threshold: patina_protocol::frame::DEFAULT_COMPRESSION_THRESHOLD,
        }
    }
}

impl Config {
    /// Defaults, with `PATINA_BIND`, `PATINA_MOTD` and `PATINA_VIEW_DISTANCE` applied.
    pub fn from_env() -> Result<Self, String> {
        let mut config = Self::default();
        if let Ok(bind) = env::var("PATINA_BIND") {
            config.bind = bind.parse().map_err(|e| format!("PATINA_BIND: {e}"))?;
        }
        if let Ok(motd) = env::var("PATINA_MOTD") {
            config.motd = motd;
        }
        if let Ok(distance) = env::var("PATINA_VIEW_DISTANCE") {
            config.view_distance = distance
                .parse()
                .ok()
                .filter(|d| (2..=32).contains(d))
                .ok_or("PATINA_VIEW_DISTANCE must be 2 to 32")?;
        }
        Ok(config)
    }
}
