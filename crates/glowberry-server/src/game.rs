//! The game thread. It owns the world and every player, runs the 20 TPS tick,
//! and handles packets between ticks, as vanilla's main thread does.

use std::{
    cell::LazyCell,
    collections::{HashMap, VecDeque},
    net::IpAddr,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, SystemTime},
};

use bytes::Bytes;
use glowberry_anvil::PlayerData;
use glowberry_data::WORLD_VERSION;
use glowberry_data::{Aabb, BlockState, StaticRegistry, SyncedRegistry, property::Direction};
use glowberry_protocol::{
    Clientbound, Text, encode,
    item::ItemStack,
    packets::{
        block::{
            BlockChangedAck, BlockEvent, BlockPos, BlockUpdate, Hand, PickItemFromBlock,
            PlayerAction, PlayerActionKind, SectionBlocksUpdate, UseItemOn,
        },
        config::ClientInformation,
        inventory::{SetHeldSlot, UpdateRecipes},
        login::ProfileProperty,
        play::{self, EntityData, GameMode, PlayerListEntry},
    },
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::{
    Shared,
    block::{self, Actor, BlockWorld, Changes, Effect, Rules, UseResult, flags},
    block_entity::BlockEntityData,
    container::{ContainerKind, OpenContainer, StationKind, WorkstationUse},
    entity::{Entities, mob::vanilla::mounts::Menu as MountMenu},
    experience::Experience,
    host::Instant,
    inventory::{self, Inventory},
    net::{InboundPermit, Outbound},
    notices::{self, Notices},
    player_data,
    recipe_book::RecipeBook,
    rng::Rng,
    vitals::Vitals,
    world::{
        Dimension, FastSet, View, World,
        chunk::{ChunkPacket, ChunkPos},
        vibrations::Cause,
    },
};

/// The blocks of the game's current dimension, for one change to them and all
/// that comes of it. Blocks near it may ask about the entities around them.
macro_rules! blocks {
    ($game:expr) => {
        crate::block::BlockWorld::new(&mut $game.world, &$game.rules, &mut $game.changes)
            .with_entities(crate::game::Present {
                entities: &$game.entities,
                players: &$game.players,
            })
    };
}

mod advancements;
pub(crate) mod adventure;
mod attributes;
mod beacons;
pub(crate) use beacons::beacon_grants;
mod boats;
mod bows;
mod brush;
mod bubbles;
mod buckets;
mod carts;
mod catalysts;
mod cauldrons;
mod chat;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod client;
mod combat;
pub(crate) use combat::can_block;
mod command_blocks;
#[path = "commands/mod.rs"]
mod commands;
mod filter;
pub(crate) mod scoreboard;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use commands::management;
pub(crate) use commands::{json_to_nbt, normalise_id, tidy_text};
mod cooldowns;
mod crystals;
mod cushions;
mod death_protection;
mod dimensions;
mod dragon_fight;
mod edits;
pub(crate) mod effects;
#[cfg(any(test, feature = "embedded"))]
pub mod embedded;
mod enchantment_effects;
mod entity_chunks;
mod explosion;
mod eyes;
mod falling_blocks;
#[cfg(test)]
mod farm_tests;
#[cfg(test)]
mod fire_tests;
mod fireballs;
mod fishing;
mod fixtures;
mod food;
mod footsteps;
mod frames;
mod furnaces;
mod maps;
mod paintings;
// The ABI callbacks have no native loader on WASI.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod guest;
mod hoppers;
mod items;
pub(super) mod leads;
mod lightning;
pub(crate) mod mobs;
pub(crate) use mobs::Guide;
mod movement;
mod ominous;
mod orbs;
mod pace;
#[cfg(not(target_arch = "wasm32"))]
mod pause;
mod pearls;
mod peer_motion;
#[cfg(feature = "plugins")]
mod plugins;
mod portals;
mod potions;
mod projectiles;
pub(crate) use projectiles::HitSource;
mod props;
mod push;
mod raids;
mod random_ticks;
pub(crate) mod ray;
mod recipes;
mod redstone;
#[cfg(test)]
pub(crate) use redstone::tests::wires as wire_replay;
mod reload;
pub(crate) use redstone::Present;
mod respawn;
mod riding;
mod shriekers;
mod sleep;
mod spawners;
pub(crate) use spawners::{
    complete as complete_spawner, edit_spawner, narrow_settings, placed_spawner, read_delay,
    save_spawner, spawner_defaults,
};
mod spawning;
mod spectator;
mod springs;
mod stands;
mod statistics;
mod stats;
mod storage;
mod structure_blocks;
pub(crate) mod survival;
pub(crate) mod tables;
mod tag_queries;
mod teleport;
mod tnt;
mod trials;
mod utility;
mod vaults;
mod vehicle_storage;
mod villagers;
mod writing;

pub(crate) use spawning::{ANIMAL_MIN_LIGHT, animal_light_allows};
pub(crate) use writing::can_treat_sign;

const WORLD_BORDER: f64 = crate::world::border::LIMIT as f64;

pub type ConnId = u64;

pub enum Event {
    #[cfg(not(target_arch = "wasm32"))]
    Reconfigure {
        conn: ConnId,
    },
    #[cfg(not(target_arch = "wasm32"))]
    ConfigurationFailed {
        uuid: Uuid,
        visit: Box<client::Visit>,
    },
    Join(Joining),
    Packet {
        conn: ConnId,
        packet: play::Serverbound,
        permit: InboundPermit,
    },
    Leave {
        conn: ConnId,
    },
    /// Something waits in another queue, in case the game thread sleeps.
    #[cfg(not(target_arch = "wasm32"))]
    Wake,
}

struct PendingJoin {
    request: Joining,
    spawn: Option<(respawn::Search, ChunkPos, [i32; 3])>,
    requested: Vec<ChunkPos>,
}

pub struct Joining {
    pub conn: ConnId,
    pub ip: IpAddr,
    pub uuid: Uuid,
    pub name: String,
    /// The skin, in online mode.
    pub properties: Vec<ProfileProperty>,
    /// Settings from configuration.
    pub client: ClientInformation,
    pub out: Outbound,
}

const TICK: Duration = Duration::from_millis(50);
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);
/// Vanilla refreshes tab-list latency about every 30 seconds, counted in
/// ticks, rather than on each keepalive reply.
const LATENCY_UPDATE_TICKS: u64 = 601;

/// Vanilla's tab-list ping smoothing: a new keepalive reading counts for a
/// quarter and the previous value for three quarters, rounded down.
fn smoothed_latency(previous_ms: i32, sample_ms: i32) -> i32 {
    ((i64::from(sample_ms) + i64::from(previous_ms) * 3) / 4) as i32
}

const MAX_EVENTS_BEFORE_TICK: usize = 4096;
const SPAM_COST: u16 = 20;

const CREATIVE_DROP_SPAM_LIMIT: u16 = 74 * SPAM_COST;

/// Vanilla stops sending chunks while this many batches are unacknowledged.
const MAX_BATCHES_IN_FLIGHT: u32 = 10;
/// Vanilla saves the world every five minutes, counted in ticks.
const AUTOSAVE_SECONDS: f64 = 300.0;
const STATUS_INTERVAL: Duration = Duration::from_secs(60);

/// Why a player is disconnected, by its translation key.
fn kick(key: &'static str) -> Text {
    Text::translate(key, [])
}

/// What the network tasks send the game thread.
#[cfg(not(target_arch = "wasm32"))]
pub struct Inbox {
    pub cache: crate::admin::cache::Cache,
    pub events: Receiver<Event>,
    /// `None` when every remote service is off.
    pub remote: Option<crate::remote::Requests>,
    /// Lets the console wake the game thread. Weak, since stdin may stay
    /// open forever and must not keep the event channel alive with it.
    pub bell: std::sync::Weak<std::sync::mpsc::Sender<Event>>,
}

#[cfg(not(target_arch = "wasm32"))]
use crate::watchdog::Watched;

#[cfg(not(target_arch = "wasm32"))]
pub fn run(
    shared: Arc<Shared>,
    mut inbox: Inbox,
    world: World,
    registrations: crate::compiled_mods::Registrations,
    launch_plan: crate::guest_launcher::LaunchPlan,
    started: std::sync::mpsc::SyncSender<()>,
    failure: tokio::sync::watch::Sender<bool>,
) {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    let mut game = Game::new(shared, world);
    game.profiles
        .cache
        .replace(std::mem::take(&mut inbox.cache));
    game.after_break = registrations.after_break;
    game.clients = registrations.clients;
    if let crate::guest_launcher::LaunchPlan::Tier1 {
        lib_path,
        config_dir,
        world_dir,
    } = launch_plan
    {
        let Some(guest) = guest::Guest::load(&lib_path, &config_dir, &world_dir) else {
            return;
        };
        if !game.init_guest(guest) {
            return;
        }
    }
    #[cfg(feature = "plugins")]
    game.load_plugins();
    commands::functions::load(&mut game);
    let (lines, console) = std::sync::mpsc::sync_channel(32);
    let bell = inbox.bell.clone();
    std::thread::Builder::new()
        .name("console".into())
        .spawn(move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                if lines.send(line).is_err() {
                    break;
                }
                if let Some(events) = bell.upgrade() {
                    let _ = events.send(Event::Wake);
                }
            }
        })
        .expect("starting console");
    let _ = started.send(());
    drop(started);
    let ended = catch_unwind(AssertUnwindSafe(|| run_loop(&mut game, inbox, console)));
    // The last save takes as long as it takes.
    game.watch(Watched::rest);
    if let Err(cause) = ended {
        let _ = failure.send(true);
        // A tick can unwind halfway through moving a player or changing
        // blocks. Only finish snapshots taken before the interruption.
        game.finish_pending_saves();
        resume_unwind(cause);
    }
    if *failure.borrow() {
        // An IO thread died. Finish the snapshots on the surviving threads
        // without starting a new save that would need the missing dimension.
        game.finish_pending_saves();
    } else {
        game.shutdown();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_loop(game: &mut Game, inbox: Inbox, console: Receiver<String>) {
    let Inbox {
        events, mut remote, ..
    } = inbox;
    use std::time::Instant;
    // Only now that everything has loaded.
    game.watched = game.shared.config.max_tick_time.map(Watched::new);
    let mut next_tick = Instant::now();
    // Time spent on packets and other events since the last tick, which
    // counts towards the next one as it would in vanilla.
    let mut handling = Duration::ZERO;
    loop {
        let now = Instant::now();
        if now >= next_tick {
            game.watch(Watched::begin);
            if !game.handle_queued(&events) {
                return;
            }
            commands::profiles::poll(game);
            for line in console.try_iter().take(32) {
                #[cfg(test)]
                match line.as_str() {
                    "test-io" => {
                        game.enter(Dimension::Nether);
                        game.world.crash_io();
                        game.enter(Dimension::Overworld);
                        continue;
                    }
                    "test-panic" => panic!("injected game panic"),
                    "test-brewing" => {
                        crate::content::damage_test_image();
                        glowberry_data::brewing::is_reagent(glowberry_data::ItemId(0));
                    }
                    _ => {}
                }
                commands::console(game, &line);
            }
            if let Some(requests) = &mut remote {
                commands::remote::poll(game, requests);
            }
            let began_tick = Instant::now();
            game.consider_pause();
            game.tick();
            game.record_tick(now.elapsed(), std::mem::take(&mut handling));
            let interval = game.pace.interval();
            next_tick += interval;
            // After a stall, carry on from now rather than racing to catch up.
            if next_tick < began_tick {
                next_tick = began_tick + interval;
            }
            if let Some(time) = game.rest() {
                game.watch(Watched::rest);
                if !handle_next(game, &events, time, &mut handling) {
                    return;
                }
                next_tick = Instant::now();
                continue;
            }
            game.watch(Watched::end);
            while game.waits_for_clients(began_tick.elapsed()) {
                if !handle_next(game, &events, Duration::from_millis(1), &mut handling) {
                    return;
                }
            }
            continue;
        }
        if !handle_next(game, &events, next_tick - now, &mut handling) {
            return;
        }
    }
}

/// Handles an event if one arrives within `wait`. Only the work counts
/// towards `handling`. False once the network side has stopped, when the
/// game saves and stops too.
#[cfg(not(target_arch = "wasm32"))]
fn handle_next(
    game: &mut Game,
    events: &Receiver<Event>,
    wait: Duration,
    handling: &mut Duration,
) -> bool {
    use std::sync::mpsc::RecvTimeoutError;
    let event = if wait == Duration::MAX {
        events.recv().map_err(RecvTimeoutError::from)
    } else {
        events.recv_timeout(wait)
    };
    match event {
        Ok(event) => {
            let began = std::time::Instant::now();
            game.watch(Watched::begin);
            game.receive(event);
            game.watch(Watched::end);
            *handling += began.elapsed();
            true
        }
        Err(RecvTimeoutError::Timeout) => true,
        Err(RecvTimeoutError::Disconnected) => {
            game.finish_input();
            false
        }
    }
}

pub(crate) struct Game {
    server_data: Bytes,
    pending_input: VecDeque<Event>,
    pending_chat: VecDeque<Event>,
    profiles: commands::profiles::Profiles,
    shared: Arc<Shared>,
    /// The dimension the game thread is working in: see `dimensions.rs`.
    /// The players, entities and block changes below are that dimension's.
    world: World,
    players: Vec<Player>,
    views_changed: bool,
    /// A long teleport left the old view behind before the next simulation tick.
    retire_view: bool,
    after_break: Vec<Box<dyn glowberry_mod_api::BreakHandler>>,
    /// Login and tick order, fixed when the level opens.
    levels: &'static [Dimension],
    #[cfg(not(target_arch = "wasm32"))]
    clients: Vec<glowberry_mod_api::ClientHandler>,
    /// The other open dimensions.
    parked: Vec<dimensions::Parked>,
    /// Dimensions closed for being empty, until their last writes land.
    #[cfg(not(target_arch = "wasm32"))]
    closing: Vec<(Dimension, std::thread::JoinHandle<()>)>,
    /// Players waiting for the far side of a portal.
    travels: Vec<portals::Travel>,
    crossings: Vec<portals::Crossing>,
    trade_draws: crate::entity::mob::villager::Draws,
    /// Commands waiting for a worker or a chunk.
    later: Vec<commands::later::Later>,
    game_tests: Option<Box<commands::structures::instances::Batch>>,
    test_generation: u64,
    functions: commands::functions::Functions,
    /// Requests to the data packs, while there are any.
    reloads: Option<Box<commands::datapacks::Reloads>>,
    /// The advancements checked every tick, looked up again after a reload.
    tick_listeners: Option<&'static [glowberry_data::advancements::Listener]>,
    /// Connections waiting for their player file from the IO thread.
    joining: Vec<PendingJoin>,
    next_entity_id: i32,
    ticks: u64,
    /// The player list footer, when `GLOWBERRY_TAB_STATS` is on.
    tab_stats: Option<stats::TabStats>,
    /// The last minute of tick times, for the status line.
    tick_times: stats::TickTimes,
    tick_chart: Option<Box<stats::Chart>>,
    diagnostics: commands::diagnostics::Profiles,
    pace: pace::Pace,
    #[cfg(not(target_arch = "wasm32"))]
    pause: pause::Pause,
    /// Told when the game thread is at work, if `max-tick-time` is on.
    #[cfg(not(target_arch = "wasm32"))]
    watched: Option<Watched>,
    status_at: Instant,
    /// When management clients were last sent the server's state.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) heartbeat_at: Instant,
    started: Instant,
    spawn: [f64; 3],
    player_entity_type: i32,
    #[cfg(not(target_arch = "wasm32"))]
    filter: Option<Box<filter::Worker>>,
    masks: Option<Vec<filter::Mask>>,
    chat_type: i32,
    signed: Option<(i64, play::Signed)>,
    commands: LazyCell<commands::Commands>,
    /// Set while a command from RCON runs.
    capture: std::cell::RefCell<Option<commands::remote::Capture>>,
    /// Set while a command block or cart's command runs.
    voice: Option<std::rc::Rc<commands::voice::Voice>>,
    /// Command blocks and carts held up by a command or a chunk.
    posts: Vec<command_blocks::Waiting>,
    /// Swings under way that `/swing` started.
    swings: HashMap<i32, commands::swing::Swing>,
    /// Numbers the runs of command blocks.
    command_runs: u32,
    notices: Notices,
    /// Management clients have yet to hear that a save ended.
    saving: bool,
    #[cfg(feature = "plugins")]
    plugins: Option<Box<plugins::Host>>,
    #[cfg(feature = "plugins")]
    plugin_events: u8,
    #[cfg(feature = "plugins")]
    plugin_reload: Option<Box<plugins::Reload>>,
    /// One native guest for the whole mod pack, owned by this thread.
    guest: Option<Box<guest::Guest>>,
    /// What every block and block item does.
    rules: Arc<Rules>,
    /// Block changes this tick, sent at its end.
    changes: Changes,
    /// Toggled by `/save-on` and `/save-off`.
    autosave: bool,
    /// The tick the next one is due.
    next_autosave: u64,
    /// Everything in the world that isn't a player or a block.
    entities: Entities,
    bolts: Vec<lightning::Bolt>,
    pathfinder: crate::entity::mob::navigation::SearchScratch,
    explosion: explosion::Scratch,
    spawning: spawning::Cycle,
    trials: trials::Configs,
    /// Vaults that lately turned an item away, and when.
    vault_refusals: Vec<(BlockPos, i64)>,
    rng: Rng,
    item_entity_type: i32,
    orb_entity_type: i32,
    entity_chunks: HashMap<ChunkPos, entity_chunks::EntityChunkState>,
    /// Per-tick cache of `minecraft:max_entity_cramming`, populated while
    /// ticking entities and players so each turn avoids a rule lookup by name.
    cramming_limit: Option<i32>,
}

pub(crate) struct Player {
    conn: ConnId,
    ip: IpAddr,
    entity_id: i32,
    uuid: Uuid,
    name: String,
    properties: Vec<ProfileProperty>,
    /// The latest settings: skin layers and main hand are entity data that
    /// others see.
    client: ClientInformation,
    out: Outbound,
    /// How many `player_chat` packets this player has been sent.
    chat_index: i32,
    position: [f64; 3],
    yaw: f32,
    pitch: f32,
    on_ground: bool,
    /// A position change is pending until the next observer sample.
    moved: bool,
    stream: Option<peer_motion::Stream>,
    /// True for play-time teleports, whose accept clears `on_ground` (unlike the
    /// initial login sync, which keeps the saved flag).
    teleport_clears_ground: bool,
    view: View,
    request_area: bool,
    chunks: ChunkSender,
    /// Movement is ignored until the client confirms this teleport.
    awaiting_teleport: Option<i32>,
    last_teleport_id: i32,
    /// Ticks spent standing in a nether portal.
    portal_time: u32,
    /// Ticks until a portal takes the player again.
    portal_cooldown: u32,
    seen_credits: bool,
    warnings: shriekers::Warnings,
    progress: Box<advancements::Progress>,
    credits_pending: bool,
    sleep: sleep::Sleep,
    statistics: player_data::Statistics,
    beacon: scoreboard::Beacon,
    keep_alive_sent: Instant,
    /// When the player last did something, for `player-idle-timeout`.
    last_active: Instant,
    keep_alive_pending: Option<i64>,
    /// Smoothed keepalive round trip, shown as tab-list ping; 0 until
    /// the first reply.
    latency_ms: i32,
    kicked: bool,
    command_spam: i32,
    chat_spam: i32,
    chat: chat::State,
    #[cfg(not(target_arch = "wasm32"))]
    requests: Option<Box<client::Requests>>,
    creative_drop_spam: u16,
    inventory: Inventory,
    /// Open container screen (crafting table, chest, barrel), if any.
    open_container: Option<OpenContainer>,
    /// Next container id to assign (cycles 1..=100, as vanilla does).
    next_container_id: i32,
    waiting_chest: Option<BlockPos>,
    /// The tables of advancements that were stopped, for another go.
    owed: Vec<&'static str>,
    /// The player's file as last read or saved, with everything Glowberry
    /// doesn't model. `None` if their file couldn't be read: it is left
    /// alone until someone repairs it.
    data: Option<PlayerData>,
    /// Only used when the saved file could not be read.
    session_effects: Option<Box<glowberry_nbt::Tag>>,
    /// Holding the sneak key.
    sneaking: bool,
    step_distance: f32,
    controls: riding::Controls,
    stance: survival::Stance,
    motion: movement::Motion,
    sprinting: bool,
    flying: bool,
    fly_speed: f32,
    walk_speed: f32,
    /// The `attributes` list, holding only what a command or a save changed.
    attributes: Option<Box<glowberry_nbt::Compound>>,
    game_mode: GameMode,
    previous_game_mode: Option<GameMode>,
    vitals: Vitals,
    /// DeathTime can wrap while the death screen stays open.
    death_ticks: i16,
    effects: crate::effects::Effects,
    frozen_ticks: u8,
    air: i16,
    experience: Experience,
    enchantment_seed: i32,
    orb_delay: u8,
    combat: combat::Combat,
    last_attack: Option<u64>,
    attack_item: glowberry_data::ItemId,
    draw: Option<bows::Draw>,
    bobber: Option<std::num::NonZeroI32>,
    sent_equipment: [ItemStack; 6],
    // Pairing also sends the base of a previously equipped attribute.
    paired_attributes: attributes::AttributeSet,
    pending_attributes: attributes::AttributeSet,
    location_groups: u8,
    age: u32,
    boots_changed: bool,
    teleport_support: Option<BlockState>,
    last_tick_position: [f64; 3],
    known_movement: [f64; 3],
    projectile_fire: i16,
    cooldowns: cooldowns::Cooldowns,
    wind_origin: Option<survival::WindOrigin>,
    wind_grace: u8,
    arrows_stuck: u8,
    arrow_decay: u16,
    /// Health, food and whether saturation is gone, as last sent.
    sent_vitals: Option<(f32, i32, bool)>,
    /// Join and death respawn wait up to 60 ticks for PlayerLoaded.
    spawn_protection: u8,
    /// A dimension change waits for the latest teleport confirmation instead.
    changing_dimension: bool,
    digging: survival::Digging,
    camera: Option<i32>,
    /// Players are outside the entity pool and have their own visibility pass.
    peers: FastSet<i32>,
    tracking: FastSet<i32>,
    bossbars: Vec<(i32, Uuid)>,
    /// The latest block change sequence to acknowledge next tick.
    ack: Option<i32>,
}

/// A player's hitbox. Only a scaled one is any wider or narrower.
fn body(position: [f64; 3], height: f32, scale: f32) -> glowberry_data::Aabb {
    let mut bounds = block::bounding_box(position, height * scale);
    if scale != 1. {
        for axis in [0, 2] {
            let half = f64::from(0.6_f32 * scale) / 2.;
            bounds.min[axis] = position[axis] - half;
            bounds.max[axis] = position[axis] + half;
        }
    }
    bounds
}

impl Player {
    /// The stack on the cursor, in whichever menu is open.
    fn cursor(&mut self) -> &mut ItemStack {
        match &mut self.open_container {
            Some(menu) => &mut menu.carried,
            None => &mut self.inventory.carried,
        }
    }

    fn send<P: Clientbound>(&self, packet: &P) {
        self.send_bytes(encode(packet));
    }

    fn send_teleport(&mut self, position: [f64; 3], [yaw, pitch]: [f32; 2], relative_flags: i32) {
        self.last_teleport_id = if self.last_teleport_id == i32::MAX - 1 {
            0
        } else {
            self.last_teleport_id + 1
        };
        self.send(&play::PlayerPosition {
            teleport_id: self.last_teleport_id,
            position,
            yaw,
            pitch,
            relative_flags,
        });
        if let Some(stream) = &mut self.stream {
            stream.teleport();
        }
        self.awaiting_teleport = Some(self.last_teleport_id);
        self.teleport_clears_ground = true;
    }

    /// A sink for packets that ignores a closed connection, as `send` does.
    fn sink(out: &Outbound) -> impl FnMut(Bytes) + '_ {
        |body| out.send(body)
    }

    /// Crouching lowers the eyes and hitbox; sneaking while flying doesn't.
    fn crouching(&self) -> bool {
        self.sneaking && !self.flying
    }

    fn menu_valid(&self, world: &World) -> bool {
        self.open_container
            .as_ref()
            .is_none_or(|menu| menu.still_valid(&self.actor(), world))
    }

    fn actor(&self) -> Actor<'_> {
        Actor {
            entity_id: self.entity_id,
            position: self.position,
            yaw: self.yaw,
            pitch: self.pitch,
            sneaking: self.sneaking,
            eye_height: self.eye_height(),
            main_hand: self.inventory.main_hand(),
            off_hand: self.inventory.off_hand(),
            creative: self.game_mode == GameMode::Creative,
            reach: self.block_range(),
            hungry: self.vitals.food < crate::vitals::MAX_FOOD,
            may_build: self.game_mode.may_build(),
            can_edit: self.game_mode.may_build()
                && !self.vitals.is_dead()
                && self.awaiting_teleport.is_none(),
            // `Game::is_builder` knows, for the code that asks.
            operator: false,
            text_filtering: self.client.text_filtering,
        }
    }

    fn pose(&self) -> play::EntityPose {
        if self.sleep.bed.is_some() {
            play::EntityPose::Sleeping
        } else if self.gliding() {
            play::EntityPose::FallFlying
        } else if self.in_spin_pose() {
            play::EntityPose::SpinAttack
        } else if self.motion.swimming() || matches!(self.stance, survival::Stance::Crawling) {
            play::EntityPose::Swimming
        } else if matches!(self.stance, survival::Stance::Crouching) {
            play::EntityPose::Crouching
        } else {
            play::EntityPose::Standing
        }
    }

    fn hitbox(&self) -> Aabb {
        let height = match self.pose() {
            play::EntityPose::Sleeping => {
                let [x, y, z] = self.position;
                return Aabb {
                    min: [x - 0.1, y, z - 0.1],
                    max: [x + 0.1, y + 0.2, z + 0.1],
                };
            }
            play::EntityPose::SpinAttack
            | play::EntityPose::Swimming
            | play::EntityPose::FallFlying => 0.6,
            play::EntityPose::Crouching => 1.5,
            _ => 1.8,
        };
        body(self.position, height, self.scale())
    }

    fn send_bytes(&self, body: Bytes) {
        // This includes pre-encoded broadcasts. The final flag distinguishes
        // action bar overlays, which remain visible with chat hidden.
        if self.client.visibility == glowberry_protocol::packets::config::Visibility::Hidden
            && body.last() == Some(&0)
            && glowberry_protocol::Reader::new(&body).varint().ok() == Some(play::SystemChat::ID)
        {
            return;
        }
        self.out.send(body);
    }

    fn list_entry(&self) -> PlayerListEntry<'_> {
        PlayerListEntry {
            uuid: self.uuid,
            name: &self.name,
            properties: &self.properties,
            game_mode: self.game_mode,
            latency_ms: self.latency_ms,
            session: self.chat.session(),
        }
    }

    /// Encodes the player's entity data that differs from `base`. Vanilla
    /// sends what differs from the defaults when a player comes into view,
    /// and what changed after that.
    fn entity_data_since(&self, base: &ClientInformation) -> Option<Bytes> {
        let mut values = Vec::new();
        if self.client.main_hand != base.main_hand {
            values.push((
                play::AVATAR_MAIN_HAND,
                EntityData::MainHand(self.client.main_hand),
            ));
        }
        if self.client.model_customisation != base.model_customisation {
            values.push((
                play::AVATAR_MODEL_CUSTOMISATION,
                EntityData::Byte(self.client.model_customisation),
            ));
        }
        (!values.is_empty()).then(|| {
            encode(&play::SetEntityData {
                entity_id: self.entity_id,
                values: &values,
            })
        })
    }

    /// The entity data an observer needs when this player comes into view.
    fn pairing_data(&self) -> Option<Bytes> {
        let mut values = Vec::from(self.hands_metadata());
        values.push((play::LIVING_HEALTH, EntityData::Float(self.vitals.health)));
        values.extend(self.shoulder_metadata());
        if self.sleep.bed.is_some() {
            values.push((
                play::LIVING_SLEEPING_POS,
                EntityData::OptionalBlockPos(self.sleep.bed),
            ));
        }
        let particles = self.effects.particles();
        if !particles.is_empty() {
            values.push((
                play::LIVING_EFFECT_PARTICLES,
                EntityData::EffectParticles(&particles),
            ));
            values.push((
                play::LIVING_EFFECT_AMBIENCE,
                EntityData::Bool(self.effects.ambient_particles()),
            ));
        }
        values.push((
            play::PLAYER_ABSORPTION,
            EntityData::Float(self.effects.absorption()),
        ));
        if self.air != 300 {
            values.push((
                play::ENTITY_AIR_SUPPLY,
                EntityData::VarInt(i32::from(self.air)),
            ));
        }
        values.push((
            play::AVATAR_MAIN_HAND,
            EntityData::MainHand(self.client.main_hand),
        ));
        values.push((
            play::AVATAR_MODEL_CUSTOMISATION,
            EntityData::Byte(self.client.model_customisation),
        ));
        Some(encode(&play::SetEntityData {
            entity_id: self.entity_id,
            values: &values,
        }))
    }

    fn add_entity(&self, kind: i32) -> play::AddEntity {
        play::AddEntity {
            entity_id: self.entity_id,
            uuid: self.uuid,
            kind,
            position: self.position,
            yaw: self.yaw,
            pitch: self.pitch,
            head_yaw: self.yaw,
            data: 0,
            velocity: self.tracked_velocity(),
        }
    }
}

