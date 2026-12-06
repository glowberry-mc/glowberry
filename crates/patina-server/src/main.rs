//! Patina: a Minecraft Java Edition server.

mod config;
mod game;
mod net;
mod world;

use std::{
    process::ExitCode,
    sync::{Arc, atomic::AtomicUsize},
};

use config::Config;
use tracing::error;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

/// State the network tasks and the game thread both read.
pub struct Shared {
    pub config: Config,
    /// Players in the play phase, for the server list.
    pub online: AtomicUsize,
    /// Identifies this server run to clients.
    pub session_id: Uuid,
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let config = match Config::from_env() {
        Ok(config) => config,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let shared = Arc::new(Shared {
        config,
        online: AtomicUsize::new(0),
        session_id: Uuid::new_v4(),
    });

    let (events, receiver) = std::sync::mpsc::channel();
    let game_shared = shared.clone();
    std::thread::Builder::new()
        .name("game".into())
        .spawn(move || game::run(game_shared, receiver))
        .expect("spawning the game thread");

    // Networking is light next to the game thread; a couple of workers is plenty.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("building the Tokio runtime");
    match runtime.block_on(net::serve(shared, events)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Resident set size, from `/proc/self/statm`. Linux only.
pub fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}
