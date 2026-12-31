//! Glowberry: a Minecraft Java Edition server.

mod admin;
mod advancements;
#[cfg(not(target_arch = "wasm32"))]
mod auth;
mod block;
mod block_entity;
mod books;
#[cfg(test)]
mod checks;
#[cfg(not(target_arch = "wasm32"))]
mod compiled_mods;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod config;
mod container;
#[cfg(not(target_arch = "wasm32"))]
mod content;
mod crafting;
mod dyes;
mod effects;
mod enchantments;
mod entity;
mod experience;
#[cfg(not(target_arch = "wasm32"))]
mod files;
mod game;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod test_log;
#[cfg(any(test, feature = "embedded"))]
pub use game::embedded;
#[cfg(feature = "block-updates")]
pub use glowberry_block_updates as block_updates;
#[cfg(not(target_arch = "wasm32"))]
mod guest_launcher;
mod host;
mod inventory;
mod loot;
#[cfg(not(target_arch = "wasm32"))]
mod memory;
#[cfg_attr(target_arch = "wasm32", path = "net/local.rs")]
mod net;
mod notices;
// Only the list of enabled packs is needed without the disk loader.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod packs;
mod player_data;
mod potion;
mod recipe_book;
#[cfg(not(target_arch = "wasm32"))]
mod remote;
mod rng;
mod vitals;
#[cfg(not(target_arch = "wasm32"))]
mod watchdog;
mod world;

use std::{
    net::IpAddr,
    sync::{RwLock, atomic::AtomicUsize},
};
#[cfg(not(target_arch = "wasm32"))]
use std::{process::ExitCode, sync::Arc};

use config::Config;
#[cfg(feature = "plugins")]
static PLUGIN_COMPILER_STOCK: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
use tokio::sync::Notify;
#[cfg(not(target_arch = "wasm32"))]
use tracing::{error, info, warn};
#[cfg(not(target_arch = "wasm32"))]
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
pub use memory::set_trim_hook;

/// State the network tasks and the game thread both read.
pub(crate) struct Shared {
    pub config: Config,
    /// Players in the play phase, for the server list.
    pub online: AtomicUsize,
    /// Those players, for the names a server list shows.
    #[cfg(not(target_arch = "wasm32"))]
    pub listed: RwLock<Vec<net::Listed>>,
    /// The icon a server list shows, as a `data:` address.
    #[cfg(not(target_arch = "wasm32"))]
    pub icon: Option<Box<str>>,
    /// Identifies this server run to clients.
    #[cfg(not(target_arch = "wasm32"))]
    pub session_id: Uuid,
    /// Operators, whitelist and ban lists shared with the login path.
    pub admin: RwLock<admin::AdminLists>,
    /// Notified by `/stop` to bring down the network listener and save.
    pub shutdown: Notify,
}