/// Paces chunk sending the way vanilla's chunk batches do: the client says
/// how many chunks per tick it can take, and acknowledges each batch.
struct ChunkSender {
    sent: FastSet<ChunkPos>,
    /// Last horizontal position, view radius and broadcast percentage checked
    /// against this set of chunks. Invalidate on delivery and view changes.
    /// The last flag keeps a frozen spectator paired until the exit teleport is confirmed.
    peer_view: Option<([f64; 2], i32, u16, bool)>,
    /// Waiting to be sent, nearest last so `pop` takes the nearest.
    pending: Vec<ChunkPos>,
    batches_in_flight: u32,
    chunks_per_tick: f32,
}

impl ChunkSender {
    fn new(view: View) -> Self {
        let mut sender = Self {
            sent: FastSet::default(),
            pending: view.sent_chunks().collect(),
            peer_view: None,
            batches_in_flight: 0,
            chunks_per_tick: 9.0,
        };
        sender.sort_pending(view);
        sender
    }

    fn sent_chunk(&mut self, index: usize) {
        self.sent.insert(self.pending.remove(index));
        self.peer_view = None;
    }

    /// Whether the client has this chunk but not all eight around it.
    /// Vanilla sends light updates only to such players; the rest see the
    /// change through block updates and light it themselves.
    fn on_border(&self, pos: ChunkPos) -> bool {
        self.sent.contains(&pos)
            && (-1..=1).any(|dx| {
                (-1..=1).any(|dz| {
                    !self.sent.contains(&ChunkPos {
                        x: pos.x + dx,
                        z: pos.z + dz,
                    })
                })
            })
    }

    /// Queues whatever `view` adds and returns chunks the client should forget.
    fn update(&mut self, previous: View, view: View) -> Vec<ChunkPos> {
        self.peer_view = None;
        let mut forget: Vec<_> = self
            .sent
            .iter()
            .copied()
            .filter(|&pos| !view.sends(pos))
            .collect();
        forget.sort_unstable_by_key(|p| (p.x, p.z));
        for pos in &forget {
            self.sent.remove(pos);
        }
        self.pending.retain(|&pos| view.sends(pos));
        // Sending moves a chunk from pending to sent, so together they
        // cover the previous view even when a batch was only partly ready.
        self.pending
            .extend(view.sent_chunks().filter(|&pos| !previous.sends(pos)));
        self.sort_pending(view);
        forget
    }

    fn sort_pending(&mut self, view: View) {
        let distance = |pos: &ChunkPos| {
            let (dx, dz) = (
                i64::from(pos.x - view.center.x),
                i64::from(pos.z - view.center.z),
            );
            dx * dx + dz * dz
        };
        self.pending
            .sort_by_key(|pos| std::cmp::Reverse(distance(pos)));
    }
}

