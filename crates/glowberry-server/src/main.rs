//! Glowberry: a Minecraft Java Edition server.

mod admin;
mod auth;
mod block;
mod block_entity;
mod config;
mod container;
mod content;
mod crafting;
mod effects;
mod enchantments;
mod entity;
mod experience;
mod game;
mod inventory;
mod loot;
mod memory;
mod net;
mod packs;
mod player_data;
mod recipe_book;
mod rng;
mod vitals;
mod world;

use std::{
    process::ExitCode,
    sync::{Arc, RwLock, atomic::AtomicUsize},
};

use config::Config;
use tokio::sync::Notify;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

/// State the network tasks and the game thread both read.
pub struct Shared {
    pub config: Config,
    /// Players in the play phase, for the server list.
    pub online: AtomicUsize,
    /// Identifies this server run to clients.
    pub session_id: Uuid,
    /// Operators, whitelist and ban lists shared with the login path.
    pub admin: RwLock<admin::AdminLists>,
    /// Notified by `/stop` to bring down the network listener and save.
    pub shutdown: Notify,
}

fn main() -> ExitCode {
    memory::configure_allocator();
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
    if config.experimental_end {
        world::enable_experimental_end();
        warn!(
            "Experimental End enabled until terrain generation lands. Saved void chunks will stay void."
        );
    }
    if let Err(message) = content::open() {
        error!("{message}");
        return ExitCode::FAILURE;
    }
    // `glowberry bake` only makes sure the images are there, for container
    // builds and benchmarks that shouldn't count a bake.
    if std::env::args().nth(1).as_deref() == Some("bake") {
        return ExitCode::SUCCESS;
    }
    if std::env::args().nth(1).as_deref() == Some("pregen") {
        return match world::pregen::run(&config, std::env::args().skip(2)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                error!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    if !config.online_mode {
        warn!("Online mode is off: players are not authenticated and anyone can join as anyone");
    }
    let whitelist_enabled = std::env::var("GLOWBERRY_WHITELIST")
        .ok()
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let shared = Arc::new(Shared {
        config,
        online: AtomicUsize::new(0),
        session_id: Uuid::new_v4(),
        admin: RwLock::new(admin::AdminLists::load(".", whitelist_enabled)),
        shutdown: Notify::new(),
    });

    // Opened before anything else so a world Glowberry can't use stops startup.
    let world = match world::World::open(&shared.config) {
        Ok(world) => world,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    // Building the terrain generator and finding spawn leave megabytes of
    // freed heap that chunks, allocated on other threads, never reuse.
    memory::trim();

    let (events, receiver) = std::sync::mpsc::channel();
    let game_shared = shared.clone();
    let game = std::thread::Builder::new()
        .name("game".into())
        .spawn(move || game::run(game_shared, receiver, world))
        .expect("spawning the game thread");

    // Networking is light next to the game thread; a couple of workers is plenty.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("building the Tokio runtime");
    let shutdown_shared = shared.clone();
    let result = runtime.block_on(async {
        tokio::select! {
            result = net::serve(shared, events) => result,
            () = shutdown_signal() => {
                info!("stopping the server");
                Ok(())
            }
            () = shutdown_shared.shutdown.notified() => {
                info!("stopping the server");
                Ok(())
            }
        }
    });
    // Dropping the runtime drops every connection and with them the last
    // event senders, which tells the game thread to save and stop.
    drop(runtime);
    if game.join().is_err() {
        error!("the game thread panicked");
        return ExitCode::FAILURE;
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Ctrl-C, or SIGTERM from a service manager.
async fn shutdown_signal() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("installing the SIGTERM handler");
    tokio::select! {
        result = tokio::signal::ctrl_c() => result.expect("installing the Ctrl-C handler"),
        _ = terminate.recv() => {}
    }
}

/// Resident set size, from `/proc/self/statm`. Linux only.
pub fn rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}