impl Shared {
    /// Whether a player may join: bans, the whitelist, IP bans, then room for
    /// one more beside `online`. The login asks before configuration and the
    /// game asks again before the player joins. A refusal is a JSON text
    /// component.
    pub fn admit(&self, uuid: Uuid, ip: IpAddr, online: usize) -> Result<(), String> {
        let mut admin = self.admin.write().expect("admin lock poisoned");
        admin.check_login(uuid, ip)?;
        if online >= self.config.max_players.get() && !admin.bypasses_player_limit(uuid) {
            let reason = serde_json::json!({ "translate": "multiplayer.disconnect.server_full" });
            return Err(reason.to_string());
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use compiled_mods::LinkedBuild;

#[cfg(not(target_arch = "wasm32"))]
pub fn launch(mods: &[&glowberry_mod_api::Mod], linked: Option<LinkedBuild>) -> ExitCode {
    memory::configure_allocator();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let eula = match content::require_eula() {
        Ok(eula) => eula,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    let pregen_bench = command.as_deref().is_some_and(|arg| arg == "pregen-bench");
    let bench = command
        .as_deref()
        .is_some_and(|arg| arg == "worldgen-bench");
    if pregen_bench || bench {
        // Benchmark the stock binary without consulting local server
        // properties, compiled mods or the operator's world.
        if linked.is_some() || !mods.is_empty() {
            error!("run generation benchmarks with the stock server");
            return ExitCode::FAILURE;
        }
        if let Err(message) = content::open(eula, None, None, None) {
            error!("{message}");
            return ExitCode::FAILURE;
        }
        let config = Config::default();
        let args = std::env::args().skip(2);
        let result = if pregen_bench {
            world::pregen::run_bench(&config, args)
        } else {
            world::bench::run(&config, args)
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                error!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    let build = command.as_deref().is_some_and(|arg| arg == "build");
    match compiled_mods::select(eula, linked.as_ref(), build) {
        Ok(false) => return ExitCode::SUCCESS,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
        Ok(true) => {}
    }
    #[cfg(feature = "plugins")]
    if let Some(linked) = &linked {
        let _ = PLUGIN_COMPILER_STOCK.set(linked.stock);
    }
    if command.as_deref().is_some_and(|arg| arg == "bake") {
        return match content::bake(eula, args, linked.as_ref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                error!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    let pregen = command.as_deref().is_some_and(|arg| arg == "pregen");
    let mut config = match Config::load(!pregen) {
        Ok(config) => config,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    config.bonus_chest = std::env::args_os().any(|arg| arg == "--bonusChest");
    if pregen {
        return match world::pregen::run(&config, std::env::args().skip(2), |resources| {
            content::open(eula, None, linked.as_ref(), resources)
        }) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                error!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    let mut registrations = match compiled_mods::Registrations::load(mods) {
        Ok(registrations) => registrations,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    if !config.online_mode {
        warn!("Online mode is off: players are not authenticated and anyone can join as anyone");
    }
    if config.online_mode {
        config.certificate_keys =
            auth::certificate_keys("https://api.minecraftservices.com/publickeys")
                .unwrap_or_default();
        if config.certificate_keys.is_empty() {
            tracing::warn!("No player certificate keys available, secure chat is disabled");
        }
    }
    let (events, receiver) = std::sync::mpsc::channel();
    // Before the world opens, since a mistake in the settings ends here.
    let (services, remote) = match remote::Services::new(&config, &events) {
        Ok(services) => services.unzip(),
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let mut admin = match admin::AdminLists::load(".", config.whitelist_enabled) {
        Ok(admin) => admin,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(services) = &services {
        admin.notices = services.notices.clone();
    }
    let offers = match net::Offers::load(&config, std::path::Path::new(net::CONDUCT_DIR)) {
        Ok(offers) => offers,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let launch_plan = match guest_launcher::resolve(&config.world) {
        Ok(plan) => plan,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };

    // Networking is light next to the game thread; a couple of workers is plenty.
    let network = || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("building the Tokio runtime")
    };
    // Only management accepts clients while the world loads. On any early
    // return dropping the runtime closes its listener and client tasks.
    let early_runtime = config.management.as_ref().map(|settings| {
        let runtime = network();
        let services = services.as_ref().expect("management enabled");
        runtime.block_on(services.start_management(settings));
        runtime
    });

    // Refuse an unusable world before initialising a guest or accepting logins.
    // Linked mods can supply resources without a pack listing. Send the full
    // registry whenever one is linked so clients see any replacements.
    let custom_transformers = linked.is_some();
    let mut world = match world::World::open_with_content(
        &config,
        entity::mob::MobRegistry::vanilla(),
        std::path::Path::new(packs::MODS_DIR),
        |resources| content::open(eula, None, linked.as_ref(), resources),
    ) {
        Ok(world) => world,
        Err(message) => {
            error!("{message}");
            return ExitCode::FAILURE;
        }
    };
    registrations
        .install_events(Arc::get_mut(&mut world.block_rules).expect("rules are not yet shared"));
    // Only a new world needed them, and they can be long.
    config.generator_settings = String::new();
    config.initial_enabled_packs = Vec::new();
    config.initial_disabled_packs = Vec::new();
    let shared = Arc::new(Shared {
        icon: net::icon(&config.world),
        config,
        online: AtomicUsize::new(0),
        listed: RwLock::default(),
        session_id: Uuid::new_v4(),
        admin: RwLock::new(admin),
        shutdown: Notify::new(),
    });

    // Building the terrain generator and finding spawn leave megabytes of
    // freed heap that chunks, allocated on other threads, never reuse.
    memory::trim();

    let bell = Arc::new(events.clone());
    let features = packs::Features {
        carts: world.cart_speed_limit().is_some(),
        trades: world.has_feature(packs::TRADES),
        wires: world.has_feature(packs::WIRES),
    };
    let game_shared = shared.clone();
    let weak_bell = Arc::downgrade(&bell);
    let guest_payloads = matches!(launch_plan, guest_launcher::LaunchPlan::Tier1 { .. });
    // A guest owns thread-local state. Wait for that thread to finish
    // initialisation before accepting connections to a modded server.
    let (started, ready) = std::sync::mpsc::sync_channel(1);
    let failure = world.homes().failure.clone();
    let mut failed = failure.subscribe();
    if *failed.borrow() {
        return ExitCode::FAILURE;
    }
    let game_failure = failure.clone();
    let cache = admin::cache::Cache::load(std::path::Path::new("."), shared.config.online_mode);
    let game = std::thread::Builder::new()
        .name("game".into())
        .spawn(move || {
            game::run(
                game_shared,
                game::Inbox {
                    cache,
                    events: receiver,
                    remote,
                    bell: weak_bell,
                },
                world,
                registrations,
                launch_plan,
                started,
                game_failure,
            )
        })
        .expect("spawning the game thread");

    if ready.recv().is_err() {
        if game.join().is_ok() {
            error!("game thread failed to start");
        }
        return ExitCode::FAILURE;
    }

    let runtime = early_runtime.unwrap_or_else(network);
    let shutdown_shared = shared.clone();
    let result = runtime.block_on(async {
        if let Some(services) = &services {
            services.start(&shared).await;
        }
        let result = tokio::select! {
            result = net::serve(shared, events, offers, guest_payloads, features, custom_transformers, failure.subscribe()) => result,
            _ = failed.changed() => {
                drop(failed);
                // The listener is gone. Give the remaining connections one
                // shared deadline to send their disconnects before teardown.
                let _ = tokio::time::timeout(net::DISCONNECT_TIMEOUT, failure.closed()).await;
                Ok(())
            }
            () = shutdown_signal() => {
                info!("stopping the server");
                Ok(())
            }
            () = shutdown_shared.shutdown.notified() => {
                info!("stopping the server");
                Ok(())
            }
        };
        if let Some(services) = services {
            services.stop().await;
        }
        result
    });
    // Dropping the runtime drops every connection and with them the last
    // event senders, which tells the game thread to save and stop.
    drop(runtime);
    drop(bell);
    if game.join().is_err() || *failure.borrow() {
        // The panic hook already reported the cause and location.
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

#[cfg(not(target_arch = "wasm32"))]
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
#[cfg(target_os = "linux")]
pub(crate) fn rss_bytes() -> Option<u64> {
    #[cfg(any(test, feature = "embedded"))]
    if host::embedded() {
        return None;
    }
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn rss_bytes() -> Option<u64> {
    None
}