impl Game {
    fn encode_server_data(shared: &Shared) -> Bytes {
        #[cfg(not(target_arch = "wasm32"))]
        let icon = {
            use base64::prelude::*;
            shared
                .icon
                .as_deref()
                .and_then(|url| url.split_once(','))
                .and_then(|(_, png)| BASE64_STANDARD.decode(png).ok())
        };
        #[cfg(target_arch = "wasm32")]
        let icon: Option<Vec<u8>> = None;
        encode(&play::ServerData {
            motd: &Text::plain(shared.config.motd.get()),
            icon: icon.as_deref(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn refresh_server_data(&mut self) {
        self.server_data = Self::encode_server_data(&self.shared);
    }

    fn new(shared: Arc<Shared>, world: World) -> Self {
        // Only experimental game rules change the stock tree. Register those
        // while we have the world's flags, otherwise wait for the first user.
        let commands: LazyCell<commands::Commands> = if glowberry_anvil::VANILLA_RULES
            .iter()
            .filter_map(|rule| rule.feature)
            .any(|feature| world.has_feature(feature))
        {
            commands::Commands::load(|feature| world.has_feature(feature)).into()
        } else {
            LazyCell::new(|| commands::Commands::load(|_| false))
        };
        let mut game = Self::with_commands(shared, world, commands);
        game.open_forced_dimensions();
        game
    }

    fn with_commands(
        shared: Arc<Shared>,
        world: World,
        commands: LazyCell<commands::Commands>,
    ) -> Self {
        tables::bind_mobs(world.weak_mobs());
        let spawning = spawning::Cycle::new();
        let notices = shared
            .admin
            .read()
            .expect("admin lock poisoned")
            .notices
            .clone();
        let [x, y, z] = world.spawn().pos;
        let spawn = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
        let player_entity_type = StaticRegistry::get("minecraft:entity_type")
            .and_then(|r| r.id_of("minecraft:player"))
            .expect("vanilla has players") as i32;
        let item_entity_type = StaticRegistry::get("minecraft:entity_type")
            .and_then(|r| r.id_of("minecraft:item"))
            .expect("vanilla has items") as i32;
        let orb_entity_type = StaticRegistry::get("minecraft:entity_type")
            .and_then(|r| r.id_of("minecraft:experience_orb"))
            .expect("vanilla has experience orbs") as i32;
        let chat_type = SyncedRegistry::get("minecraft:chat_type")
            .and_then(|r| r.id_of("minecraft:chat"))
            .expect("vanilla has the chat chat type") as i32;
        let entities = Entities::new(world.mob_registry());
        let rules = world.block_rules.clone();
        let update_limit = shared.config.max_chained_neighbour_updates;
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            filter: filter::Worker::new(&shared.config),
            pending_input: VecDeque::new(),
            pending_chat: VecDeque::new(),
            masks: None,
            profiles: Default::default(),
            capture: Default::default(),
            voice: None,
            posts: Vec::new(),
            swings: HashMap::new(),
            command_runs: 0,
            notices,
            saving: false,
            server_data: Self::encode_server_data(&shared),
            shared,
            // Vanilla freezes the debug world each time it starts.
            pace: pace::Pace::new(world.is_debug()),
            #[cfg(not(target_arch = "wasm32"))]
            pause: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            watched: None,
            world,
            players: Vec::new(),
            views_changed: false,
            retire_view: false,
            after_break: Vec::new(),
            levels: Dimension::registered(),
            #[cfg(not(target_arch = "wasm32"))]
            clients: Vec::new(),
            parked: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            closing: Vec::new(),
            travels: Vec::new(),
            crossings: Vec::new(),
            trade_draws: Default::default(),
            later: Vec::new(),
            game_tests: None,
            test_generation: 0,
            reloads: None,
            tick_listeners: None,
            functions: Default::default(),
            joining: Vec::new(),
            next_entity_id: 1,
            ticks: 0,
            tab_stats: None,
            tick_times: stats::TickTimes::new(),
            tick_chart: None,
            diagnostics: Default::default(),
            status_at: Instant::now(),
            #[cfg(not(target_arch = "wasm32"))]
            heartbeat_at: Instant::now(),
            started: Instant::now(),
            spawn,
            player_entity_type,
            chat_type,
            signed: None,
            commands,
            #[cfg(feature = "plugins")]
            plugins: None,
            #[cfg(feature = "plugins")]
            plugin_events: 0,
            #[cfg(feature = "plugins")]
            plugin_reload: None,
            guest: None,
            rules,
            changes: Changes::with_update_limit(update_limit),
            autosave: true,
            next_autosave: (AUTOSAVE_SECONDS * f64::from(pace::NORMAL)) as u64,
            entities,
            bolts: Vec::new(),
            pathfinder: Default::default(),
            explosion: Default::default(),
            rng: crate::rng::new(),
            spawning,
            trials: Default::default(),
            vault_refusals: Vec::new(),
            item_entity_type,
            orb_entity_type,
            entity_chunks: HashMap::new(),
            cramming_limit: None,
        }
    }

    /// The world as a login or respawn describes it to the client.
    fn spawn_info(&self, index: usize) -> play::SpawnInfo<'static> {
        self.spawn_info_for(&self.players[index])
    }

    /// As [`Self::spawn_info`], for a player who is on their way into the
    /// dimension the game thread is in.
    fn spawn_info_for(&self, player: &Player) -> play::SpawnInfo<'static> {
        let dimension = self.world.dimension();
        play::SpawnInfo {
            dimension_type: dimension.type_id(),
            dimension: dimension.id(),
            game_mode: player.game_mode,
            previous_game_mode: player.previous_game_mode,
            is_flat: self.world.is_flat(),
            last_death: player.death_location(),
            portal_cooldown: player.portal_cooldown as i32,
            sea_level: self.world.sea_level(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn watch(&mut self, what: fn(&mut Watched)) {
        self.watched.as_mut().map(what);
    }

    // Commands run between server ticks, even past a client tick boundary.
    // Keep permits in the queues until dispatch. A full batch must make
    // progress even during a slow tick or a continuous stream of commands.
    fn receive(&mut self, event: Event) {
        use play::Serverbound as Packet;
        match &event {
            Event::Packet {
                packet: packet @ (Packet::ChatCommand(_) | Packet::SignedCommand(_)),
                ..
            } => {
                // Signed commands share an acknowledgement and signature
                // chain with chat. Filtering also needs wire order.
                let ordered = matches!(packet, Packet::SignedCommand(_));
                #[cfg(not(target_arch = "wasm32"))]
                let ordered = ordered || self.filter.is_some();
                if ordered {
                    self.finish_chat();
                }
                self.handle(event);
            }
            Event::Packet {
                packet: Packet::Chat(_) | Packet::ChatSession(_) | Packet::ChatAck(_),
                ..
            } => self.pending_chat.push_back(event),
            Event::Packet {
                packet: Packet::CommandSuggestion { .. },
                ..
            } => self.handle(event),
            // A reconnect must see the inventory saved by the preceding leave.
            Event::Packet { .. } | Event::Leave { .. } | Event::Join(_) => {
                self.pending_input.push_back(event);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Event::Wake => {}
            #[cfg(not(target_arch = "wasm32"))]
            Event::Reconfigure { .. } | Event::ConfigurationFailed { .. } => {
                self.pending_input.push_back(event)
            }
        }
        if self.pending_input.len() + self.pending_chat.len() >= MAX_EVENTS_BEFORE_TICK {
            self.finish_input();
        }
    }

    fn finish_chat(&mut self) {
        while let Some(event) = self.pending_chat.pop_front() {
            self.handle(event);
        }
    }

    fn finish_input(&mut self) {
        self.finish_chat();
        while let Some(event) = self.pending_input.pop_front() {
            self.handle(event);
        }
    }

    /// Bound this pass so active connections cannot keep the next tick out.
    /// Returns false once the last sender has gone away.
    fn handle_queued(&mut self, events: &Receiver<Event>) -> bool {
        let mut connected = true;
        for _ in 0..MAX_EVENTS_BEFORE_TICK {
            match events.try_recv() {
                Ok(event) => self.receive(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    connected = false;
                    break;
                }
            }
        }
        self.finish_input();
        connected
    }

    fn handle(&mut self, event: Event) {
        match event {
            #[cfg(not(target_arch = "wasm32"))]
            Event::Wake => {}
            #[cfg(not(target_arch = "wasm32"))]
            Event::Reconfigure { conn } => self.reconfigure(conn),
            #[cfg(not(target_arch = "wasm32"))]
            Event::ConfigurationFailed { uuid, visit } => self.failed_visit(uuid, *visit),
            Event::Join(joining) => self.begin_join(joining),
            Event::Leave { conn } => {
                self.joining.retain(|j| j.request.conn != conn);
                self.leave(conn, None);
            }
            Event::Packet {
                conn,
                packet,
                permit: _permit,
            } => {
                if let Some(index) = self.locate(conn) {
                    if self.players[index].kicked {
                        return;
                    }
                    use play::Serverbound as Packet;
                    let chat = || {
                        matches!(
                            &packet,
                            Packet::ChatCommand(_)
                                | Packet::SignedCommand(_)
                                | Packet::Chat(_)
                                | Packet::ChatSession(_)
                                | Packet::ChatAck(_)
                        )
                    };
                    // Keep the signature chain together while a template loads.
                    if !self.later.is_empty()
                        && chat()
                        && let Some(queue) = self
                            .later
                            .iter_mut()
                            .find_map(|job| job.waiting_for_template(conn))
                    {
                        queue.push(Event::Packet {
                            conn,
                            packet,
                            permit: _permit,
                        });
                        return;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.filter.is_some()
                        && self.masks.is_none()
                        && (chat()
                            || matches!(
                                &packet,
                                Packet::EditBook { .. } | Packet::SignUpdate { .. }
                            ))
                    {
                        return self.queue_text(index, packet, _permit);
                    }
                    self.apply_packet(index, packet);
                }
            }
        }
    }

    fn apply_packet(&mut self, index: usize, packet: play::Serverbound) {
        self.world.blame(self.players[index].cause());
        self.handle_packet(index, packet);
        self.world.blame(Cause::default());
        commands::functions::run_rewards(self);
        if self.guest.is_some() {
            self.finish_guest_transfers();
        }
    }

    fn refresh_player_areas(&mut self) {
        for player in self.all_players_mut() {
            player.request_area = true;
        }
        self.views_changed = true;
        for parked in &mut self.parked {
            parked.views_changed = true;
        }
    }

    fn player_area(&self) -> crate::world::forced::PlayerArea {
        crate::world::forced::PlayerArea {
            view: self.shared.config.view_distance.get(),
            simulation: self.shared.config.simulation_distance.get(),
        }
    }

    fn view_for(&self, center: ChunkPos, requested: u8) -> View {
        let radius = i32::from(requested.clamp(2, self.shared.config.view_distance.get()));
        View { center, radius }
    }

    /// Checks again that a player may join, since the lists can change while
    /// they are configured. Tells them why not. Their older session, which
    /// they would replace, doesn't count towards the limit.
    fn admits(&self, joining: &Joining) -> bool {
        let others = self.all_players().filter(|p| p.uuid != joining.uuid);
        let access = self.shared.admit(joining.uuid, joining.ip, others.count());
        if let Err(json) = &access {
            let reason = serde_json::from_str(json).expect("a text component");
            let reason = Text::from_nbt(json_to_nbt(&reason));
            joining.out.send(encode(&play::Disconnect(&reason)));
        }
        access.is_ok()
    }

    /// Starts a join by asking for the player's file.
    fn begin_join(&mut self, joining: Joining) {
        if !self.admits(&joining) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if joining.out.returning.is_some()
            && (self.all_players().any(|p| p.uuid == joining.uuid)
                || self.joining.iter().any(|j| j.request.uuid == joining.uuid))
        {
            joining.out.send(encode(&play::Disconnect(&kick(
                "multiplayer.disconnect.duplicate_login",
            ))));
            return;
        }
        // Vanilla kicks the older session when someone logs in twice. Its
        // save is queued before the read, so the read sees it.
        let old = self
            .all_players()
            .find(|p| p.uuid == joining.uuid)
            .map(|p| p.conn);
        if let Some(old) = old {
            self.leave(old, Some(kick("multiplayer.disconnect.duplicate_login")));
        }
        // Dropping a waiting connection's queue closes it.
        self.joining.retain(|j| j.request.uuid != joining.uuid);
        self.world.load_player(joining.conn, joining.uuid.as_u128());
        self.joining.push(PendingJoin {
            request: joining,
            spawn: None,
            requested: Vec::new(),
        });
    }

    fn joining_views(&self) -> impl Iterator<Item = View> {
        self.sleeping_joins()
            .chain(self.joining.iter().filter_map(|join| {
                let (_, center, _) = join.spawn.as_ref()?;
                (self.dimension() == Dimension::Overworld).then_some(View {
                    center: *center,
                    radius: 1,
                })
            }))
    }

    /// Resume at the same column when its chunk arrives. Only that chunk and
    /// its neighbours need an IO view, even for a large spawn radius.
    fn first_spawn(&mut self, index: usize) -> Option<[f64; 3]> {
        self.enter(Dimension::Overworld);
        let join = &mut self.joining[index];
        let pending = &mut join.spawn;
        let origin = self.world.spawn().pos;
        let previous = pending.as_ref().map(|(_, chunk, old)| {
            if *old != origin {
                join.requested.clear();
            }
            *chunk
        });
        let mut search = match self.world.default_game_mode() {
            GameMode::Spectator => return Some(self.spawn),
            _ => pending
                .take()
                .map(|(search, _, _)| search)
                .unwrap_or_else(|| respawn::Search::new(&self.world, &mut self.rng)),
        };
        let mut held = [ChunkPos::containing(self.spawn[0], self.spawn[2]); 2];
        let pos = search.next_position(&mut self.world, &mut held);
        if pos.is_none() {
            self.views_changed |= previous != Some(held[0]);
            *pending = Some((search, held[0], origin));
            // The stride can revisit this chunk after several unload passes.
            if !join.requested.contains(&held[0]) {
                join.requested.push(held[0]);
            }
        }
        pos
    }

    /// Finishes the joins whose player files have arrived.
    fn finish_joins(&mut self) {
        for mut read in self.world.players_read() {
            let needs_spawn = !matches!(read.data, Ok(Some(_)));
            let Some(index) = self
                .joining
                .iter()
                .position(|j| j.request.conn == read.conn)
            else {
                self.views_changed |= read.waiting_for_bed || needs_spawn;
                continue;
            };
            // Admission can change while the file or exit chunks load.
            if !self.admits(&self.joining[index].request) {
                self.views_changed |= read.waiting_for_bed || needs_spawn;
                self.joining.swap_remove(index);
                continue;
            }
            if let Ok(Some(data)) = &mut read.data
                && !self.wake_on_login(data)
            {
                // The first bed exit read may be the first view after a
                // restart. Retain the terrain without granting ticks.
                if !read.waiting_for_bed {
                    self.views_changed = true;
                    read.waiting_for_bed = true;
                }
                self.world.defer_join(read);
                continue;
            }
            let mut spawn = self.spawn;
            if needs_spawn {
                let Some(pos) = self.first_spawn(index) else {
                    self.world.defer_join(read);
                    continue;
                };
                spawn = pos;
            }
            let joining = self.joining.swap_remove(index).request;
            self.join_with_stats(
                joining,
                read.data,
                read.statistics,
                *read.advancements,
                spawn,
            );
        }
    }

    /// Picks the file a joining player plays with. A file Glowberry can't use
    /// is reported and left alone, and the player starts afresh.
    fn player_data(
        name: &str,
        uuid: Uuid,
        read: Result<Option<PlayerData>, String>,
    ) -> Option<PlayerData> {
        match read {
            Ok(None) => Some(PlayerData::new(uuid.as_u128(), WORLD_VERSION)),
            Ok(Some(data)) if data.data_version() == Some(WORLD_VERSION) => Some(data),
            Ok(Some(data)) => {
                error!(
                    name,
                    %uuid,
                    version = ?data.data_version(),
                    "this player's file is from another version of the game; starting them \
                     afresh and leaving the file alone until vanilla upgrades it"
                );
                None
            }
            Err(e) => {
                error!(
                    name,
                    %uuid,
                    "can't read this player's file ({e}); starting them afresh and leaving \
                     the file alone this session"
                );
                None
            }
        }
    }

    #[cfg(test)]
    fn join(&mut self, joining: Joining, read: Result<Option<PlayerData>, String>) {
        if self.admits(&joining) {
            self.join_with_stats(
                joining,
                read,
                Default::default(),
                Default::default(),
                self.spawn,
            );
        }
    }

    fn join_with_stats(
        &mut self,
        joining: Joining,
        read: Result<Option<PlayerData>, String>,
        statistics: player_data::Statistics,
        advancements: crate::advancements::Saved,
        spawn: [f64; 3],
    ) {
        let first_join = !matches!(read, Ok(Some(_)));
        // An unreadable file needs a spawn, but does not make this a new profile.
        let new_profile = first_join && read.is_ok();
        let data = Self::player_data(&joining.name, joining.uuid, read);
        let mut restored = data
            .as_ref()
            .map(|data| player_data::restore(data, &joining.name));
        let position = restored.as_ref().and_then(|r| r.position).unwrap_or(spawn);
        // The player appears in the dimension they were saved in.
        self.enter(
            restored
                .as_ref()
                .map_or(Dimension::Overworld, |r| r.dimension),
        );
        let [yaw, pitch] = if first_join {
            let spawn = self.world.spawn();
            [spawn.yaw, spawn.pitch]
        } else {
            restored.as_ref().map_or([0.0; 2], |r| r.rotation)
        };
        let abilities = restored.as_ref().map(|r| r.abilities).unwrap_or_default();
        let game_mode = restored
            .as_ref()
            .filter(|_| !self.shared.config.force_game_mode.get())
            .and_then(|r| r.game_mode)
            .unwrap_or_else(|| self.world.default_game_mode());
        let mut inventory = Inventory::new();
        inventory.set_creative_mode(game_mode == GameMode::Creative);
        if let Some(restored) = restored.as_ref() {
            inventory.restore(restored.items.iter().cloned(), restored.selected);
        }
        let saved_book = restored.as_mut().and_then(|r| r.recipe_book.take());
        let book = inventory.recipe_book_mut();
        *book = RecipeBook::load(saved_book, &joining.name);
        book.limited = self.world.game_rules().limited_crafting();
        let vitals = restored
            .as_ref()
            .map(|r| r.vitals.clone())
            .unwrap_or_default();

        let death_ticks = restored.as_ref().map_or(0, |r| r.death_time);
        let entity_id = self.next_entity_id;
        self.next_entity_id += 1;
        let center = ChunkPos::containing(position[0], position[2]);
        let projectile_fire = data
            .as_ref()
            .and_then(|data| data.data.short("Fire"))
            .unwrap_or(Player::FRESH_FIRE);
        let effects = data
            .as_ref()
            .map_or_else(crate::effects::Effects::default, |data| {
                crate::effects::Effects::load(&data.data)
            });
        let air = data
            .as_ref()
            .and_then(|data| data.data.short("Air"))
            .unwrap_or(300);
        let frozen_ticks = data
            .as_ref()
            .and_then(|data| data.data.int("TicksFrozen"))
            .unwrap_or(0)
            .clamp(0, i32::from(crate::effects::FULLY_FROZEN)) as u8;
        let enchantment_seed = data
            .as_ref()
            .and_then(|data| data.data.int("XpSeed"))
            .filter(|&seed| seed != 0)
            .unwrap_or_else(|| self.rng.next_u64() as i32);
        let attributes = data
            .as_ref()
            .and_then(|data| Player::load_attributes(&data.data));
        let view = self.view_for(center, joining.client.view_distance);
        let mut player = Player {
            conn: joining.conn,
            ip: joining.ip,
            entity_id,
            uuid: joining.uuid,
            name: joining.name,
            properties: joining.properties,
            client: joining.client,
            out: joining.out,
            chat_index: 0,
            chat: chat::State::default(),
            #[cfg(not(target_arch = "wasm32"))]
            requests: None,
            position,
            yaw,
            pitch,
            on_ground: data
                .as_ref()
                .and_then(|data| data.data.bool("OnGround"))
                .unwrap_or(false),
            moved: false,
            stream: None,
            teleport_clears_ground: false,
            view,
            request_area: true,
            chunks: ChunkSender::new(view),
            awaiting_teleport: Some(1),
            last_teleport_id: 1,
            portal_time: 0,
            portal_cooldown: data
                .as_ref()
                .and_then(|file| file.data.int("PortalCooldown"))
                .unwrap_or_default()
                .max(0) as u32,
            seen_credits: data.as_ref().is_some_and(PlayerData::seen_credits),
            warnings: data
                .as_ref()
                .map(|data| shriekers::Warnings::load(&data.data))
                .unwrap_or_default(),
            credits_pending: false,
            progress: Box::new(advancements::Progress::load(
                advancements,
                data.as_ref().map(|p| &p.data),
            )),
            sleep: sleep::Sleep::default(),
            statistics,
            beacon: Default::default(),
            keep_alive_sent: Instant::now(),
            last_active: Instant::now(),
            keep_alive_pending: None,
            latency_ms: 0,
            kicked: false,
            command_spam: 0,
            chat_spam: 0,
            creative_drop_spam: 0,
            inventory,
            data,
            session_effects: None,
            sneaking: false,
            step_distance: 0.,
            controls: Default::default(),
            stance: survival::Stance::Standing,
            motion: movement::Motion::default(),
            sprinting: false,
            flying: match game_mode {
                GameMode::Spectator => true,
                GameMode::Creative => abilities.flying,
                _ => false,
            },
            fly_speed: abilities.fly_speed,
            walk_speed: abilities.walk_speed,
            attributes,
            game_mode,
            previous_game_mode: restored.as_ref().and_then(|r| r.previous_game_mode),
            vitals,
            effects,
            death_ticks,
            frozen_ticks,
            air,
            experience: restored
                .as_ref()
                .map_or_else(Experience::default, |r| r.experience),
            enchantment_seed,
            orb_delay: 0,
            combat: Default::default(),
            last_attack: None,
            attack_item: glowberry_data::ItemId(0),
            draw: None,
            bobber: None,
            sent_equipment: [ItemStack::EMPTY; 6],
            paired_attributes: Default::default(),
            pending_attributes: Default::default(),
            location_groups: 0,
            age: 0,
            boots_changed: true,
            teleport_support: None,
            last_tick_position: position,
            known_movement: [0.0; 3],
            projectile_fire,
            cooldowns: Default::default(),
            wind_origin: None,
            wind_grace: 0,
            arrows_stuck: 0,
            arrow_decay: 0,
            sent_vitals: None,
            // Admission follows tick functions but precedes the first countdown.
            spawn_protection: 61,
            changing_dimension: false,
            digging: survival::Digging::default(),
            camera: None,
            peers: FastSet::default(),
            tracking: FastSet::default(),
            bossbars: Vec::new(),
            ack: None,
            open_container: None,
            next_container_id: 0,
            waiting_chest: None,
            owed: Vec::new(),
        };

        if death_ticks >= 20 {
            player.mark_body_gone();
        }
        #[cfg(not(target_arch = "wasm32"))]
        let visit = player.out.returning.take();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(visit) = &visit {
            visit.restore(&mut player);
        }
        player.vitals.health = player.vitals.health.min(player.max_health());

        let config = &self.shared.config;
        let game_rules = self.world.game_rules();
        player.send(&play::Login {
            entity_id,
            hardcore: self.world.hardcore(),
            dimensions: Dimension::names(),
            max_players: config.max_players.get() as i32,
            view_distance: i32::from(config.view_distance.get()),
            simulation_distance: i32::from(config.simulation_distance.get()),
            reduced_debug_info: game_rules.reduced_debug_info(),
            show_death_screen: !game_rules.immediate_respawn(),
            limited_crafting: game_rules.limited_crafting(),
            spawn: self.spawn_info_for(&player),
            online_mode: config.online_mode,
            enforces_secure_chat: self.shared.config.secure_chat(),
        });
        player.send(&play::Brand("glowberry"));
        player.send(&play::ChangeDifficulty {
            difficulty: self.world.difficulty() as u8,
            locked: self.world.difficulty_locked(),
        });
        player.send(&self.world.border().packet);
        self.send_time(&player);
        let world_spawn = self.world.spawn();
        player.send(&play::SetDefaultSpawnPosition {
            dimension: player_data::OVERWORLD,
            pos: BlockPos::new(world_spawn.pos[0], world_spawn.pos[1], world_spawn.pos[2]),
            yaw: world_spawn.yaw,
            pitch: world_spawn.pitch,
        });
        self.send_weather(&player);
        player.send(&player.abilities());
        player.send_effects_on_join();
        self.commands.send_tree(&self.shared, &player);
        if player.out.tables != glowberry_data::swaps() {
            // A reload since the client was sent its tags.
            player.send(&play::UpdateTags);
        }
        player.send(&UpdateRecipes);
        player
            .inventory
            .recipe_book()
            .send_all(&mut Player::sink(&player.out));
        player.send(&SetHeldSlot(player.inventory.selected() as i32));

        #[cfg(not(target_arch = "wasm32"))]
        {
            self.profiles.joins = self.profiles.joins.wrapping_add(1);
        }
        let cache = self.profiles.cache.get_mut();
        let previous = cache.by_id(player.uuid);
        cache.add((player.uuid, player.name.clone()));
        let display = commands::display_name(self.world.board(), &player);
        let message = match previous {
            Some((_, old)) if !old.eq_ignore_ascii_case(&player.name) => Text::translate(
                "multiplayer.player.joined.renamed",
                [display.into(), Text::plain(old).into()],
            ),
            _ => Text::translate("multiplayer.player.joined", [display.into()]),
        }
        .color("yellow");
        // Only players already online hear the announcement. A guest handles
        // it after the new player is available to its join hook.
        if self.guest.is_none() {
            self.announce(&message);
        }
        player.send(&play::PlayerPosition {
            teleport_id: 1,
            position: player.position,
            yaw: player.yaw,
            pitch: player.pitch,
            relative_flags: 0,
        });
        player.send_bytes(self.server_data.clone());
        player.restore_post_effects();
        player.send_post_effects();
        let entries: Vec<_> = self.all_players().map(Player::list_entry).collect();
        player.send(&play::PlayerInfoAdd(&entries));
        let arrival = encode(&play::PlayerInfoAdd(&[player.list_entry()]));
        player.send_bytes(arrival.clone());
        self.all_players()
            .for_each(|p| p.send_bytes(arrival.clone()));
        let board = self.world.board();
        for (id, team) in board.teams.iter().enumerate() {
            player.send_bytes(team.packet(Some(&board.members(id).collect::<Vec<_>>())));
        }
        for id in 0..board.objectives.len() {
            if board.visible(id) {
                board.initial(id, |body| {
                    player.send_bytes(body);
                })
            }
        }
        for bar in board.bars.values() {
            if bar.shown(player.uuid) {
                player.send_bytes(bar.add());
            }
        }
        // Vanilla syncs a player's own entity data to them too: their skin
        // layers in third person come from it.
        if let Some(data) = player.pairing_data() {
            player.send_bytes(data);
        }

        player.send(&play::GameEvent {
            kind: play::GameEventKind::LevelChunksLoadStart,
            param: 0.0,
        });
        self.pace.send(&player);
        player.send(&play::SetChunkCacheCenter {
            x: center.x,
            z: center.z,
        });
        let Player { inventory, out, .. } = &mut player;
        inventory.send_all(&mut Player::sink(out));
        player.sync_vitals();
        player.sync_experience();
        if player.vitals.is_dead() {
            // Vanilla accepts movement on this death screen after reconnecting.
            player.mark_rejoined_dead();
            player.send(&play::PlayerCombatKill {
                player_id: entity_id,
                message: &Text::default(),
            });
        }

        info!(name = %player.name, entity_id, "spawned");
        let guest_join = self
            .guest
            .as_ref()
            .map(|_| (player.conn, player.uuid, player.name.clone()));
        player.out.release_login();
        if let Some(data) = &player.data {
            let ids = crate::world::entity_storage::player_entities(data);
            self.world
                .homes()
                .player_snapshot(player.uuid.as_u128(), &ids, false);
        }
        self.restore_pearls(&mut player);
        self.notices.send_with("players/joined", || {
            notices::player(player.uuid, &player.name)
        });
        let index = self.add_player(player);
        self.watch_player(index);
        self.restore_vehicle(index);
        self.tick_advancements(index, true);
        self.publish_players();
        #[cfg(not(target_arch = "wasm32"))]
        self.client_joined(index, visit);
        if let Some((conn, uuid, name)) = guest_join
            && !self.guest_player_join(conn, uuid, &name, new_profile)
        {
            self.announce(&message);
        }
    }

    fn workstation_button(&mut self, index: usize, id: i32, button: i32) {
        let player = &mut self.players[index];
        if !player.menu_valid(&self.world) {
            return;
        }
        let Some(container) = &mut player.open_container else {
            return;
        };
        if container.id() != id
            || player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
        {
            return;
        }
        if let ContainerKind::Lectern { pos, .. } = container.kind {
            if button != 3 || player.game_mode.may_build() {
                self.lectern_button(index, pos, button);
            }
            return;
        }
        let enchanted_at = container.enchant(
            button as usize,
            &mut player.enchantment_seed,
            &mut player.experience,
            player.game_mode == GameMode::Creative,
            |pos| self.world.block(pos),
            &mut self.rng,
        );
        if enchanted_at.is_none() && !container.select_result(button) {
            return;
        }
        let mut send = Player::sink(&player.out);
        container.send_changes(&player.inventory, &self.world, &mut send);
        container.update_workstation(
            player.enchantment_seed,
            |pos| self.world.block(pos),
            false,
            &mut send,
        );
        let Some((pos, item, levels)) = enchanted_at else {
            return;
        };
        drop(send);
        player.sync_experience();
        player
            .statistics
            .custom(glowberry_data::custom_stat::ENCHANT_ITEM);
        self.trigger(
            index,
            "minecraft:enchanted_item",
            advancements::Event {
                item: Some(&item),
                count: Some(levels),
                ..Default::default()
            },
        );
        let pitch = 0.9 + self.rng.next_f32() * 0.1;
        self.entity_sound_from(
            "minecraft:block.enchantment_table.use",
            [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5),
            1.0,
            pitch,
            4,
        );
    }

    fn rename_item(&mut self, index: usize, name: &str) {
        let player = &mut self.players[index];
        if !player.menu_valid(&self.world) {
            return;
        }
        let Some(container) = &mut player.open_container else {
            return;
        };
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !container.rename(name, player.inventory.creative())
        {
            return;
        }
        let mut send = Player::sink(&player.out);
        container.send_changes(&player.inventory, &self.world, &mut send);
        container.update_workstation(
            player.enchantment_seed,
            |pos| self.world.block(pos),
            false,
            &mut send,
        );
    }

    fn finish_workstation(&mut self, index: usize, used: WorkstationUse) {
        let (pos, event) = match used {
            WorkstationUse::Sound { sound, pos } => {
                self.entity_sound_from(
                    sound,
                    [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5),
                    1.0,
                    1.0,
                    4,
                );
                return;
            }
            WorkstationUse::Anvil { price, pos } => {
                let player = &mut self.players[index];
                if price != 0 {
                    player.experience.spend_levels(price);
                    player.sync_experience();
                }
                let mut event = 1030;
                if !player.inventory.creative() && self.rng.next_f32() < 0.12 {
                    let state = self.world.block(pos);
                    let next = match state.block().name() {
                        "minecraft:anvil" => Some("minecraft:chipped_anvil"),
                        "minecraft:chipped_anvil" => Some("minecraft:damaged_anvil"),
                        _ => None,
                    };
                    let facing = state.get_str("facing").unwrap_or("north");
                    let result = next
                        .and_then(glowberry_data::BlockId::from_name)
                        .and_then(|block| block.default_state().with_str("facing", facing))
                        .unwrap_or(BlockState::AIR);
                    let mut level = blocks!(self);
                    level.set_block(pos, result, flags::DEFAULT);
                    let effects = level.effects;
                    self.apply_effects(effects);
                    if result == BlockState::AIR {
                        event = 1029;
                    }
                }
                (pos, event)
            }
            WorkstationUse::Grindstone { experience, pos } => {
                if experience > 0 {
                    let half = (experience + 1) / 2;
                    let amount = half + self.rng.below(half as u32) as i32;
                    self.spawn_experience(
                        [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5),
                        amount,
                    );
                }
                (pos, 1042)
            }
        };
        self.apply_effects([Effect::Event {
            except: None,
            event: glowberry_protocol::packets::block::LevelEvent {
                event,
                pos,
                data: 0,
                global: false,
            },
        }]);
    }

    /// Opens a container screen for player `index` at block `pos`, closing any
    /// screen they already have open.
    pub(super) fn open_menu(&mut self, index: usize, pos: BlockPos) {
        let state = self.world.block(pos);
        let name = state.block().name();
        if name == "minecraft:lectern" {
            if self
                .world
                .block_entity(pos)
                .and_then(|be| be.lectern())
                .is_none_or(|desk| desk.book.is_empty())
            {
                return;
            }
            self.close_open_container(index, false);
            let player = &mut self.players[index];
            player.statistics.menu(name);
            player.next_container_id = player.next_container_id % 100 + 1;
            player.open_container = Some(OpenContainer::open_lectern(
                player.next_container_id,
                pos,
                &player.inventory,
                &self.world,
                &mut Player::sink(&player.out),
            ));
            return;
        }
        if self.world.command_block(pos).is_some() {
            self.show_command_block(index, pos);
            return;
        }
        if let Some(kind) = StationKind::at(name) {
            if kind == StationKind::Beacon && !self.unlocked(index, pos, "container.beacon") {
                return;
            }
            self.close_open_container(index, false);
            let player = &mut self.players[index];
            player.statistics.menu(name);
            player.next_container_id = player.next_container_id % 100 + 1;
            player.open_container = Some(OpenContainer::open_workstation(
                player.next_container_id,
                (pos, kind),
                &player.inventory,
                &self.world,
                player.enchantment_seed,
                &mut Player::sink(&player.out),
            ));
            return;
        }
        if name == "minecraft:crafting_table" {
            self.close_open_container(index, false);
            let player = &mut self.players[index];
            player.statistics.menu(name);
            player.next_container_id = player.next_container_id % 100 + 1;
            let id = player.next_container_id;
            let Player {
                inventory,
                open_container,
                out,
                ..
            } = player;
            *open_container = Some(OpenContainer::open_crafting_table(
                id,
                pos,
                inventory,
                &self.world,
                &mut Player::sink(out),
            ));
            return;
        }

        self.open_storage(index, pos, state);
    }

    /// Closes player `index`'s open container, returning its cursor and grid
    /// items to their inventory (or queuing them to be thrown).
    pub(super) fn close_open_container(&mut self, index: usize, notify: bool) {
        self.release_container(index, Some(notify));
    }

    /// A departing player still returns stacks but needs no menu updates.
    fn release_container(&mut self, index: usize, notify: Option<bool>) {
        let Some(menu) = self.players[index].open_container.as_ref() else {
            return;
        };
        let trader = menu.merchant().map(|merchant| merchant.trader);
        if let Some(id) = menu.vehicle_id() {
            self.close_vehicle_chest(index, id);
        }
        if let Some(trader) = trader {
            self.stop_trading(trader);
        }
        let storage_info = {
            let Player {
                inventory,
                open_container,
                out,
                ..
            } = &mut self.players[index];
            open_container.take().map(|container| {
                let info = container.release(&mut self.world);
                if let Some(notify) = notify {
                    container.close(inventory, notify, &mut Player::sink(out));
                } else {
                    container.close(inventory, false, &mut |_| {});
                }
                info
            })
        };
        if self.players[index].game_mode != GameMode::Spectator
            && let Some(Some((kind, primary, secondary))) = storage_info
        {
            self.change_viewers(kind, primary, secondary, false);
        }
    }

    fn send_block_event(&self, pos: BlockPos, action: u8, param: u8) {
        let block = self.world.block(pos).block();
        let body = encode(&BlockEvent {
            pos,
            action,
            param,
            block,
        });
        let at = [pos.x, pos.y, pos.z].map(f64::from);
        for player in &self.players {
            let dist_sq: f64 = (0..3).map(|i| (at[i] - player.position[i]).powi(2)).sum();
            if dist_sq < 64.0 * 64.0 {
                player.send_bytes(body.clone());
            }
        }
    }

    /// Return transient slots before the last save of a session.
    fn return_menu_items(&mut self, index: usize) {
        self.release_container(index, None);
        self.players[index].inventory.close(&mut |_| {});
        // A disconnect can arrive between a click and the next player tick.
        self.inventory_criteria(index);
        self.flush_book(index);
        self.throw_from_inventory(index);
    }

    /// Removes a player. With a reason, they are kicked with that message.
    fn leave(&mut self, conn: ConnId, kick_reason: Option<Text>) {
        self.depart(conn, kick_reason);
    }

    fn depart(&mut self, conn: ConnId, kick_reason: Option<Text>) -> Option<Player> {
        let index = self.locate(conn)?;
        let moved = self.leave_pearl_riders(Some(self.players[index].uuid.as_u128()));
        let was_sleeping = self.wake_without_progress(index);
        // The cursor, open container and crafting grid go back in, or on the
        // floor. That can earn one more reward.
        self.return_menu_items(index);
        self.settle_now(index);
        self.players[index]
            .statistics
            .custom(glowberry_data::custom_stat::LEAVE_GAME);
        self.flush_scores();
        let mut player = self.remove_player(index, was_sleeping);
        self.unsubscribe_chart(player.conn);
        if let Some(reason) = kick_reason {
            player.send(&play::Disconnect(&reason));
        }
        if let Some(root) = self.queue_player(&mut player, true) {
            let gone = self
                .entities
                .remove_where(|entities, slot| entities.root(slot) == root);
            self.untrack_entities(&gone);
        } else if player.controls.vehicle != 0 {
            self.unseat(player.entity_id);
        }
        self.discard_pearls(player.uuid.as_u128());
        self.save_riders(&moved);
        // Dropping `player` drops its queue, which closes the connection.
        info!(name = %player.name, "left");
        self.notices.send_with("players/left", || {
            notices::player(player.uuid, &player.name)
        });
        self.publish_players();
        self.broadcast(&play::PlayerInfoRemove(&[player.uuid]));
        let message = Text::translate(
            "multiplayer.player.left",
            [commands::display_name(self.world.board(), &player).into()],
        )
        .color("yellow");
        if self.guest.is_none() || !self.guest_player_leave(player.conn) {
            self.announce(&message);
        }
        Some(player)
    }

    /// Writes a player's live fields into `data`, shared between disk saves
    /// and NBT inspection (`data get entity`, `execute if data`).
    fn encode_player_fields(dimension: Dimension, player: &Player, data: &mut PlayerData) {
        let current = player_data::Current {
            dimension,
            position: player.position,
            rotation: [player.yaw, player.pitch],
            game_mode: player.game_mode,
            previous_game_mode: player.previous_game_mode,
            flying: player.flying,
            vitals: &player.vitals,
            death_time: player.death_ticks,
            experience: player.experience,
            inventory: &player.inventory,
        };
        player_data::store(data, current, &player.name);
        data.data.insert("OnGround", player.on_ground);
        data.data.insert(
            "Motion",
            glowberry_nbt::Tag::list(player.motion.velocity().map(glowberry_nbt::Tag::Double)),
        );
        data.data.insert("Fire", player.projectile_fire);
        data.data.insert("FallFlying", player.gliding());
        data.data
            .insert("PortalCooldown", player.portal_cooldown as i32);
        data.data.insert(
            "current_impulse_context_reset_grace_time",
            i32::from(player.wind_grace),
        );
        data.data.insert(
            "spawn_extra_particles_on_fall",
            matches!(player.wind_origin, Some(survival::WindOrigin::Smash(_))),
        );
        data.data.insert("XpSeed", player.enchantment_seed);
        data.data.insert("Air", player.air);
        data.data.insert("seenCredits", player.seen_credits);
        player.warnings.save(&mut data.data);
        player.progress.save_entry(&mut data.data);
        data.data.insert(
            "HurtTime",
            (player.vitals.invulnerable_ticks - 10).clamp(0, 10) as i16,
        );
        if player.frozen_ticks > 0 {
            data.data
                .insert("TicksFrozen", i32::from(player.frozen_ticks));
        } else {
            data.data.remove("TicksFrozen");
        }
        player.effects.save(&mut data.data);
        match player
            .attributes
            .as_ref()
            .and_then(|nbt| nbt.get("attributes"))
        {
            Some(list) => data.data.insert("attributes", list.clone()),
            None => data.data.remove("attributes"),
        };
    }

    /// A player's file as it would be saved, apart from thrown pearls,
    /// with `SelectedItem`.
    fn player_fields(
        dimension: Dimension,
        player: &Player,
        entities: Option<&Entities>,
    ) -> PlayerData {
        let mut data = player
            .data
            .clone()
            .unwrap_or_else(|| PlayerData::new(player.uuid.as_u128(), WORLD_VERSION));
        Self::encode_player_fields(dimension, player, &mut data);
        player.sleep.save(&mut data);
        // Vanilla materialises these attributes even before a command edits one.
        // Keep the implicit bases out of the live modifier list.
        use glowberry_nbt::{Compound, Tag};
        let mut entries = data.data.list("attributes").unwrap_or_default().to_vec();
        for name in [
            "minecraft:waypoint_transmit_range",
            "minecraft:block_interaction_range",
            "minecraft:entity_interaction_range",
            "minecraft:movement_speed",
        ] {
            if crate::entity::attributes::entry(player.attributes.as_deref(), name).is_none() {
                entries.push(Tag::compound(
                    Compound::new()
                        .with("id", name)
                        .with("base", player.attribute_base(name).unwrap()),
                ));
            }
        }
        data.data.insert("attributes", Tag::list(entries));
        if !data.data.contains("Brain") {
            data.data
                .insert("Brain", Compound::new().with("memories", Compound::new()));
        }
        if !data.data.contains("Score") {
            data.data.insert("Score", 0);
        }
        if !data.data.contains("post_effects") {
            data.data.insert("post_effects", Tag::list([]));
        }
        data.data
            .insert("Invulnerable", player.game_mode.is_invulnerable());
        if let Some(item) = player.inventory.main_hand().to_nbt(|_| {}) {
            data.data.insert("SelectedItem", item);
            // Vanilla counts the held item as worn here, but never writes it.
            if !data.data.contains("equipment") {
                data.data
                    .insert("equipment", glowberry_nbt::Compound::new());
            }
        } else {
            data.data.remove("SelectedItem");
        }
        if let Some(entities) = entities {
            if let Some((_, tree)) = Self::save_vehicle(entities, player) {
                data.data.insert("RootVehicle", tree);
            }
            if let Some(mount) = entities.seat_slot(player.controls.vehicle) {
                let at = entities.identity(mount).2;
                crate::entity::riding::show_aboard(&mut data.data, at);
            }
        }
        data
    }

    /// Encodes a player's live NBT for `data get entity` and `execute if data`,
    /// using the same encoder as `save_player` plus `SelectedItem`.
    pub(crate) fn snapshot_player(&self, conn: ConnId) -> Option<glowberry_nbt::Compound> {
        let (dimension, player, entities) =
            self.entity_sets()
                .find_map(|(dimension, players, entities)| {
                    let player = players.iter().find(|p| p.conn == conn)?;
                    Some((dimension, player, entities))
                })?;
        let mut data = Self::player_fields(dimension, player, Some(entities));
        self.save_pearls(player.uuid.as_u128(), &mut data);
        Some(data.data)
    }

    /// Queues a player's file to be written, unless their file couldn't be
    /// read this session.
    fn save_player(&mut self, player: &mut Player) -> Option<crate::entity::Slot> {
        self.queue_player(player, false)
    }

    fn queue_player(&mut self, player: &mut Player, leaving: bool) -> Option<crate::entity::Slot> {
        use crate::world::entity_storage::{PlayerWrite, player_entities};
        let vehicle = Self::save_vehicle(&self.entities, player);
        let Some(mut data) = player.data.take() else {
            warn!(name = %player.name, "not saving this player: their file couldn't be read");
            return None;
        };
        Self::encode_player_fields(self.world.dimension(), player, &mut data);
        let mut snapshot = data.clone();
        player.data = Some(data);
        player.sleep.save(&mut snapshot);
        self.save_pearls(player.uuid.as_u128(), &mut snapshot);
        let root = vehicle.map(|(root, tree)| {
            snapshot.data.insert("RootVehicle", tree);
            root
        });
        let owner = player.uuid.as_u128();
        let ids = player_entities(&snapshot);
        let (trees, mut waits) =
            self.world
                .homes()
                .handover(owner, &ids, leaving && !self.parked.is_empty());
        if !trees.is_empty() {
            self.spare_mounts(&trees, &mut waits);
        }
        let pass = self.world.homes().player_snapshot(owner, &ids, leaving);
        self.world.save_player(
            owner,
            PlayerWrite {
                data: snapshot,
                ids,
                pass,
                #[cfg(not(target_arch = "wasm32"))]
                waits,
                #[cfg(not(target_arch = "wasm32"))]
                pending: Some(self.world.homes().writing_player()),
                leaving,
            },
            player.statistics.clone(),
            Box::new(player.progress.saved.clone()),
        );
        root
    }

    /// Saves every player in this dimension, as vanilla's autosave and
    /// shutdown do.
    fn save_players(&mut self) {
        let mut players = std::mem::take(&mut self.players);
        for player in &mut players {
            self.save_player(player);
        }
        self.players = players;
    }

    fn announce(&self, text: &Text) {
        commands::log_message(text);
        self.broadcast(&play::SystemChat {
            text,
            overlay: false,
        });
    }

    /// Sends a packet to everyone online, in every dimension.
    fn broadcast<P: Clientbound>(&self, packet: &P) {
        let body = encode(packet);
        self.all_players().for_each(|p| p.send_bytes(body.clone()));
    }

    /// One tab-list latency update carrying every online player's stored
    /// ping, as vanilla sends on its timer.
    fn broadcast_latencies(&self) {
        let entries: Vec<_> = self
            .all_players()
            .map(|player| (player.uuid, player.latency_ms))
            .collect();
        if !entries.is_empty() {
            self.broadcast(&play::PlayerInfoLatency(&entries));
        }
    }

    fn time_packet(&self) -> smallvec::SmallVec<[(i32, i64, f32, f32); 4]> {
        let advance = self.world.game_rules().advance_time();
        self.world
            .clocks()
            .iter()
            .enumerate()
            .map(|(id, clock)| {
                (
                    id as i32,
                    clock.total_ticks,
                    clock.partial_tick,
                    clock.effective_rate(advance),
                )
            })
            .collect()
    }

    pub(super) fn broadcast_clock(&self, clock_id: u32) {
        self.broadcast_clock_at(clock_id, self.world.game_time());
    }

    fn broadcast_clock_at(&self, clock_id: u32, game_time: i64) {
        let clock = self.world.clock(clock_id);
        let rate = clock.effective_rate(self.world.game_rules().advance_time());
        let entry = [(clock_id as i32, clock.total_ticks, clock.partial_tick, rate)];
        self.broadcast(&play::SetTime {
            game_time,
            clocks: &entry,
        });
    }

    fn send_time(&self, player: &Player) {
        let clocks = self.time_packet();
        player.send(&play::SetTime {
            game_time: self.world.game_time(),
            clocks: &clocks,
        });
    }

    /// Updates a game rule on the level and notifies clients of any rule with
    /// immediate client-side effects across every open dimension.
    pub(super) fn apply_game_rule(
        &mut self,
        rule: &glowberry_anvil::RuleDef,
        value: glowberry_anvil::RuleValue,
    ) {
        self.world.set_game_rule(rule, value);
        #[cfg(not(target_arch = "wasm32"))]
        self.notices
            .send_with("gamerules/updated", || management::game_rule(rule, value));
        match (rule.name, value) {
            ("spectators_generate_chunks", _) => self.refresh_player_areas(),
            ("advance_time", _) => self.broadcast_time(),
            ("reduced_debug_info", glowberry_anvil::RuleValue::Bool(reduced)) => {
                let event = if reduced { 22 } else { 23 };
                for player in self.all_players() {
                    player.send(&play::EntityEvent {
                        entity_id: player.entity_id,
                        event,
                    });
                }
            }
            ("immediate_respawn", glowberry_anvil::RuleValue::Bool(immediate)) => {
                self.broadcast(&play::GameEvent {
                    kind: play::GameEventKind::ImmediateRespawn,
                    param: if immediate { 1.0 } else { 0.0 },
                });
            }
            ("limited_crafting", glowberry_anvil::RuleValue::Bool(limited)) => {
                for player in self.all_players_mut() {
                    player.inventory.recipe_book_mut().limited = limited;
                }
                self.broadcast(&play::GameEvent {
                    kind: play::GameEventKind::LimitedCrafting,
                    param: if limited { 1.0 } else { 0.0 },
                });
            }
            ("locator_bar", _) => self.track_waypoints(),
            _ => {}
        }
    }

    fn send_game_rule_values(&self, index: usize) {
        let rules = self.world.game_rules();
        let values: Vec<(&str, String)> = glowberry_anvil::VANILLA_RULES
            .iter()
            .filter(|rule| rule.enabled(|feature| self.world.has_feature(feature)))
            .map(|rule| (rule.id, rules.get(rule).to_string()))
            .collect();
        self.players[index].send(&play::GameRuleValues(&values));
    }

    fn handle_set_game_rule(&mut self, index: usize, entries: Vec<(String, String)>) {
        let player = &self.players[index];
        if self.commands.permission(&self.shared, player.uuid) < 2 {
            warn!(
                player = %player.name,
                "player tried to set game rule values without required permissions"
            );
            return;
        }
        for (key, raw_value) in entries {
            let Some(rule) = glowberry_anvil::gamerules::find_rule(&key) else {
                warn!(key, "Received request to set unknown game rule");
                continue;
            };
            let Some(value) = rule.parse(&raw_value) else {
                continue;
            };
            self.apply_game_rule(rule, value);
            let text = Text::translate(
                "commands.gamerule.set",
                [rule.name.to_owned().into(), value.to_string().into()],
            );
            let body = encode(&play::SystemChat {
                text: &text,
                overlay: false,
            });
            let admin = self.shared.admin.read().expect("admin lock poisoned");
            for viewer in self.all_players() {
                if admin.is_operator(viewer.uuid) {
                    viewer.send_bytes(body.clone());
                }
            }
        }
    }

    fn broadcast_time(&self) {
        let clocks = self.time_packet();
        self.broadcast(&play::SetTime {
            game_time: self.world.game_time(),
            clocks: &clocks,
        });
    }

    fn apply_time_weather(&self, step: crate::world::TimeWeatherStep) {
        use play::GameEventKind::{RainLevelChange, StartRaining, StopRaining, ThunderLevelChange};
        let send = |kind, param| {
            let event = play::GameEvent { kind, param };
            self.broadcast_in(Dimension::Overworld, &event);
            for &level in &self.levels[3..] {
                if level.environment() == Dimension::Overworld {
                    self.broadcast_in(level, &event);
                }
            }
        };
        if let Some(level) = step.rain_level {
            send(RainLevelChange, level);
        }
        if let Some(level) = step.thunder_level {
            send(ThunderLevelChange, level);
        }
        // The transition resends both levels after the start/stop event,
        // even when their individual deltas just went out.
        if let Some(raining) = step.raining_changed {
            send(if raining { StartRaining } else { StopRaining }, 0.0);
            send(RainLevelChange, self.world.rain_level());
            send(ThunderLevelChange, self.world.thunder_level());
        }
    }

    fn send_difficulty(&self) {
        self.broadcast(&play::ChangeDifficulty {
            difficulty: self.world.difficulty() as u8,
            locked: self.world.difficulty_locked(),
        });
    }

    fn change_difficulty(&mut self, target: glowberry_anvil::Difficulty) {
        self.world.set_difficulty(target);
        self.difficulty_changed();
        self.send_difficulty();
    }

    fn set_sneaking(&mut self, index: usize, sneaking: bool) {
        let player = &mut self.players[index];
        if player.sneaking != sneaking {
            player.sneaking = sneaking;
            self.fit_stance(index);
            self.sync_player_use(index);
        }
    }

    fn handle_packet(&mut self, index: usize, packet: play::Serverbound) {
        match packet {
            play::Serverbound::ClientTickEnd => {
                self.players[index].motion.end_client_tick();
                return;
            }
            play::Serverbound::MovePlayer(movement) => {
                if movement.position.is_some() && !self.record_position_packet(index) {
                    return;
                }
                if !self.players[index].credits_pending {
                    self.move_player(index, movement);
                }
                return;
            }
            _ => {}
        }
        let player = &mut self.players[index];
        if packet.is_activity() {
            player.last_active = Instant::now();
        }
        if player.credits_pending {
            match packet {
                play::Serverbound::ClientCommand(play::ClientCommand::Respawn) => {
                    self.finish_end_credits(index);
                    return;
                }
                play::Serverbound::PingRequest(_)
                | play::Serverbound::KeepAlive(_)
                | play::Serverbound::ChunkBatchReceived { .. } => {}
                _ => return,
            }
        }
        match packet {
            play::Serverbound::AcceptTeleportation(id) => {
                if player.awaiting_teleport == Some(id) {
                    player.awaiting_teleport = None;
                    player.changing_dimension = false;
                    if std::mem::take(&mut player.teleport_clears_ground) {
                        player.on_ground = false;
                    }
                }
            }
            // Handled before the credits filter above.
            play::Serverbound::ClientTickEnd | play::Serverbound::MovePlayer(_) => {}
            play::Serverbound::DebugSubscriptions(subscriptions) => {
                self.subscribe_chart(index, subscriptions);
            }
            play::Serverbound::PingRequest(id) => player.send(&play::PongResponse(id)),
            play::Serverbound::KeepAlive(id) => {
                if player.keep_alive_pending == Some(id) {
                    player.keep_alive_pending = None;
                    // The reply only updates the stored value. Vanilla
                    // publishes latencies on a timer, not per reply.
                    let sample_ms = (Instant::now() - player.keep_alive_sent).as_millis() as i32;
                    player.latency_ms = smoothed_latency(player.latency_ms, sample_ms);
                } else {
                    let conn = player.conn;
                    self.leave(conn, Some(Text::plain("Invalid keepalive reply")));
                }
            }
            play::Serverbound::ChunkBatchReceived { chunks_per_tick } => {
                let chunks = &mut player.chunks;
                chunks.batches_in_flight = chunks.batches_in_flight.saturating_sub(1);
                chunks.chunks_per_tick = if chunks_per_tick.is_finite() {
                    chunks_per_tick.clamp(0.01, 64.0)
                } else {
                    0.01
                };
            }
            play::Serverbound::ClientInformation(info) => {
                let old = std::mem::replace(&mut player.client, info);
                if let Some(data) = player.entity_data_since(&old) {
                    let id = player.entity_id;
                    self.broadcast_player(id, data);
                }
                let center = self.players[index].view.center;
                let view = self.view_for(center, info.view_distance);
                self.set_view(index, view);
                if info.listed != old.listed {
                    self.publish_players();
                }
            }
            play::Serverbound::Chat(input) => {
                self.chat_input(index, &input.text, false, Some(&input))
            }
            play::Serverbound::ChatCommand(command) => self.chat_input(index, &command, true, None),
            play::Serverbound::SignedCommand(input) => {
                self.chat_input(index, &input.text, true, Some(&input))
            }
            play::Serverbound::ChatSession(session) => self.session_update(index, *session),
            play::Serverbound::ChatAck(offset) => self.chat_ack(index, offset),
            play::Serverbound::CommandSuggestion { id, command } => {
                commands::complete(self, index, id, &command);
            }
            play::Serverbound::PlayerLoaded => self.players[index].spawn_protection = 0,
            play::Serverbound::SetCreativeModeSlot(set) => {
                let dropping = set.slot < 0;
                if player.game_mode != GameMode::Creative
                    || (dropping && player.creative_drop_spam >= CREATIVE_DROP_SPAM_LIMIT)
                {
                    return;
                }
                let Player { inventory, out, .. } = player;
                let before = inventory.worn();
                if !inventory.set_creative(set.slot, set.item, &mut Player::sink(out)) {
                    debug!(slot = set.slot, "ignored creative slot");
                    return;
                }
                if dropping {
                    player.creative_drop_spam += SPAM_COST;
                }
                self.wardrobe_events(index, before);
                self.throw_from_inventory(index);
            }
            play::Serverbound::SetCommandMinecart {
                entity,
                command,
                track_output,
            } => self.edit_command_cart(index, entity, &command, track_output),
            play::Serverbound::SetCommandBlock(edit) => self.edit_command_block(index, edit),
            play::Serverbound::SetStructureBlock(edit) => self.edit_structure_block(index, &edit),
            play::Serverbound::TagQuery {
                transaction,
                target,
            } => self.answer_query(index, transaction, target),
            play::Serverbound::TestInstance(edit) => {
                commands::structures::instances::edit(self, index, *edit)
            }
            play::Serverbound::SetTestBlock { pos, mode, message } => {
                self.edit_test_block(index, pos, mode, message)
            }
            play::Serverbound::SetJigsawBlock(edit) => self.edit_jigsaw_block(index, *edit),
            play::Serverbound::JigsawGenerate(ask) => self.generate_jigsaw(index, ask),
            play::Serverbound::SignUpdate { pos, lines, front } => {
                self.finish_sign(index, pos, front, *lines)
            }
            play::Serverbound::EditBook { slot, pages, title } => {
                self.edit_book(index, slot, pages, title)
            }
            play::Serverbound::RenameItem(name) => {
                self.rename_item(index, &name);
            }
            play::Serverbound::SetBeacon(powers) => self.select_beacon(index, powers),
            play::Serverbound::SelectTrade(trade) => self.select_trade(index, trade),
            play::Serverbound::ContainerSlotStateChanged {
                slot,
                container_id,
                enabled,
            } => self.set_crafter_slot(index, container_id, slot, enabled),
            play::Serverbound::ContainerButtonClick {
                container_id,
                button,
            } => {
                self.workstation_button(index, container_id, button);
            }
            play::Serverbound::SelectBundle { slot, index } => {
                if let Some(menu) = &mut player.open_container {
                    menu.sync.select_bundle(slot, index);
                } else {
                    player.inventory.sync.select_bundle(slot, index);
                }
            }
            play::Serverbound::ContainerClick(_) if player.game_mode == GameMode::Spectator => {
                let mut send = Player::sink(&player.out);
                if let Some(container) = &mut player.open_container {
                    if let Some(id) = container.vehicle_id() {
                        if let Some(slot) = self.entities.by_id(id) {
                            if slot.is_mob() {
                                container.send_all(
                                    &player.inventory,
                                    &MountMenu::read(self.entities.mob(slot)),
                                    &mut send,
                                );
                            } else {
                                container.send_all(
                                    &player.inventory,
                                    self.entities.cargo(slot),
                                    &mut send,
                                );
                            }
                        }
                    } else {
                        container.send_all(&player.inventory, &self.world, &mut send);
                    }
                } else {
                    player.inventory.send_all(&mut send);
                }
            }
            play::Serverbound::ContainerClick(click) => {
                let trader_ok = self.trader_in_reach(index);
                let vehicle = self.menu_vehicle(index);
                let mut changed_mount = None;
                let player = &mut self.players[index];
                let valid = player.menu_valid(&self.world);
                let before = player.inventory.worn();
                let (result, workstation_use) = if let Some(container) =
                    player.open_container.as_mut()
                    && click.container_id == container.id()
                {
                    if let ContainerKind::Workstation(station) = &mut container.kind {
                        station.available_levels = player.experience.level;
                    }
                    let eligible = match container.kind {
                        ContainerKind::Workstation(_)
                        | ContainerKind::Storage { .. }
                        | ContainerKind::Furnace { .. } => {
                            !player.vitals.is_dead()
                                && (container.vehicle_id().is_none() || vehicle.is_some())
                                && valid
                        }
                        ContainerKind::Merchant(_) => trader_ok,
                        _ => true,
                    };
                    if eligible {
                        let result = if let Some(slot) = vehicle.filter(|s| s.is_mob()) {
                            let mob = self.entities.mob_mut(slot);
                            let before = ["saddle", "body"].map(|name| mob.equipment(name));
                            let mut menu = MountMenu::read(mob);
                            let result = container.click(
                                &mut player.inventory,
                                &mut menu,
                                &click,
                                &mut Player::sink(&player.out),
                            );
                            if menu.write(mob) {
                                changed_mount = Some((slot, before));
                            }
                            result
                        } else if let Some(slot) = vehicle {
                            container.click(
                                &mut player.inventory,
                                self.entities.cargo_mut(slot),
                                &click,
                                &mut Player::sink(&player.out),
                            )
                        } else {
                            container.click(
                                &mut player.inventory,
                                &mut self.world,
                                &click,
                                &mut Player::sink(&player.out),
                            )
                        };
                        if result.handled {
                            container.update_workstation(
                                player.enchantment_seed,
                                |pos| self.world.block(pos),
                                false,
                                &mut Player::sink(&player.out),
                            );
                        }
                        let used = match &mut container.kind {
                            ContainerKind::Workstation(station) => station.used.take(),
                            _ => None,
                        };
                        (result, used)
                    } else {
                        (Default::default(), None)
                    }
                } else {
                    (
                        player
                            .inventory
                            .click(&click, &mut Player::sink(&player.out)),
                        None,
                    )
                };
                self.wardrobe_events(index, before);
                if let Some((slot, before)) = changed_mount {
                    self.mount_menu_events(slot, before);
                    self.sync_mount_equipment(slot);
                }
                if let Some(sound) = result.sound {
                    self.bundle_sound(index, sound);
                }
                if !result.handled {
                    debug!(
                        slot = click.slot,
                        id = click.container_id,
                        "ignored container click"
                    );
                }
                if let Some(pos) = result.furnace {
                    self.award_smelted(index, pos);
                    self.award_furnace_output(index, pos);
                }
                if let Some(used) = workstation_use {
                    self.finish_workstation(index, used);
                }
                let player = &mut self.players[index];
                if result.empty_craft {
                    player.statistics.empty_craft();
                }
                if let Some((item, count)) = result.output {
                    player
                        .statistics
                        .add(glowberry_data::stat_type::CRAFTED, item.0, count);
                }
                self.menu_criteria(index);
                self.finish_trades(index);
                self.throw_from_inventory(index);
            }
            play::Serverbound::ContainerClose(container_id) => {
                if player
                    .open_container
                    .as_ref()
                    .is_some_and(|c| c.id() == container_id)
                {
                    self.close_open_container(index, false);
                    let Player { inventory, out, .. } = &mut self.players[index];
                    inventory.send_changes(&mut Player::sink(out));
                    self.throw_from_inventory(index);
                } else if container_id == 0 {
                    let Player { inventory, out, .. } = player;
                    inventory.close(&mut Player::sink(out));
                    inventory.send_changes(&mut Player::sink(out));
                    self.throw_from_inventory(index);
                }
            }
            play::Serverbound::PlaceRecipe(packet) => self.place_recipe(index, packet),
            play::Serverbound::RecipeBookChangeSettings(packet) => {
                self.change_book_settings(index, packet);
            }
            play::Serverbound::SeenAdvancements(Some(tab)) => self.select_tab(index, &tab),
            play::Serverbound::SeenAdvancements(None) => {}
            play::Serverbound::RecipeBookSeenRecipe(display) => self.seen_recipe(index, display),
            play::Serverbound::SetCarriedItem(slot) => {
                let old = player.inventory.selected();
                if !player.inventory.select(slot) {
                    warn!(name = %player.name, slot, "tried to select an invalid hotbar slot");
                } else if player.inventory.selected() != old
                    && player.draw.as_ref().is_some_and(|draw| draw.main_hand())
                {
                    self.cancel_bow(index);
                }
            }
            play::Serverbound::PlayerAction(action) => self.player_action(index, action),
            play::Serverbound::UseItemOn(packet) => self.use_item_on(index, packet),
            play::Serverbound::SpectatorAction(target) => {
                if let Some(id) = target {
                    self.aim_camera(index, id);
                }
            }
            play::Serverbound::TeleportToEntity(uuid) => self.spectator_jump(index, uuid),
            play::Serverbound::Attack(id) => {
                if !self.use_knot(index, id, true) {
                    self.attack(index, id);
                }
            }
            play::Serverbound::Punch => {
                player.last_attack = Some(self.ticks);
                self.swing(index, Hand::Main);
            }
            play::Serverbound::Interact {
                entity_id,
                hand,
                location,
                secondary,
            } => {
                self.set_sneaking(index, secondary);
                if !self.use_prop(index, entity_id, hand)
                    && !self.use_stand(index, entity_id, hand, location)
                {
                    self.interact_mob(index, entity_id, hand);
                }
            }
            play::Serverbound::UseItem(packet) => self.use_equipped_item(index, packet),
            play::Serverbound::PickItemFromBlock(packet) => self.pick_block(index, packet),
            // Only players are entities so far, and nothing picks a player.
            play::Serverbound::PickItemFromEntity(_) => {}
            // A dead player keeps their seat and pose until the body is removed.
            play::Serverbound::MoveVehicle(..)
            | play::Serverbound::PaddleBoat(_)
            | play::Serverbound::PlayerCommand(
                play::PlayerCommand::Jump(_)
                | play::PlayerCommand::OpenInventory
                | play::PlayerCommand::StartSprinting
                | play::PlayerCommand::StopSprinting,
            ) if player.vitals.is_dead() => {}
            play::Serverbound::MoveVehicle(report, ground) => {
                self.move_vehicle(index, report, ground)
            }
            play::Serverbound::PaddleBoat(paddles) => self.paddle_boat(index, paddles),
            play::Serverbound::PlayerInput(input) if player.vitals.is_dead() => {
                // Input predicates still see the keys. A dead rider keeps their seat.
                if player.controls.vehicle == 0 {
                    player.controls.input = input;
                }
            }
            play::Serverbound::PlayerInput(input) => {
                player.controls.input = input;
                if player.spawn_protection == 0 {
                    self.set_sneaking(index, input.shift());
                }
                if input.shift() {
                    self.release_camera(index);
                }
            }
            play::Serverbound::PlayerAbilities { flying } => {
                let crouching = player.crouching();
                player.flying = flying && player.may_fly();
                if crouching != player.crouching() {
                    self.fit_stance(index);
                    self.sync_player_use(index);
                }
            }
            play::Serverbound::PlayerCommand(command) => match command {
                play::PlayerCommand::StartGliding => self.start_gliding(index),
                play::PlayerCommand::OpenInventory => self.open_ridden_inventory(index),
                play::PlayerCommand::Jump(strength) => self.charge_jump(index, strength),
                play::PlayerCommand::LeaveBed => self.wake_player(index),
                play::PlayerCommand::StartSprinting => self.set_sprinting(index, true),
                play::PlayerCommand::StopSprinting => self.set_sprinting(index, false),
                _ => {}
            },
            play::Serverbound::ChangeGameMode(mode) => {
                if self.commands.permission(&self.shared, player.uuid) >= 2 {
                    let conn = player.conn;
                    commands::change_game_mode(self, index.into(), mode, [conn]);
                }
            }
            play::Serverbound::LockDifficulty(locked) => {
                if self.commands.permission(&self.shared, player.uuid) >= 2 {
                    self.world.set_difficulty_locked(locked);
                    self.send_difficulty();
                }
            }
            play::Serverbound::ChangeDifficulty(id) => {
                use glowberry_anvil::Difficulty;
                if self.commands.permission(&self.shared, player.uuid) >= 2
                    && !self.world.difficulty_locked()
                    && let Some(&difficulty) = [
                        Difficulty::Peaceful,
                        Difficulty::Easy,
                        Difficulty::Normal,
                        Difficulty::Hard,
                    ]
                    .get(usize::from(id))
                {
                    self.change_difficulty(difficulty);
                }
            }
            play::Serverbound::SetGameRule(entries) => self.handle_set_game_rule(index, entries),
            play::Serverbound::ClientCommand(play::ClientCommand::Respawn) => self.respawn(index),
            play::Serverbound::ClientCommand(play::ClientCommand::RequestStats) => {
                let changes = player.statistics.take_changes();
                player.send(&play::AwardStats(&changes));
            }
            play::Serverbound::ClientCommand(play::ClientCommand::RequestGameRules) => {
                if self.commands.permission(&self.shared, player.uuid) >= 2 {
                    self.send_game_rule_values(index);
                } else {
                    warn!(
                        player = %player.name,
                        "player tried to request game rule values without required permissions"
                    );
                }
            }
            play::Serverbound::CustomPayload { channel, data } => {
                let conn = player.conn;
                self.guest_payload(conn, &channel, &data);
            }
            play::Serverbound::ResourcePack(answer) => {
                #[cfg(not(target_arch = "wasm32"))]
                self.client_reply(index, client::Reply::Pack(answer));
                #[cfg(target_arch = "wasm32")]
                let _ = answer;
            }
            play::Serverbound::CookieResponse(cookie) => {
                #[cfg(not(target_arch = "wasm32"))]
                self.client_reply(index, client::Reply::Cookie(cookie));
                #[cfg(target_arch = "wasm32")]
                let _ = cookie;
            }
            play::Serverbound::ModList => {}
            play::Serverbound::Other(id) => debug!(id, "unhandled play packet"),
        }
    }

    fn teleport_player(
        &mut self,
        index: usize,
        position: [f64; 3],
        rotation: [f32; 2],
        relative: [bool; 5],
    ) {
        self.teleport_player_with(index, position, rotation, relative, 0);
    }

    fn teleport_player_with(
        &mut self,
        index: usize,
        position: [f64; 3],
        rotation: [f32; 2],
        relative: [bool; 5],
        also: i32,
    ) {
        self.unseat_player(index);
        if self.players[index].sleep.bed.is_some() {
            self.leave_bed(index);
            self.sleep_progress(true);
        }
        let player = &mut self.players[index];
        let previous = [player.yaw, player.pitch];
        let delta = std::array::from_fn(|i| {
            position[i] - if relative[i] { player.position[i] } else { 0.0 }
        });
        let angles = std::array::from_fn::<_, 2, _>(|i| {
            commands::wrap_degrees(rotation[i] - if relative[i + 3] { previous[i] } else { 0.0 })
        });
        let relative_flags = relative
            .into_iter()
            .enumerate()
            .fold(0, |flags, (index, set)| flags | (i32::from(set) << index));
        // Relative position also retains the client's velocity along that axis.
        let relative_flags = relative_flags | ((relative_flags & 7) << 5) | also;
        player.send_teleport(delta, angles, relative_flags);
        player.wind_origin = None;
        player.position = position;
        player.last_tick_position = position;
        player.motion.reset_position();
        if player.has_hit_motion() {
            player.peer_impulse(false);
        }
        player.known_movement = [0.0; 3];
        player.yaw = angles[0] + if relative[3] { previous[0] } else { 0.0 };
        player.pitch = (angles[1] + if relative[4] { previous[1] } else { 0.0 }).clamp(-90.0, 90.0);
        player.moved = true;

        let center = ChunkPos::containing(position[0], position[2]);
        if center != player.view.center {
            let view = View {
                center,
                ..player.view
            };
            player.send(&play::SetChunkCacheCenter {
                x: center.x,
                z: center.z,
            });
            self.set_view(index, view);
        }
    }

    /// Notes a block change sequence for next tick's ack. Sequences never
    /// go below 0; vanilla drops a client that sends one.
    fn acknowledge(&mut self, index: usize, sequence: i32) {
        let player = &mut self.players[index];
        if sequence < 0 {
            let conn = player.conn;
            self.leave(conn, Some(Text::plain("Network Protocol Error")));
            return;
        }
        player.ack = Some(player.ack.map_or(sequence, |ack| ack.max(sequence)));
    }

    fn player_action(&mut self, index: usize, action: PlayerAction) {
        let player = &mut self.players[index];
        let spectator = player.game_mode == GameMode::Spectator;
        match action.action {
            PlayerActionKind::StartDestroyBlock
            | PlayerActionKind::ChangeDestroyDirection
            | PlayerActionKind::AbortDestroyBlock
            | PlayerActionKind::StopDestroyBlock => {
                self.dig(index, action);
                self.acknowledge(index, action.sequence);
            }
            PlayerActionKind::DropItem | PlayerActionKind::DropAllItems if !spectator => {
                let all = action.action == PlayerActionKind::DropAllItems;
                let stack = player.inventory.drop_from_hand(all);
                self.drop_from_player(index, stack, false);
            }
            PlayerActionKind::SwapItemWithOffhand if !spectator => {
                player.inventory.swap_hands();
                let stack = player.inventory.off_hand();
                if inventory::equipment_slot(stack) == Some(glowberry_data::EquipmentSlot::Offhand)
                    && let Some(sound) = inventory::equipment::sound(stack)
                {
                    let pos = player.position;
                    self.entity_sound_from(sound.name(), pos, 1., 1., 7);
                }
                self.cancel_bow(index);
            }
            PlayerActionKind::Stab if !spectator => self.jab(index),
            PlayerActionKind::ReleaseUseItem if !spectator => self.release_bow(index),
            PlayerActionKind::CancelUseItem if !spectator => self.cancel_bow(index),
            _ => {}
        }
    }

    /// A right click on a block: place, or nothing. The player always hears
    /// back about the clicked block and the one in front of its face.
    fn use_item_on(&mut self, index: usize, packet: UseItemOn) {
        self.acknowledge(index, packet.sequence);
        if packet.sequence < 0 {
            return;
        }
        let protected = self.spawn_protects(index, packet.hit.pos);
        let (min_y, max_y) = (self.world.min_y(), self.world.max_y());
        let hit = packet.hit;
        let pos = hit.pos;
        let Some(player) = self.players.get_mut(index) else {
            return;
        };
        if !player.actor().can_reach(pos) {
            return;
        }
        let location = hit.location();
        let centre = [pos.x, pos.y, pos.z].map(|c| f64::from(c) + 0.5);
        if !(0..3).all(|i| (location[i] - centre[i]).abs() < 1.0000001) {
            warn!(name = %player.name, ?location, ?pos, "rejected a click too far from its block");
            return;
        }
        player.last_active = Instant::now();
        let player = &*player;
        let too_high = || build_limit_message("build.tooHigh", max_y);
        let mut messages = Vec::new();
        let mut effects_out = Vec::new();
        if pos.y > max_y {
            messages.push(too_high());
        } else if pos.y < min_y {
            messages.push(build_limit_message("build.tooLow", min_y));
        } else if protected {
            messages.push(spawn_protection_message(pos));
        } else if player.awaiting_teleport.is_some() {
            // Vanilla says this too, oddly, when it ignores the click.
            messages.push(too_high());
        }
        let can_use = messages.is_empty() && self.world.border().contains(pos);
        if can_use && player.game_mode == GameMode::Spectator {
            if self.world.command_block(pos).is_none() {
                self.open_menu(index, pos);
            }
            self.show_clicked(index, pos, hit.face);
            return;
        }
        let (index, handled) = if can_use && self.guest.is_some() {
            let conn = player.conn;
            let handled = self.guest_use_block(index, pos, hit.face, packet.hand);
            let Some(index) = self.players.iter().position(|p| p.conn == conn) else {
                return;
            };
            (index, handled)
        } else {
            (index, false)
        };

        if can_use && !handled && self.use_navigation(index, pos, packet.hand) {
            return;
        }
        if can_use && !handled && self.use_vault(index, pos, packet.hand) {
            return;
        }
        if can_use && !handled && self.place_cart(index, pos, packet.hand) {
            return;
        }
        if can_use && !handled && self.tie_fence(index, pos) {
            return;
        }
        if can_use
            && !handled
            && glowberry_data::tags::block::ALL_SIGNS.contains(self.world.block(pos).block().0)
        {
            self.release_sign_editors();
        }
        if index >= self.players.len() {
            return;
        }
        let operator = self.is_builder(index);
        let Game {
            players,
            world,
            entities,
            rules,
            changes,
            ..
        } = self;
        let player = &players[index];
        let actor = Actor {
            operator,
            ..player.actor()
        };
        let item = match packet.hand {
            Hand::Main => actor.main_hand,
            Hand::Off => actor.off_hand,
        };
        let powder_bucket = item.item().name() == "minecraft:powder_snow_bucket";
        let mut placed = None;
        let mut placed_stack = None;
        let mut interaction = None;
        let mut consumed = false;
        let mut pass = false;
        let mut wear = 0;
        if can_use && !handled {
            let obstacles = obstacles(players, entities, pos);
            let before = world.block(pos);
            let mut level =
                BlockWorld::new(world, rules, changes).with_entities(Present { entities, players });
            let result = block::use_item_on(&mut level, &actor, item, packet.hand, hit, &obstacles);
            if let UseResult::Placed(at) = result {
                placed = Some(at);
                placed_stack = item.patch().map(|_| item.clone());
                if powder_bucket {
                    level.play_sound(
                        Some(actor.entity_id),
                        at,
                        "minecraft:item.bucket.empty_powder_snow",
                        1.0,
                        0.8,
                    );
                }
            }
            if !matches!(result, UseResult::Ignored | UseResult::Refused) {
                interaction = Some((before, result));
            }
            consumed = result == UseResult::Consumed;
            pass = result == UseResult::Ignored;
            if let UseResult::WoreTool(cost) | UseResult::BlockWear(cost) = result {
                wear = cost;
            }
            effects_out = level.effects;
            // Vanilla checks the top of the world twice over, and says so twice.
            let placing = !matches!(
                result,
                UseResult::Done | UseResult::BlockWear(_) | UseResult::DefaultAction
            ) && is_placement_attempt(item, world.mob_registry());
            let face = hit.face;
            if placing && face == Direction::Up && pos.y >= max_y {
                messages.extend([too_high(), too_high()]);
            } else if placing && face == Direction::Down && pos.y <= min_y {
                messages.push(build_limit_message("build.tooLow", min_y));
            }
        }
        for text in &messages {
            player.send(&play::SystemChat {
                text,
                overlay: true,
            });
        }
        let held = item.clone();
        if let Some(at) = placed {
            self.furnish_block(at, placed_stack.as_ref(), operator);
            let state = self.world.block(at);
            if glowberry_data::tags::block::ALL_SIGNS.contains(state.block().0) {
                // The editor needs its sign before the normal two click corrections.
                self.players[index].send(&BlockUpdate { pos: at, state });
                self.open_sign(index, at, true);
            }
        }
        self.show_clicked(index, pos, hit.face);
        if let Some((before, result)) = interaction {
            self.players[index].statistics.interaction(&held, result);
            self.block_criteria(index, pos, before, &held, result);
        }
        if wear != 0 {
            self.damage_held_item(index, packet.hand == Hand::Off, wear);
        }
        if consumed {
            self.players[index]
                .inventory
                .consume(packet.hand == Hand::Off, 1);
        }
        if let Some(at) = placed {
            let off_hand = packet.hand == Hand::Off;
            if powder_bucket {
                self.finish_bucket(index, packet.hand, buckets::empty_bucket());
            } else {
                self.players[index].inventory.consume(off_hand, 1);
            }
            self.furnish_structure_block(index, at, placed_stack.as_ref());
        }
        self.apply_effects(effects_out);
        if pass {
            if self.debug_stick(index, pos, packet.hand, false)
                || self.place_wall_entity(index, pos, hit.face, packet.hand)
                || self.place_cushion(index, hit, packet.hand)
                || self.place_crystal(index, pos, packet.hand)
                || self.place_stand(index, hit, packet.hand)
            {
                return;
            }
            let slot = bows::hand_slot(&self.players[index], packet.hand);
            let held = self.players[index].inventory.slot(slot);
            if self.rules.item_action(held.item()) == Some(block::ItemAction::SpawnEgg) {
                self.use_egg(index, packet.hand, pos, Some(hit.face));
                return;
            }
            let item = held.item().name();
            if item == crate::entity::projectile::ROCKET.name {
                use crate::block::DirectionExt;
                let normal = hit.face.step();
                self.use_rocket(
                    index,
                    packet.hand,
                    Some(std::array::from_fn(|i| {
                        location[i] + f64::from(normal[i]) * 0.15
                    })),
                );
            } else if item == "minecraft:brush" {
                self.start_brush(index, packet.hand, slot);
            }
            // Eating starts on the separate use packet after a block passes.
        }
    }

    /// Sends a player the block they clicked and the one beyond, in case
    /// their client guessed wrong.
    fn show_clicked(&mut self, index: usize, pos: BlockPos, face: Direction) {
        for pos in [pos, block::relative(pos, face)] {
            let state = self.world.block(pos);
            self.players[index].send(&BlockUpdate { pos, state });
        }
    }

    /// Pick block: the block's item into the hand, from the inventory or
    /// out of nowhere.
    fn pick_block(&mut self, index: usize, packet: PickItemFromBlock) {
        let player = &self.players[index];
        if !player.actor().can_reach(packet.pos) {
            return;
        }
        if self.world.loaded(ChunkPos::of_block(packet.pos)).is_none() {
            return;
        }
        let item = self.world.block(packet.pos).block().as_item();
        let mut stack = ItemStack::new(item, 1, None);
        if stack.is_empty() {
            return;
        }
        // Only these bring their data along so far. Vanilla gives a command
        // block's to anyone in creative too, which shows them the command.
        if packet.include_data && player.game_mode == GameMode::Creative {
            stack = self.copy_structure_block(packet.pos, stack);
            if self.is_builder(index) {
                stack = self.copy_command_block(packet.pos, stack);
            }
        }
        let player = &mut self.players[index];
        let selected = player.inventory.pick(stack);
        player.send(&SetHeldSlot(selected as i32));
        let Player { inventory, out, .. } = player;
        inventory.send_changes(&mut Player::sink(out));
    }

    /// Sends this tick's block changes to everyone with the chunk. Their
    /// light settled and went out earlier in the tick, so it arrives first,
    /// as in vanilla.
    fn send_block_changes(&mut self) {
        for pos in std::mem::take(&mut self.world.removed_beacons) {
            self.power_sound(pos, "minecraft:block.beacon.deactivate");
        }
        // Vanilla flushes block changes before player use. A stroke appears
        // in the next batch, whereas scheduled decay appears in this one.
        let batch = std::mem::take(&mut self.changes.chunks);
        if let Some(pos) = self.changes.take_dropped() {
            warn!(
                "one block change set off more than max-chained-neighbor-updates allows. Skipped \
                 the rest, starting at {}, {}, {}",
                pos.x, pos.y, pos.z
            );
        }
        for pos in self.world.brush_previews.drain(..) {
            self.changes.record(pos, true);
        }
        for (pos, changed) in batch {
            if self.world.loaded(pos).is_none() {
                continue;
            }
            let viewers: Vec<&Player> = self
                .players
                .iter()
                .filter(|p| p.chunks.sent.contains(&pos))
                .collect();
            if viewers.is_empty() {
                continue;
            }
            let mut bodies = Vec::new();
            let mut changed = changed.into_iter().peekable();
            while let Some((section_y, first)) = changed.next() {
                let mut section = vec![first];
                while let Some((_, rel)) = changed.next_if(|&(y, _)| y == section_y) {
                    section.push(rel);
                }
                let block_at = |rel: u16| {
                    let (x, z, y) = (
                        i32::from(rel >> 8),
                        i32::from(rel >> 4 & 15),
                        i32::from(rel & 15),
                    );
                    BlockPos::new(pos.x * 16 + x, section_y * 16 + y, pos.z * 16 + z)
                };
                if let [rel] = section[..] {
                    let at = block_at(rel);
                    let state = self.world.block(at);
                    bodies.push(encode(&BlockUpdate { pos: at, state }));
                    if state.block().data().block_entity_type().is_some()
                        && let Some(update) = self.block_entity_packet(at)
                    {
                        bodies.push(update);
                    }
                } else {
                    let states: Vec<_> = section
                        .iter()
                        .map(|&rel| (rel, self.world.block(block_at(rel))))
                        .collect();
                    bodies.push(encode(&SectionBlocksUpdate {
                        section: [pos.x, section_y, pos.z],
                        changes: &states,
                    }));
                    for (rel, state) in states {
                        if state.block().data().block_entity_type().is_some()
                            && let Some(update) = self.block_entity_packet(block_at(rel))
                        {
                            bodies.push(update);
                        }
                    }
                }
            }
            for viewer in viewers {
                bodies
                    .iter()
                    .for_each(|body| viewer.send_bytes(body.clone()));
            }
        }
    }

    fn update_view_centre(&mut self, index: usize) {
        let player = &mut self.players[index];
        let center = ChunkPos::containing(player.position[0], player.position[2]);
        if center != player.view.center {
            let view = View {
                center,
                ..player.view
            };
            player.send(&play::SetChunkCacheCenter {
                x: center.x,
                z: center.z,
            });
            self.set_view(index, view);
        }
    }

    /// Fits everyone's view to a new `view-distance`.
    #[cfg(not(target_arch = "wasm32"))]
    fn view_distance_changed(&mut self) {
        self.refresh_player_areas();
        let distance = self.shared.config.view_distance.get();
        self.broadcast(&play::SetChunkCacheRadius(distance.into()));
        let here = self.dimension();
        for &dimension in self.levels {
            if self.is_open(dimension) {
                self.enter(dimension);
                for index in 0..self.players.len() {
                    let player = &self.players[index];
                    let view = self.view_for(player.view.center, player.client.view_distance);
                    self.set_view(index, view);
                }
            }
        }
        self.enter(here);
    }

    fn set_view(&mut self, index: usize, view: View) {
        let player = &mut self.players[index];
        if view == player.view {
            return;
        }
        player.request_area = true;
        let previous = std::mem::replace(&mut player.view, view);
        self.views_changed = true;
        self.retire_view |= !view.contains(previous.center);
        for pos in player.chunks.update(previous, view) {
            player.send(&play::ForgetLevelChunk { x: pos.x, z: pos.z });
        }
    }

    /// Counts work between ticks separately for the client's chart.
    fn record_tick(&mut self, tick: Duration, tasks: Duration) {
        self.send_chart(tick, tasks);
        let took = tick + tasks;
        self.tick_times.record(took);
        commands::diagnostics::record(self, took);
        if !self.shared.config.tab_stats {
            return;
        }
        // Jitter can't show more than the server aims for.
        let most = if self.pace.sprinting() {
            f64::INFINITY
        } else {
            f64::from(self.pace.rate())
        };
        let stats = self
            .tab_stats
            .get_or_insert_with(|| stats::TabStats::new(&self.world));
        if let Some(footer) = stats.record(took, &self.world, most) {
            self.broadcast(&play::TabList {
                header: &Text::plain(""),
                footer: &footer,
            });
        }
    }

    /// Retire the old chunks before advancing time. Hopper cooldowns are
    /// stored as deadlines until the chunk leaves the world.
    fn retire_old_view(&mut self) {
        if std::mem::take(&mut self.retire_view) {
            self.unload_chunks();
        }
    }

    fn tick(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.filtered();
        #[cfg(feature = "plugins")]
        if self.plugin_reload.is_some() {
            self.finish_plugin_reload();
        }
        self.ticks += 1;
        tables::refill();
        if self.guest.is_some() {
            self.guest_tick_start();
        }
        // Vanilla ticks its levels in this order, the overworld first.
        self.enter(Dimension::Overworld);
        self.advance_pace();
        let still = self.pace.is_still();
        if !still {
            commands::functions::tick(self);
        }
        // The time goes out on the server's own count, even in a freeze, after the
        // tick functions and before the game time advances.
        if self.ticks.is_multiple_of(20) {
            self.broadcast(&play::SetTime {
                game_time: self.world.game_time(),
                clocks: &[],
            });
        }
        if self.ticks.is_multiple_of(LATENCY_UPDATE_TICKS) {
            self.broadcast_latencies();
        }
        self.retire_old_view();
        if still {
            self.world.stand_still();
        } else {
            self.world.tick();
        }
        let time = self.world.game_time();
        for &dimension in self.levels {
            if dimension != Dimension::Overworld {
                if !self.is_open(dimension) {
                    if !still {
                        self.world.tick_border(dimension, time);
                    }
                    continue;
                }
                self.enter(dimension);
                self.retire_old_view();
                if still {
                    self.world.stand_still();
                } else {
                    self.world.tick_at(time);
                }
            }
            self.tick_dimension();
            if self.guest.is_some() {
                self.finish_guest_transfers();
            }
            // A join can leave the game thread in the newcomer's dimension.
            self.enter(dimension);
            self.finish_dimension_tick();
            commands::functions::run_rewards(self);
        }
        self.finish_maps();
        self.run_later();
        self.run_crossings();
        self.run_travels();
        if self.guest.is_some() {
            self.guest_tick_end();
        }
        self.pace.stepping = false;
        if self.ticks >= self.next_autosave {
            self.next_autosave = self.ticks + self.autosave_ticks();
            if self.autosave {
                self.save();
            }
        }
        self.enter(Dimension::Overworld);
        self.close_idle_dimensions();
        if self.status_at.elapsed() >= STATUS_INTERVAL {
            self.status_at = Instant::now();
            let (chunks, entities) = self.totals();
            // The minute before this tick, at the normal rate.
            let times = self.tick_times.summary();
            info!(
                players = self.online(),
                chunks,
                entities,
                rss_mib = crate::rss_bytes().map(|b| b / (1024 * 1024)),
                mspt_mean = times.mean,
                mspt_p95 = times.p95,
                mspt_max = times.worst,
                "status"
            );
        }
    }

    /// One tick of the dimension the game thread is in, after its chunks
    /// have been installed.
    fn tick_dimension(&mut self) {
        self.world.forced.advance_loaded_condition();
        let still = self.pace.is_still();
        self.install_entities();
        self.finish_map_trades();
        let cast = tables::Cast::around(&self.players, &self.entities);
        for (pos, storage) in self.world.finish_map_chests(cast) {
            for stack in storage.into_items() {
                self.spawn_block_drop(pos, stack);
            }
        }
        for i in 0..self.players.len() {
            self.settle_rewards(i);
            if let Some(pos) = self.players[i].waiting_chest.take()
                && self.players[i].actor().can_reach(pos)
                && self.players[i].open_container.is_none()
                && !self.players[i].vitals.is_dead()
            {
                self.open_storage(i, pos, self.world.block(pos));
            }
        }
        if self.dimension() == Dimension::Overworld {
            // Vanilla skips the night after the clocks and weather advance.
            let step = if still {
                crate::world::TimeWeatherStep::default()
            } else {
                self.world.step_time_and_weather()
            };
            self.skip_night();
            self.apply_time_weather(step);
            #[cfg(unix)]
            if self.world.take_disk_warning() {
                let warning = encode(&play::LowDiskSpaceWarning);
                let admin = self.shared.admin.read().expect("admin lock poisoned");
                for player in self.all_players().filter(|p| admin.is_operator(p.uuid)) {
                    player.send_bytes(warning.clone());
                }
            }
            self.finish_joins();
            self.enter(Dimension::Overworld);
            if !still {
                commands::functions::run_scheduled(self);
            }
        } else if self.world.has_weather() {
            self.skip_night();
        }
        self.send_light_updates();
        // What players did to containers since the last tick.
        self.notify_container_changes();
        if !still {
            self.run_scheduled_ticks();
            self.tick_raids();
            self.spawn_natural_mobs();
            self.run_random_ticks();
            self.run_block_events();
        }
        if self.game_tests.is_some() {
            self.tick_game_tests(still);
        }
        let prev_cramming = self.cramming_limit.replace(
            self.world
                .game_rules()
                .get_int("minecraft:max_entity_cramming", 24),
        );
        if still {
            self.tick_player_mounts();
        } else {
            self.tick_fight();
            self.tick_entities();
            self.tick_lightning();
        }
        let mut pushes = push::PlayerPushes::default();
        for player in &mut self.players {
            player.warnings.tick();
        }
        for i in 0..self.players.len() {
            if self.players[i].credits_pending {
                continue;
            }
            self.world.blame(self.players[i].cause());
            self.tick_combat(i);
            self.players[i].tick_statistics(&self.entities);
            self.tick_sleep(i);
            self.tick_digging(i);
            self.tick_player_suffocation(i);
            self.tick_player_effects(i);
            self.tick_movement(i);
            self.tick_vitals(i);
            self.tick_player_use(i);
            self.tick_player_projectiles(i);
            if self.players[i].game_mode == GameMode::Spectator {
                if self.players[i].camera.is_some() {
                    self.follow_camera(i);
                }
            } else {
                self.tick_player_contact(i);
            }
            self.collect_player_pushes(i, &mut pushes);
            self.tick_player_footing(i);
            self.tick_player_bubbles(i);
            self.tick_portal(i);
            self.pick_up_items(i);
            self.pick_up_arrows(i);
        }
        self.world.blame(Cause::default());
        self.praise_sneaks();
        self.cramming_limit = prev_cramming;
        self.pick_up_orbs();
        self.step_on_plates();
        self.sync_entities();
        self.apply_player_pushes(pushes);
        self.sweep_entities();
        if !still {
            self.tick_block_entities();
        }

        self.sync_peers();
        self.release_sign_editors();
        self.send_block_changes();
        // Validate and sync open containers before syncing player inventories.
        for i in 0..self.players.len() {
            let valid = self.trader_in_reach(i)
                && self.players[i].open_container.as_ref().is_none_or(|c| {
                    let world = &self.world;
                    (c.vehicle_id().is_none() || self.menu_vehicle(i).is_some())
                        && c.still_valid(&self.players[i].actor(), world)
                });
            if !valid {
                self.close_open_container(i, true);
                self.throw_from_inventory(i);
            }
        }
        for index in 0..self.players.len() {
            self.tick_advancements(index, false);
        }
        // Then each player's own bookkeeping: acks, recipe unlocks and
        // inventory changes. Unlocks go out before the slots that caused
        // them, as vanilla's slot listener runs first.
        let world = &mut self.world;
        for player in &mut self.players {
            if let Some(sequence) = player.ack.take() {
                player.send(&BlockChangedAck(sequence));
            }
            player.tick_navigation(world);
            let Player {
                inventory,
                open_container,
                out,
                ..
            } = player;
            if let Some(container) = open_container.as_mut() {
                if let Some(id) = container.vehicle_id() {
                    if let Some(slot) = self.entities.by_id(id) {
                        if slot.is_mob() {
                            container.send_changes(
                                inventory,
                                &MountMenu::read(self.entities.mob(slot)),
                                &mut Player::sink(out),
                            );
                        } else {
                            container.send_changes(
                                inventory,
                                self.entities.cargo(slot),
                                &mut Player::sink(out),
                            );
                        }
                    }
                } else {
                    container.refresh_map(inventory, world);
                    container.send_changes(inventory, world, &mut Player::sink(out));
                }
            } else {
                inventory.send_changes(&mut Player::sink(out));
            }
        }
        self.finish_combat_tick();
    }

    /// The end of a dimension's tick: chunk sending, keep-alives, unloading
    /// and the next chunks of a save under way.
    fn finish_dimension_tick(&mut self) {
        self.send_debug_events();
        self.flush_scores();
        self.track_waypoints();
        let exits = self.entities.portal_exits.len();
        self.entities
            .portal_exits
            .retain(|&(_, expires)| expires > self.ticks);
        let held = self.entities.pearl_holds.len();
        if held != 0 && self.pace.paused() {
            // Game time stands still, so the normal expiry would never release these chunks.
            self.entities.pearl_holds = Vec::new();
        } else if held != 0 {
            let now = self.world.game_time();
            self.entities
                .pearl_holds
                .retain(|&(_, expires)| expires > now);
        }
        self.views_changed |=
            exits != self.entities.portal_exits.len() || held != self.entities.pearl_holds.len();
        let fight = self.fight_view();
        // Only one dolphin's search is out at a time.
        let guide = self.entities.guides.values().find_map(Guide::load_view);
        if self.entities.guide_view != guide {
            self.entities.guide_view = guide;
            self.views_changed = true;
        }
        let changed = std::mem::take(&mut self.views_changed) | self.world.forced.is_stale();
        if self.world.plan_forced_loads() || changed {
            // Updating player views cancels pending loads outside them. Keep
            // the chunks needed by pearls, cartographers and dolphins too.
            let pearls = self
                .entities
                .player_pearls()
                .map(|p| pearls::Ticket::new(p).load_view());
            let spectators = self.spectators_generate_chunks();
            let area = self.player_area();
            let players = self
                .players
                .iter()
                .filter(|player| player.loads_chunks(spectators))
                .map(|player| (player.conn, player.view));
            let mut views: Vec<_> = players.clone().map(|(_, view)| view).collect();
            let count = views.len();
            views.extend(pearls.chain(self.entities.exit_views()).chain(fight));
            views.extend(
                self.game_tests
                    .iter()
                    .flat_map(|batch| batch.views(self.dimension())),
            );
            if changed {
                let loads = views.len();
                views.extend(
                    self.entities
                        .pearl_holds
                        .iter()
                        .map(|&(center, _)| View { center, radius: 0 }),
                );
                self.world
                    .forced
                    .refresh_players(area, players, &views[count..]);
                views.truncate(loads);
            }
            let maps = self
                .trade_draws
                .iter()
                .filter(|draw| draw.dimension == self.dimension())
                .filter_map(|draw| draw.load_view());
            // IO-only views protect pending reads without promoting a waiting ring.
            let other = maps
                .chain(self.later.iter().flat_map(|c| c.views(self.dimension())))
                .chain(self.joining_views())
                .chain(guide)
                .chain(self.world.chest_views());
            views.extend(other);
            for view in &mut views[..count] {
                // Cover two diagonal steps for IO cancellation only: the
                // sent border and any neighbours its scheduled ticks need.
                let radius = view.radius + 3;
                *view = area.cover(*view);
                view.radius = view.radius.max(radius);
            }
            views.extend(self.world.forced.load_views());
            self.world.set_views(views);
        }
        self.world.request_forced();
        let unload = held != self.entities.pearl_holds.len() || self.ticks.is_multiple_of(20);
        self.world.request_border_neighbours(changed || unload);
        // No chunk changes between players. Release our references before unloading.
        let mut shared = Vec::new();
        for i in 0..self.players.len() {
            self.send_chunks(i, &mut shared);
        }
        drop(shared);
        let retry = std::mem::take(&mut self.world.forced.retry_areas);
        if changed || retry {
            let area = self.player_area();
            let spectators = self.spectators_generate_chunks();
            let mut batch = self.world.chunk_batch(true);
            for player in &mut self.players {
                if (std::mem::take(&mut player.request_area) || retry)
                    && player.loads_chunks(spectators)
                    && area.cover(player.view) != player.view
                {
                    for pos in area.extra(player.view) {
                        batch.chunk(pos);
                    }
                }
            }
        }
        self.send_debug_values();

        let now = Instant::now();
        let mut timed_out = Vec::new();
        let idle = u64::try_from(self.shared.config.player_idle_timeout.get()).unwrap_or(0);
        let idle = Duration::from_secs(idle * 60);
        for player in &mut self.players {
            player.command_spam = (player.command_spam - 1).max(0);
            player.chat_spam = (player.chat_spam - 1).max(0);
            player.creative_drop_spam = player.creative_drop_spam.saturating_sub(1);
            if player.floating_too_long(self.shared.config.allow_flight.get()) {
                timed_out.push((player.conn, "multiplayer.disconnect.flying"));
                continue;
            }
            if !idle.is_zero() && now - player.last_active > idle {
                timed_out.push((player.conn, "multiplayer.disconnect.idling"));
                continue;
            }
            if now - player.keep_alive_sent < KEEP_ALIVE_INTERVAL {
                continue;
            }
            if player.keep_alive_pending.is_some() {
                timed_out.push((player.conn, "disconnect.timeout"));
            } else {
                let id = (now - self.started).as_millis() as i64;
                player.keep_alive_pending = Some(id);
                player.keep_alive_sent = now;
                player.send(&play::KeepAlive(id));
            }
        }
        for (conn, reason) in timed_out {
            self.leave(conn, Some(kick(reason)));
        }

        if unload {
            self.unload_chunks();
        }
        self.world.continue_save();
    }

    /// Begins a save of the whole game as it stands: every open dimension's
    /// players, entities and changed chunks, then the level's own files.
    /// Called between ticks, or once a tick's dimensions have all run, so
    /// what reaches the disk is one moment of the game. Players, entities
    /// and the level's files are handed over now; the chunks follow a few
    /// a tick, each as it stands now (see `world/chunks.rs`).
    pub(crate) fn save(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.saved_in_pause();
        self.notices.send("server/saving");
        self.saving = true;
        let here = self.dimension();
        for &dimension in self.levels {
            if self.is_open(dimension) {
                self.enter(dimension);
                self.flush_scores();
                for index in 0..self.players.len() {
                    self.settle_now(index);
                }
                self.save_players();
            }
        }
        // A later player's spare can belong in an earlier dimension.
        for &dimension in self.levels {
            if self.is_open(dimension) {
                self.enter(dimension);
                // As after a reload, a fed dolphin looks for its landmark anew.
                self.entities.guides.clear();
                self.save_entities();
                self.world.begin_save();
            }
        }
        self.entities_saved();
        self.world.save_level_files();
        self.enter(here);
    }

    /// As [`Self::save`], and waits until the save is on disk: every
    /// chunk, entity and player of every open dimension and the level's
    /// files. Vanilla's `save-all flush` promises the same, and also stops
    /// its server thread until the writes are through. The autosave and a
    /// plain `save-all` never wait like this.
    pub(crate) fn save_and_flush(&mut self) {
        // However long the disk takes, it isn't a hung tick.
        #[cfg(not(target_arch = "wasm32"))]
        self.watch(Watched::end);
        self.save();
        self.flush_dimensions();
        self.drop_left_copies();
        #[cfg(not(target_arch = "wasm32"))]
        self.watch(Watched::begin);
    }

    /// Waits until every dimension has written all it has been sent.
    fn flush_dimensions(&mut self) {
        let here = self.dimension();
        let mut flushed = Vec::new();
        // The overworld retries pending player files. A flush must let
        // the other dimensions finish their handovers before that retry.
        let files_last = !self.parked.is_empty();
        for &dimension in self.levels {
            if files_last && dimension == Dimension::Overworld {
                continue;
            }
            if self.is_open(dimension) {
                self.enter(dimension);
                flushed.push(self.world.flush_save());
            }
        }
        self.enter(here);
        #[cfg(any(test, feature = "embedded"))]
        let embedded = self.world.is_embedded();
        let files = files_last.then_some(()).into_iter().map(|()| {
            self.enter(Dimension::Overworld);
            let done = self.world.flush_save();
            self.enter(here);
            done
        });
        for flushed in flushed.into_iter().chain(files) {
            #[cfg(any(test, feature = "embedded"))]
            if embedded {
                flushed
                    .try_recv()
                    .expect("inline flush must finish before returning");
                continue;
            }
            // A stopped IO thread has logged what it lost.
            #[cfg(not(target_arch = "wasm32"))]
            let _ = flushed.recv();
        }
    }

    /// Light that changed in chunks players already have.
    fn send_light_updates(&mut self) {
        let players = &self.players;
        let updates = self
            .world
            .light_updates(|pos| players.iter().any(|p| p.chunks.on_border(pos)));
        for (pos, packet) in updates {
            for player in players.iter().filter(|p| p.chunks.on_border(pos)) {
                player.send_bytes(packet.clone());
            }
        }
    }

    /// Sends the next batch of chunks if the client is keeping up. Chunks
    /// still loading wait for a later tick; the nearest ready ones go first.
    fn send_chunks(&mut self, index: usize, shared: &mut Vec<(ChunkPos, Bytes)>) {
        let more_players = index + 1 < self.players.len();
        let player = &self.players[index];
        if player.body_gone()
            || player.chunks.pending.is_empty()
            || player.chunks.batches_in_flight >= MAX_BATCHES_IN_FLIGHT
            || !player.out.can_send_bulk()
        {
            return;
        }
        let load = player.game_mode != GameMode::Spectator || self.spectators_generate_chunks();
        let mut batch = self.world.chunk_batch(load);
        let player = &mut self.players[index];
        let Player { chunks, out, .. } = player;
        let count = (chunks.chunks_per_tick.floor() as i32).max(1);
        let mut batch_size = 0;
        let mut i = chunks.pending.len();
        while i > 0 && batch_size < count && out.can_send_bulk() {
            i -= 1;
            let pos = chunks.pending[i];
            if let Some(chunk) = batch.chunk(pos) {
                if batch_size == 0 {
                    out.send(encode(&play::ChunkBatchStart));
                }
                if let Some((_, body)) = shared.iter().find(|(at, _)| *at == pos) {
                    out.send(body.clone());
                } else {
                    let body = encode(&ChunkPacket { pos, chunk });
                    // Bound both the search and the bytes held for disjoint views.
                    if more_players && shared.len() < 32 && body.len() <= 128 * 1024 {
                        shared.push((pos, body.clone()));
                    }
                    out.send(body);
                }
                chunks.sent_chunk(i);
                if let Some(chart) = &mut self.tick_chart
                    && !chunk.block_entities().is_empty()
                {
                    chart.sent_chunk(player.conn, pos);
                }
                batch_size += 1;
            }
        }
        // Ask for the rest too, so the IO thread can work ahead.
        if load {
            for &pos in &chunks.pending[..i] {
                batch.chunk(pos);
            }
        }
        if batch_size != 0 {
            chunks.batches_in_flight += 1;
            out.send(encode(&play::ChunkBatchFinished { batch_size }));
        }
    }
}

/// The boxes a player's new block at or beside `pos` must stay clear of.
fn obstacles(players: &[Player], entities: &Entities, pos: BlockPos) -> Vec<Aabb> {
    let near = Aabb {
        min: [pos.x, pos.y, pos.z].map(|v| f64::from(v) - 1.0),
        max: [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 3.0),
    };
    let mut boxes: Vec<_> = players
        .iter()
        .filter(|player| player.game_mode != GameMode::Spectator)
        .map(Player::hitbox)
        .collect();
    entities.visit_sections(&near, |slot| {
        let bounds = entities.blocks_building(slot);
        boxes.extend(bounds.filter(|bounds| crate::entity::intersects(bounds, &near)));
    });
    boxes
}

/// Sends `level_event`s to players within 64 blocks, and sounds to those
/// in earshot (16 blocks, further for loud ones), except any left out.
/// Block ticks and drops are the caller's: see `Game::apply_effects`.
fn send_effects(players: &[Player], rng: &mut Rng, effects: impl IntoIterator<Item = Effect>) {
    for effect in effects {
        let (except, body, at, range) = match effect {
            Effect::Event { except, event } => {
                let at = [event.pos.x, event.pos.y, event.pos.z].map(f64::from);
                (except, encode(&event), at, 64.0)
            }
            Effect::Sound { except, mut sound } => {
                sound.seed = rng.next_u64() as i64;
                let range = 16.0 * f64::from(sound.volume.max(1.0));
                (except, encode(&sound), sound.position, range)
            }
            Effect::NamedNote { pos, name } => {
                let at = [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5);
                let body = encode(&play::Sound {
                    id: &name,
                    fixed_range: None,
                    source: glowberry_protocol::packets::block::Sound::RECORDS,
                    position: at,
                    volume: 3.,
                    pitch: 1.,
                    seed: rng.next_u64() as i64,
                });
                (None, body, at, 48.)
            }
            Effect::PotInsert(pos) => {
                let at = [
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + 1.2,
                    f64::from(pos.z) + 0.5,
                ];
                let body = encode(&play::LevelParticles {
                    particle_id: StaticRegistry::get("minecraft:particle_type")
                        .unwrap()
                        .id_of("minecraft:dust_plume")
                        .unwrap() as i32,
                    override_limiter: false,
                    always_show: false,
                    uniform: false,
                    position: at,
                    delta: [0.; 3],
                    speed: 0.,
                    count: 7,
                });
                (None, body, at, 32.)
            }
            Effect::Evaporation(pos) => {
                let at = [pos.x, pos.y, pos.z].map(f64::from);
                let body = encode(&play::LevelParticles {
                    particle_id: StaticRegistry::get("minecraft:particle_type")
                        .unwrap()
                        .id_of("minecraft:large_smoke")
                        .unwrap() as i32,
                    override_limiter: false,
                    always_show: false,
                    uniform: true,
                    position: at,
                    delta: [1.; 3],
                    speed: 0.,
                    count: 8,
                });
                (None, body, at, 32.)
            }
            Effect::BlockEvent(event) => {
                let at = [event.pos.x, event.pos.y, event.pos.z].map(f64::from);
                let body = encode(&BlockEvent {
                    pos: event.pos,
                    action: event.kind,
                    param: event.data,
                    block: event.block,
                });
                (None, body, at, 64.0)
            }
            Effect::ScheduleTick { .. }
            | Effect::ScheduleFluid { .. }
            | Effect::Drops { .. }
            | Effect::EntityDrops { .. }
            | Effect::DropItem { .. }
            | Effect::CarvedDrop { .. }
            | Effect::FaceDrop { .. }
            | Effect::LiftEntities { .. }
            | Effect::FallingBlock { .. }
            | Effect::PrimeTnt { .. }
            | Effect::Dispense { .. }
            | Effect::Command { .. }
            | Effect::Structure { .. }
            | Effect::HarvestHive { .. }
            | Effect::OpenMenu { .. }
            | Effect::SwapShelves { .. }
            | Effect::PutBook { .. }
            | Effect::UseSign { .. }
            | Effect::CopperGolem { .. }
            | Effect::BuildWither { .. }
            | Effect::BuildDefender { .. }
            | Effect::Hatch { .. }
            | Effect::UseRespawnBlock { .. }
            | Effect::AwardStat { .. }
            | Effect::CausedEvent { .. }
            | Effect::EatCake { .. }
            | Effect::Shrieked(_)
            | Effect::ChangeHeldItem { .. } => {
                continue;
            }
        };
        for player in players.iter().filter(|p| Some(p.entity_id) != except) {
            let distance_sq: f64 = (0..3).map(|i| (at[i] - player.position[i]).powi(2)).sum();
            if distance_sq < range * range {
                player.send_bytes(body.clone());
            }
        }
    }
}

/// The red "Height limit for building is ..." line above the hotbar.
fn build_limit_message(key: &'static str, limit: i32) -> Text {
    Text::translate(key, [limit.into()]).color("red")
}

fn spawn_protection_message(pos: BlockPos) -> Text {
    let coordinates = format!("{}, {}, {}", pos.x, pos.y, pos.z);
    Text::translate("build.spawn_protection", [coordinates.into()]).color("red")
}

/// Whether the item would have put a block or fluid down: a block item or a
/// full bucket.
fn is_placement_attempt(item: &ItemStack, mobs: &crate::entity::mob::MobRegistry) -> bool {
    if item.is_empty() {
        return false;
    }
    let item = item.item();
    item.placed_block().is_some() || buckets::is_liquid_bucket(item, mobs)
}

#[cfg(test)]
pub(crate) mod tests {
    mod admin;
    mod archaeology;
    mod border;
    mod command_blocks;
    mod cubes;
    mod decor;
    mod displays;
    mod events;
    mod fluids;
    mod footsteps;
    mod gamerules;
    mod mannequins;
    mod offsets;
    mod paintings;
    mod peers;
    mod rivers;
    mod scoreboard;
    mod selectors;
    #[cfg(not(target_arch = "wasm32"))]
    mod settings;
    #[cfg(not(target_arch = "wasm32"))]
    mod signed_chat;
    mod springs;
    mod stands;
    mod status;
    pub(super) mod storage;
    mod streams;
    mod structure_blocks;
    mod surface;
    mod workstations;
    mod writing;
    use super::*;
    use crate::net::{OutboundReceiver, play_channel};
    use entity_chunks::tests::{TestWorld, open_game};

    #[test]
    fn client_chunk_ring_follows_vanilla_at_every_distance() {
        let center = ChunkPos { x: -3, z: 7 };
        for radius in 2..=32 {
            let view = View { center, radius };
            // The probe saw the old rounded view plus its eight neighbours.
            let mut expected = FastSet::default();
            for pos in view.chunks() {
                for x in pos.x - 1..=pos.x + 1 {
                    for z in pos.z - 1..=pos.z + 1 {
                        expected.insert(ChunkPos { x, z });
                    }
                }
            }
            let chunks = ChunkSender::new(view);
            assert_eq!(chunks.pending.len(), expected.len());
            assert!(chunks.pending.iter().all(|pos| expected.remove(pos)));
            for (distance, count) in [(2, 49), (5, 157), (10, 473), (16, 1057), (32, 3725)] {
                if radius == distance {
                    assert_eq!(chunks.pending.len(), count);
                }
            }
        }
    }

    #[test]
    fn client_chunk_ring_tracks_distance_changes_and_border_crossings() {
        let (_dir, mut game, mut packets) = joined_game();
        game.shared.config.view_distance.set(10);
        game.view_distance_changed();
        for (distance, count) in [(2, 49), (5, 157), (10, 473), (32, 473)] {
            game.handle_packet(
                0,
                play::Serverbound::ClientInformation(ClientInformation {
                    view_distance: distance,
                    ..Default::default()
                }),
            );
            assert_eq!(game.players[0].chunks.pending.len(), count);
        }
        for (distance, count) in [(2, 49), (10, 473), (16, 1057), (32, 3725), (10, 473)] {
            game.shared.config.view_distance.set(distance);
            game.view_distance_changed();
            assert_eq!(game.players[0].chunks.pending.len(), count);
        }
        let player = &mut game.players[0];
        let center = player.view.center;
        player.chunks.sent.extend(player.chunks.pending.drain(..));
        drain(&mut packets);
        for dx in [1, 0, 1, 0] {
            let old = game.players[0].chunks.sent.clone();
            game.players[0].position[0] = f64::from((center.x + dx) * 16) + 0.5;
            game.update_view_centre(0);
            let player = &mut game.players[0];
            let chunks = &mut player.chunks;
            assert_eq!(chunks.pending.len(), 23);
            assert_eq!(chunks.sent.len(), 450);
            let mut expected = vec![encode(&play::SetChunkCacheCenter {
                x: center.x + dx,
                z: center.z,
            })];
            let mut removed: Vec<_> = old.difference(&chunks.sent).copied().collect();
            removed.sort_unstable_by_key(|p| (p.x, p.z));
            for pos in removed {
                expected.push(encode(&play::ForgetLevelChunk { x: pos.x, z: pos.z }));
            }
            assert_eq!(drain(&mut packets), expected);
            chunks.sent.extend(chunks.pending.drain(..));
            assert_eq!(chunks.sent.len(), 473);
        }
        game.shutdown();
    }

    #[test]
    fn teleport_leaves_a_vanished_body_in_place() {
        let (_dir, mut game, mut packets) = joined_game();
        game.acknowledge_spawn(0);
        let start = game.players[0].position;
        let chunks = &mut game.players[0].chunks;
        chunks.sent.extend(chunks.pending.drain(..));
        assert!(!chunks.sent.is_empty());
        game.kill(0);
        for _ in 0..20 {
            game.tick_player_effects(0);
        }
        drain(&mut packets);
        commands::console(&mut game, "tp alice 16000 90 0");
        assert_eq!(game.players[0].position, start);
        assert!(drain(&mut packets).is_empty());
    }

    #[test]
    fn chunk_queue_after_a_partial_batch() {
        let pos = |x, z| ChunkPos { x, z };
        let view = View {
            center: pos(0, 0),
            radius: 2,
        };
        let mut chunks = ChunkSender::new(view);
        let sent = [view.center, pos(-3, 0)];
        chunks.pending.retain(|p| !sent.contains(p));
        chunks.sent.extend(sent);

        let moved = View {
            center: pos(1, 0),
            ..view
        };
        assert_eq!(chunks.update(view, moved), [pos(-3, 0)]);
        assert_eq!(chunks.pending.len() + 1, moved.sent_chunks().count());
        for p in moved.sent_chunks() {
            assert_eq!(chunks.pending.contains(&p), p != view.center);
        }
        // Equidistant survivors keep their old delivery order.
        let next: Vec<_> = chunks.pending.iter().rev().take(4).copied().collect();
        assert_eq!(next, [pos(1, 0), pos(1, 1), pos(1, -1), pos(2, 0)]);

        let far = View {
            center: pos(100, 0),
            ..view
        };
        assert_eq!(chunks.update(moved, far), [view.center]);
        assert_eq!(chunks.pending, ChunkSender::new(far).pending);
    }

    /// A game for the network's tests to join over a socket.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) struct Joinable {
        game: Game,
        _dir: tempfile::TempDir,
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl Joinable {
        pub(crate) fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                game: open_game(dir.path()),
                _dir: dir,
            }
        }

        pub(crate) fn on_client(&mut self, handler: glowberry_mod_api::ClientHandler) {
            self.game.clients.push(handler);
        }

        pub(crate) fn shared(&self) -> Arc<Shared> {
            self.game.shared.clone()
        }

        /// The connections of the players in the world.
        pub(crate) fn conns(&self) -> Vec<ConnId> {
            self.game.all_players().map(|p| p.conn).collect()
        }

        /// Handles joins and packets for as long as it is polled.
        pub(crate) async fn run(&mut self, events: &Receiver<Event>) {
            while self.game.handle_queued(events) {
                self.game.world.tick();
                self.game.finish_joins();
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }

        pub(crate) fn shutdown(self) {
            self.game.shutdown();
        }
    }

    impl Game {
        /// A test client acknowledges its latest position and finishes loading.
        pub(in crate::game) fn acknowledge_spawn(&mut self, index: usize) {
            if let Some(id) = self.players[index].awaiting_teleport {
                self.apply_packet(index, play::Serverbound::AcceptTeleportation(id));
            }
            self.apply_packet(index, play::Serverbound::PlayerLoaded);
        }
    }

    pub(super) fn join_reader(game: &mut Game, conn: ConnId, name: &str) -> OutboundReceiver {
        let (out, reader) = play_channel();
        game.join(
            Joining {
                conn,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: Uuid::from_u128(conn.into()),
                name: name.into(),
                properties: Vec::new(),
                client: ClientInformation::default(),
                out,
            },
            Ok(None),
        );
        reader
    }

    pub(super) fn joined_game() -> (TestWorld, Game, OutboundReceiver) {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-play-limits-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        let (out, packets) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: Uuid::new_v4(),
                name: "alice".into(),
                properties: Vec::new(),
                client: ClientInformation::default(),
                out,
            },
            Ok(None),
        );
        (dir, game, packets)
    }

    fn drain(reader: &mut OutboundReceiver) -> Vec<Bytes> {
        std::iter::from_fn(|| reader.try_recv().ok()).collect()
    }

    #[test]
    fn rejoining_dead_accepts_movement_without_respawning() {
        use glowberry_protocol::packets::block::PlayerInput;

        for ticks in [2, 40] {
            let (_dir, mut game, _alice) = joined_game();
            game.acknowledge_spawn(0);
            game.kill(0);
            for _ in 0..ticks {
                game.tick_player_effects(0);
            }
            let before = game.players[0].position;
            let mut to = before;
            to[0] += 0.5;
            let movement = || {
                play::Serverbound::MovePlayer(play::MovePlayer {
                    position: Some(to),
                    rotation: Some([52., 13.]),
                    on_ground: true,
                })
            };
            game.handle_packet(0, movement());
            assert_eq!(game.players[0].position, before);
            let player = game.depart(1, None).unwrap();
            let (Event::Join(joining), _reader) = queued_join(2, player.uuid, "alice") else {
                unreachable!()
            };
            game.join(joining, Ok(player.data));
            game.acknowledge_spawn(0);
            game.handle_packet(0, movement());
            game.handle_packet(0, play::Serverbound::PlayerInput(PlayerInput(1)));
            let player = &game.players[0];
            assert!(player.vitals.is_dead());
            assert_eq!(player.position, to);
            assert_eq!([player.yaw, player.pitch], [52., 13.]);
            assert_eq!(player.controls.input.0, 1);
            game.shutdown();
        }
    }

    #[test]
    fn death_time_survives_logout() {
        for ticks in [12, 42] {
            let (_dir, mut game, _alice) = joined_game();
            game.acknowledge_spawn(0);
            game.kill(0);
            assert!(game.players[0].vitals.is_dead());
            for _ in 0..ticks {
                game.tick_player_effects(0);
            }
            let player = game.depart(1, None).unwrap();
            let data = player.data.unwrap();
            assert_eq!(data.survival().death_time, ticks);
            let (Event::Join(joining), _reader) = queued_join(2, player.uuid, "alice") else {
                unreachable!()
            };
            game.join(joining, Ok(Some(data)));
            assert_eq!(game.players[0].death_ticks, ticks);
            assert_eq!(game.players[0].body_gone(), ticks >= 20);
            game.tick_player_effects(0);
            assert_eq!(game.players[0].death_ticks, ticks + 1);
            if ticks >= 20 {
                game.players[0].death_ticks = i16::MAX;
                game.tick_player_effects(0);
                assert_eq!(game.players[0].death_ticks, i16::MIN);
                assert!(game.players[0].body_gone());
            }
            game.shutdown();
        }
    }

    #[test]
    fn latency_smoothing_matches_vanilla() {
        // Starting from 0, replies of 400, 400 and 801 ms show as
        // 100, 175 and 331.
        let mut latency_ms = 0;
        for (sample_ms, expected_ms) in [(400, 100), (400, 175), (801, 331)] {
            latency_ms = smoothed_latency(latency_ms, sample_ms);
            assert_eq!(latency_ms, expected_ms);
        }
    }

    #[test]
    fn latency_updates_go_out_on_the_timer_to_everyone() {
        let (_dir, mut game, mut alice) = joined_game();
        let mut bob = join_reader(&mut game, 2, "bob");
        game.players[0].latency_ms = 100;
        game.players[1].latency_ms = 42;
        drain(&mut alice);
        drain(&mut bob);

        // A keepalive reply updates the stored value but sends nothing.
        game.players[0].keep_alive_pending = Some(7);
        game.players[0].keep_alive_sent = Instant::now() - Duration::from_millis(400);
        game.handle_packet(0, play::Serverbound::KeepAlive(7));
        assert_eq!(game.players[0].latency_ms, 175);
        assert!(drain(&mut alice).is_empty());
        assert!(drain(&mut bob).is_empty());

        // The timer sends one update with every player's ping to everyone
        // already online.
        game.ticks = LATENCY_UPDATE_TICKS - 1;
        game.tick();
        let expected = encode(&play::PlayerInfoLatency(&[
            (game.players[0].uuid, 175),
            (game.players[1].uuid, 42),
        ]));
        assert!(drain(&mut alice).contains(&expected));
        assert!(drain(&mut bob).contains(&expected));
    }

    #[test]
    fn late_joiner_sees_stored_latency() {
        let (_dir, mut game, _alice) = joined_game();
        game.players[0].latency_ms = 331;
        let mut bob = join_reader(&mut game, 2, "bob");

        // The newcomer is first sent the players already online, with
        // their stored ping, before their own arrival entry.
        let entries = [PlayerListEntry {
            uuid: game.players[0].uuid,
            name: "alice",
            properties: &[],
            game_mode: game.players[0].game_mode,
            latency_ms: 331,
            session: None,
        }];
        let expected = encode(&play::PlayerInfoAdd(&entries));
        assert!(drain(&mut bob).contains(&expected));
    }

    fn queued_join(conn: ConnId, uuid: Uuid, name: &str) -> (Event, OutboundReceiver) {
        let (out, reader) = play_channel();
        (
            Event::Join(Joining {
                conn,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: name.into(),
                properties: vec![],
                client: ClientInformation::default(),
                out,
            }),
            reader,
        )
    }

    fn finish_join(game: &mut Game, conn: ConnId) {
        let mut wait = crate::world::wait::Wait::new("queued join");
        while game.locate(conn).is_none() {
            assert!(game.joining.iter().any(|j| j.request.conn == conn));
            wait.on_world(&game.world);
            game.world.tick();
            game.finish_joins();
        }
    }

    #[test]
    fn leave_frees_a_full_server_slot_before_the_next_join() {
        let (_dir, mut game, _alice) = joined_game();
        game.shared.config.max_players.set(1);
        let (join, _bob) = queued_join(2, Uuid::new_v4(), "bob");
        game.receive(Event::Leave { conn: 1 });
        game.receive(join);
        game.finish_input();
        finish_join(&mut game, 2);
        assert_eq!(game.online(), 1);
    }

    #[test]
    fn reconnect_sees_the_last_queued_inventory_swap() {
        use glowberry_protocol::{
            item::HashedStack,
            packets::inventory::{ContainerClick, ContainerInput},
        };
        let (_dir, mut game, alice) = joined_game();
        commands::console(&mut game, "item replace entity alice hotbar.1 with stone");
        let (join, _next) = queued_join(2, game.players[0].uuid, "alice");
        game.receive(Event::Packet {
            conn: 1,
            packet: play::Serverbound::ContainerClick(ContainerClick {
                container_id: 0,
                state_id: game.players[0].inventory.sync.state_id,
                slot: 37,
                button: 0,
                input: ContainerInput::Swap,
                changed_slots: Default::default(),
                carried_item: HashedStack::from_stack(&ItemStack::EMPTY).unwrap(),
            }),
            permit: alice.try_admit(64).unwrap(),
        });
        game.receive(Event::Leave { conn: 1 });
        game.receive(join);
        game.finish_input();
        finish_join(&mut game, 2);
        assert!(!game.players[0].inventory.main_hand().is_empty());
    }

    #[test]
    fn suggestions_answer_before_the_tick() {
        let (_dir, mut game, mut reader) = joined_game();
        while reader.try_recv().is_ok() {}
        game.receive(Event::Packet {
            conn: 1,
            packet: play::Serverbound::CommandSuggestion {
                id: 1,
                command: "/li".into(),
            },
            permit: reader.try_admit(64).unwrap(),
        });
        assert!(reader.try_recv().unwrap().windows(4).any(|w| w == b"list"));
    }

    #[test]
    fn loading_keeps_input_but_sneaking_needs_a_fresh_packet() {
        use glowberry_protocol::packets::block::PlayerInput;

        let (_dir, mut game, _packets) = joined_game();
        let input = PlayerInput(0x21);
        let id = game.players[0].awaiting_teleport.unwrap();
        game.apply_packet(0, play::Serverbound::AcceptTeleportation(id));
        game.apply_packet(0, play::Serverbound::PlayerInput(input));
        assert!(game.players[0].controls.input.shift());
        assert!(!game.players[0].sneaking);
        game.apply_packet(0, play::Serverbound::PlayerLoaded);
        assert!(!game.players[0].sneaking);
        game.apply_packet(0, play::Serverbound::PlayerInput(input));
        assert!(game.players[0].sneaking);
    }

    #[test]
    fn commands_see_the_slot_before_queued_input_even_across_client_ticks() {
        let (_dir, mut game, reader) = joined_game();
        let uuid = game.players[0].uuid;
        game.shared.admin.write().unwrap().op(uuid, "alice".into());
        let (send, events) = std::sync::mpsc::channel();
        for packet in [
            play::Serverbound::SetCarriedItem(1),
            play::Serverbound::ClientTickEnd,
            play::Serverbound::ChatCommand(
                "item replace entity @s weapon.mainhand with stone".into(),
            ),
            play::Serverbound::SetCarriedItem(2),
        ] {
            send.send(Event::Packet {
                conn: 1,
                packet,
                permit: reader.try_admit(64).unwrap(),
            })
            .unwrap();
        }
        drop(send);
        assert!(!game.handle_queued(&events));
        let inventory = &mut game.players[0].inventory;
        assert_eq!(inventory.selected(), 2);
        assert!(inventory.main_hand().is_empty());
        inventory.select(0);
        assert!(!inventory.main_hand().is_empty());
    }

    #[test]
    fn signed_commands_keep_chat_order_and_unsigned_commands_answer_first() {
        use play::Serverbound::{Chat, ChatCommand, SignedCommand};
        let (_dir, mut game, mut reader) = joined_game();
        let message = |text: &str| {
            Box::new(play::ChatInput {
                text: text.into(),
                ..Default::default()
            })
        };
        let reply = "commands.list.players";
        for (command, labels) in [
            (ChatCommand("list".into()), [reply, "first", "second"]),
            (SignedCommand(message("list")), ["first", reply, "second"]),
        ] {
            for packet in [Chat(message("first")), command, Chat(message("second"))] {
                game.receive(Event::Packet {
                    conn: 1,
                    packet,
                    permit: reader.try_admit(64).unwrap(),
                });
            }
            game.finish_input();
            let observed: Vec<_> = std::iter::from_fn(|| reader.try_recv().ok())
                .filter_map(|body| {
                    labels
                        .iter()
                        .copied()
                        .find(|label| body.windows(label.len()).any(|w| w == label.as_bytes()))
                })
                .collect();
            assert_eq!(observed, labels);
        }
    }

    #[test]
    fn only_non_operators_are_kicked_for_command_spam() {
        let (_dir, mut game, _packets) = joined_game();
        let uuid = game.players[0].uuid;
        game.shared.admin.write().unwrap().op(uuid, "alice".into());
        for _ in 0..20 {
            game.handle_packet(0, play::Serverbound::ChatCommand("list".into()));
        }
        assert_eq!(game.players.len(), 1);

        game.shared.admin.write().unwrap().deop(uuid);
        for _ in 0..9 {
            game.handle_packet(0, play::Serverbound::ChatCommand("list".into()));
        }
        assert_eq!(game.players.len(), 1);
        game.handle_packet(0, play::Serverbound::ChatCommand("list".into()));
        assert!(game.players.is_empty());
    }

    #[test]
    fn creative_inventory_drop_allowance_refills_each_tick() {
        let (_dir, mut game, _packets) = joined_game();
        game.set_game_mode(0, GameMode::Creative);
        let drop_stack = |game: &mut Game| {
            let item = ItemStack::new(glowberry_data::ItemId::from_name("stone").unwrap(), 1, None);
            game.handle_packet(
                0,
                play::Serverbound::SetCreativeModeSlot(
                    glowberry_protocol::packets::inventory::SetCreativeModeSlot { slot: -1, item },
                ),
            );
        };
        for _ in 0..75 {
            drop_stack(&mut game);
        }
        assert_eq!(game.entities.len(), 74);

        game.ticks = 1;
        game.finish_dimension_tick();
        drop_stack(&mut game);
        for _ in 0..19 {
            game.finish_dimension_tick();
            drop_stack(&mut game);
        }
        assert_eq!(game.entities.len(), 75);
        game.finish_dimension_tick();
        drop_stack(&mut game);
        assert_eq!(game.entities.len(), 76);
    }

    #[test]
    fn chunk_batches_share_only_this_ticks_data_and_respect_backpressure() {
        let (_dir, mut game, mut alice) = joined_game();
        let mut bob = join_reader(&mut game, 2, "bob");
        let mut slow = join_reader(&mut game, 3, "slow");
        drop(join_reader(&mut game, 4, "gone"));
        let pos = game.players[0].view.center;
        entity_chunks::tests::load(&mut game, pos);
        for player in &mut game.players {
            player.chunks.chunks_per_tick = 1.0;
        }
        game.players[2].out.send(Bytes::from(vec![0; 1024 * 1024]));

        let first_chunk = |reader: &mut OutboundReceiver| {
            let mut packets = std::iter::from_fn(|| reader.try_recv().ok());
            let start = encode(&play::ChunkBatchStart);
            packets.find(|p| *p == start).unwrap();
            let body = packets.next().unwrap();
            assert_eq!(
                packets.next().unwrap(),
                encode(&play::ChunkBatchFinished { batch_size: 1 })
            );
            body
        };
        game.finish_dimension_tick();
        let a = first_chunk(&mut alice);
        let b = first_chunk(&mut bob);
        assert_eq!(
            a,
            encode(&ChunkPacket {
                pos,
                chunk: game.world.chunk(pos).unwrap()
            })
        );
        assert_eq!(a.as_ptr(), b.as_ptr());
        assert!(game.players[2].chunks.sent.is_empty());
        assert!(game.players[3].chunks.sent.is_empty());

        while slow.try_recv().is_ok() {}
        game.world.set_block(
            BlockPos::new(pos.x * 16, 100, pos.z * 16),
            glowberry_data::block::STONE,
        );
        game.finish_dimension_tick();
        let c = first_chunk(&mut slow);
        assert_ne!(a, c);
        assert_eq!(
            c,
            encode(&ChunkPacket {
                pos,
                chunk: game.world.chunk(pos).unwrap()
            })
        );
    }

    #[test]
    fn view_matches_vanilla_shape() {
        // The centre's neighbours are free, then distance counts from them,
        // so small radii are squares and larger ones round off.
        let small = View {
            center: ChunkPos { x: 0, z: 0 },
            radius: 2,
        };
        assert!(small.contains(ChunkPos { x: 2, z: 2 }));
        assert!(!small.contains(ChunkPos { x: 3, z: 0 }));
        assert_eq!(small.chunks().count(), 25);

        let view = View {
            center: ChunkPos { x: 5, z: -5 },
            radius: 10,
        };
        assert!(view.contains(ChunkPos { x: 15, z: -5 }));
        assert!(!view.contains(ChunkPos { x: 16, z: -5 }));
        assert!(!view.contains(ChunkPos { x: 15, z: 5 }));
        assert_eq!(view.chunks().count(), 385);
    }
}
