//! Drive a local Glowberry server from a host's event loop. Packet bodies
//! include the packet id, with no length prefix, compression or encryption.

use std::{
    net::Ipv4Addr,
    rc::Rc,
    sync::mpsc::{self, Sender},
    time::Duration,
};

use super::{
    Arc, ClientInformation, ConnId, Dimension, Event, Game, Joining, Receiver, Shared,
    WORLD_VERSION, World, play,
};
use crate::{
    Config,
    admin::AdminLists,
    host::Host,
    net::{self, OutboundReceiver},
    world::embedded::Files,
};
use bytes::BytesMut;
use glowberry_anvil::{GameRules, RuleKind, gamerules::find_rule};
use glowberry_protocol::{WriteExt, frame::MAX_UNCOMPRESSED_LEN};

pub use crate::{
    config::LevelType,
    world::embedded::{WorldFiles, WorldgenJob, WorldgenReply, WorldgenWorker},
};
pub use bytes::Bytes;
pub use glowberry_anvil::{Difficulty, RuleValue};
pub use glowberry_bake::{Error as ContentError, JarSource, MemorySource, Source};
pub use glowberry_protocol::packets::play::GameMode;

/// Proof that all four process-wide content images are open. Reuse this
/// value for subsequent worlds in the same process or WASM instance.
#[derive(Clone, Copy)]
pub struct Content(());

impl Content {
    /// Call once after EULA acceptance. The source is borrowed only for baking.
    pub fn open(source: &dyn Source) -> Result<Self, ContentError> {
        glowberry_bake::open_memory(
            &[
                glowberry_data::IMAGE,
                glowberry_terrain::IMAGE,
                glowberry_features::IMAGE,
                glowberry_structures::IMAGE,
            ],
            source,
        )?;
        Ok(Self(()))
    }
}

#[non_exhaustive]
pub struct Settings {
    /// Let the host dispatch generation jobs between ticks.
    pub external_worldgen: bool,
    pub seed: i64,
    pub level_type: LevelType,
    /// Superflat generator-settings JSON. Empty selects classic flat.
    pub generator_settings: String,
    /// Give a new world a chest of supplies at spawn, except in debug worlds.
    pub bonus_chest: bool,
    pub generate_structures: bool,
    pub difficulty: Difficulty,
    pub game_mode: GameMode,
    pub max_players: u16,
    pub max_world_size: i32,
    pub spawn_protection: u32,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub game_rules: Vec<(String, RuleValue)>,
    pub entropy_seed: u64,
    /// Non-decreasing time since the Unix epoch. Used for keep-alives,
    /// packet timestamps, save times and time budgets, never to schedule ticks.
    pub clock: Box<dyn Fn() -> Duration>,
}

impl Settings {
    pub fn new(seed: i64, entropy_seed: u64, clock: impl Fn() -> Duration + 'static) -> Self {
        Self {
            seed,
            external_worldgen: false,
            entropy_seed,
            clock: Box::new(clock),
            level_type: LevelType::Normal,
            generator_settings: String::new(),
            bonus_chest: false,
            generate_structures: true,
            difficulty: Difficulty::Easy,
            game_mode: GameMode::Survival,
            max_players: 20,
            max_world_size: crate::world::border::LIMIT,
            spawn_protection: 16,
            view_distance: 10,
            simulation_distance: 10,
            game_rules: Vec::new(),
        }
    }

    fn config(&mut self) -> Result<(Config, GameRules), String> {
        if !(2..=32).contains(&self.view_distance) || !(2..=32).contains(&self.simulation_distance)
        {
            return Err("view and simulation distances must be 2 to 32".into());
        }
        let mut rules = GameRules::new(WORLD_VERSION);
        for (name, value) in &self.game_rules {
            let rule = find_rule(name).ok_or_else(|| format!("unknown game rule {name}"))?;
            match (rule.kind, *value) {
                (RuleKind::Bool(_), RuleValue::Bool(_)) => {}
                (RuleKind::Int { min, max, .. }, RuleValue::Int(n))
                    if n >= min && max.is_none_or(|max| n <= max) => {}
                _ => return Err(format!("invalid value for {name}")),
            }
            rules.set(rule, *value);
        }
        let config = Config {
            seed: Some(self.seed),
            max_world_size: self.max_world_size.clamp(1, crate::world::border::LIMIT),
            level_type: self.level_type,
            generator_settings: std::mem::take(&mut self.generator_settings),
            bonus_chest: self.bonus_chest,
            generate_structures: self.generate_structures,
            view_distance: self.view_distance.into(),
            simulation_distance: self.simulation_distance.into(),
            game_mode: self.game_mode,
            max_players: usize::from(self.max_players).into(),
            spawn_protection: self.spawn_protection.into(),
            difficulty: self.difficulty,
            online_mode: false,
            whitelist_enabled: false,
            ..Config::local_defaults()
        };
        Ok((config, rules))
    }
}

impl Shared {
    pub(super) fn local(config: Config) -> Arc<Self> {
        Arc::new(Self {
            config,
            online: 0.into(),
            #[cfg(not(target_arch = "wasm32"))]
            listed: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            icon: None,
            #[cfg(not(target_arch = "wasm32"))]
            session_id: uuid::Uuid::nil(),
            admin: AdminLists::default().into(),
            shutdown: tokio::sync::Notify::new(),
        })
    }
}

/// One connection, valid until its final packets have been drained.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PlayerId(ConnId);

/// A server and its clock live on one thread. Construct the server on the
/// thread that will drive it. Neither the clock nor the server needs to be Send.
pub struct Embedded {
    host: Rc<Host>,
    game: Game,
    files: Files,
    next_conn: ConnId,
    players: std::collections::HashMap<PlayerId, OutboundReceiver>,
    before_login: Vec<(PlayerId, Event)>,
    send: Sender<Event>,
    events: Receiver<Event>,
}

/// An outstanding loan leaves the server running. A save error occurs after shutdown.
pub enum FinishError {
    Outstanding(Box<Embedded>),
    Save(String),
}

impl std::fmt::Display for FinishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Outstanding(_) => f.write_str("return outstanding worldgen jobs before saving"),
            Self::Save(message) => f.write_str(message),
        }
    }
}

impl std::fmt::Debug for FinishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for FinishError {}

impl Embedded {
    pub fn open(content: Content, settings: Settings) -> Result<Self, String> {
        Self::restore(content, settings, WorldFiles::new())
    }

    /// Reopen the bytes from [Self::snapshot] or [Self::finish]. An existing
    /// world supplies its own seed, generator, difficulty and game rules.
    pub fn restore(_: Content, mut settings: Settings, files: WorldFiles) -> Result<Self, String> {
        let (mut config, rules) = settings.config()?;
        let base = settings
            .external_worldgen
            .then(|| reply_base(settings.entropy_seed, (settings.clock)()));
        let host = Host::new(settings.clock, settings.entropy_seed);
        let files = Files::new(files, base);
        let game = host.run(|| {
            let world = World::embedded(&config, files.clone(), rules)?;
            config.generator_settings = String::new();
            let mut game = Game::new(Shared::local(config), world);
            super::commands::functions::load(&mut game);
            Ok::<_, String>(game)
        })?;
        let (send, events) = mpsc::channel();
        Ok(Self {
            host,
            game,
            files,
            next_conn: 1,
            players: Default::default(),
            before_login: Vec::new(),
            send,
            events,
        })
    }

    /// Offline login. The supplied role replaces any previous operator status
    /// on successful admission. The client receives the complete play login
    /// sequence and must acknowledge teleports, chunk batches and keep-alives.
    /// Keep ticking and servicing workers while the spawn terrain loads.
    pub fn join(&mut self, name: &str, operator: bool) -> Result<PlayerId, String> {
        if !net::is_valid_name(name) {
            return Err("invalid player name".into());
        }
        self.host.run(|| {
            let game = &mut self.game;
            game.handle_queued(&self.events);
            if self.host.stopped() {
                return Err("server stopped".into());
            }
            let ip = Ipv4Addr::LOCALHOST.into();
            let uuid = net::offline_uuid(name);
            {
                let mut admin = game.shared.admin.write().expect("admin lock");
                admin.check_login_as(uuid, ip, operator)?;
                if game.online() + game.joining.len() >= game.shared.config.max_players.get() {
                    return Err("multiplayer.disconnect.server_full".into());
                }
                if operator {
                    admin.grant(
                        uuid,
                        name.to_owned(),
                        game.shared.config.op_permission_level.get(),
                    );
                } else {
                    admin.deop(uuid);
                }
            }
            let conn = self.next_conn;
            self.next_conn += 1;
            let (out, receiver) = net::play_channel();
            game.handle(Event::Join(Joining {
                conn,
                ip,
                uuid,
                name: name.to_owned(),
                properties: Vec::new(),
                client: ClientInformation {
                    view_distance: game.shared.config.view_distance.get(),
                    ..Default::default()
                },
                out,
            }));
            game.enter(Dimension::Overworld);
            game.world.complete_login();
            game.finish_joins();
            self.players.insert(PlayerId(conn), receiver);
            Ok(PlayerId(conn))
        })
    }

    /// Queue one unframed serverbound play packet, subject to the same
    /// per-connection inbound budget as the network reader.
    pub fn packet(&mut self, player: PlayerId, body: &[u8]) -> Result<(), String> {
        let receiver = self.players.get(&player).ok_or("unknown player")?;
        if self.host.stopped() {
            return Err("server stopped".into());
        }
        if body.len() > MAX_UNCOMPRESSED_LEN {
            return Err("packet too large".into());
        }
        let permit = receiver.try_admit(body.len()).ok_or("inbound queue full")?;
        let packet = play::Serverbound::decode_play(body, false).map_err(|e| e.to_string())?;
        if !matches!(
            packet,
            play::Serverbound::Other(_) | play::Serverbound::ModList
        ) {
            let event = Event::Packet {
                conn: player.0,
                packet,
                permit,
            };
            // Another join can finish this login before the next tick drains the queue.
            if self.game.joining.iter().any(|j| j.request.conn == player.0)
                || self.before_login.iter().any(|(id, _)| *id == player)
            {
                self.before_login.push((player, event));
            } else {
                self.send.send(event).expect("owns receiver");
            }
        }
        Ok(())
    }

    /// Convenience for sending a chat command, with or without the slash.
    pub fn command(&mut self, player: PlayerId, command: &str) -> Result<(), String> {
        let command = command.strip_prefix('/').unwrap_or(command);
        if command.len() > 32767 * 3 {
            return Err("command too long".into());
        }
        let mut body = BytesMut::new();
        body.put_varint(glowberry_data::packets::play::serverbound::CHAT_COMMAND);
        body.put_string(command);
        self.packet(player, &body)
    }

    pub fn leave(&mut self, player: PlayerId) {
        if self.players.remove(&player).is_none() {
            return;
        }
        self.before_login.retain(|(id, _)| *id != player);
        self.send
            .send(Event::Leave { conn: player.0 })
            .expect("owns receiver");
    }

    /// How long to leave between the starts of two ticks, which `/tick`
    /// changes. Zero during a sprint.
    pub fn tick_interval(&self) -> Duration {
        self.game.pace.interval()
    }

    /// Process queued events and run one complete tick. False means a stop
    /// command has requested shutdown. Call [Self::finish] to retain the save.
    pub fn tick(&mut self) -> bool {
        self.host.run(|| {
            if self.host.stopped() {
                return false;
            }
            let start = crate::host::Instant::now();
            self.game.handle_queued(&self.events);
            self.game.tick();
            for (_, event) in self.before_login.extract_if(.., |(player, _)| {
                !self.game.joining.iter().any(|j| j.request.conn == player.0)
            }) {
                self.send.send(event).expect("owns receiver");
            }
            self.game.record_tick(start.elapsed(), Duration::ZERO);
            !self.host.stopped()
        })
    }

    /// Take one ready job when [Settings::external_worldgen] is enabled.
    /// Each loan must be returned once before a checkpoint or shutdown.
    pub fn take_worldgen_job(&mut self) -> Option<WorldgenJob> {
        self.host.run(|| {
            let peaceful = self.game.world.difficulty() == Difficulty::Peaceful;
            self.game
                .open_worlds()
                .find_map(|world| world.take_worldgen_job(peaceful))
        })
    }

    /// Accept a trusted reply from [WorldgenWorker::run]. Jobs may finish
    /// in any order. Reject stale, duplicate and foreign replies.
    pub fn complete_worldgen_job(&mut self, reply: &WorldgenReply) -> Result<(), String> {
        self.host.run(|| {
            self.game
                .open_worlds()
                .any(|world| world.complete_worldgen_job(reply.payload()))
                .then_some(())
                .ok_or_else(|| "invalid or unknown worldgen reply".into())
        })
    }

    /// Whether any open dimension is waiting for a worker reply.
    pub fn worldgen_in_flight(&self) -> bool {
        self.game.has_worldgen_loans()
    }

    fn check_loans(&self) -> Result<(), String> {
        if self.worldgen_in_flight() {
            Err("return outstanding worldgen jobs before saving".into())
        } else {
            Ok(())
        }
    }

    /// Take the encoded clientbound play bodies in send order.
    pub fn drain(&mut self, player: PlayerId) -> Result<Vec<Bytes>, String> {
        let receiver = self.players.get(&player).ok_or("unknown player")?;
        match self.host.run(|| receiver.drain()) {
            Ok((packets, closed)) => {
                if closed {
                    self.players.remove(&player);
                }
                Ok(packets)
            }
            Err(()) => {
                self.leave(player);
                Err("outbound queue full".into())
            }
        }
    }

    /// Export a save between ticks without disconnecting players. Queued
    /// packets stay queued until the host drives the game again. As with
    /// `save-all flush`, the work happens synchronously on the calling thread.
    pub fn snapshot(&mut self) -> Result<WorldFiles, String> {
        self.check_loans()?;
        self.host.run(|| {
            if !self.game.save_and_flush() {
                return Err("could not save all chunks and entities".into());
            }
            let copy = Files::new(self.files.snapshot()?, None);
            for world in self.game.open_worlds() {
                world.snapshot_partials(&copy)?;
            }
            copy.finish()
        })
    }

    /// Shut down and take the world folder, including partial terrain.
    /// Recover the running server from [FinishError::Outstanding] and retry
    /// once all worker replies have been accepted.
    pub fn finish(mut self) -> Result<WorldFiles, FinishError> {
        if self.worldgen_in_flight() {
            return Err(FinishError::Outstanding(Box::new(self)));
        }
        self.host.run(|| {
            drop(self.send);
            while self.game.handle_queued(&self.events) {}
            self.game.shutdown();
        });
        self.files.finish().map_err(FinishError::Save)
    }
}

/// Per-server reply identity derived from the entropy seed, an instance counter,
/// the host clock and process randomness (where the target provides it).
fn reply_base(entropy_seed: u64, now: Duration) -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    use std::sync::atomic::{AtomicU64, Ordering};

    static INSTANCE: AtomicU64 = AtomicU64::new(1);
    let instance = INSTANCE.fetch_add(1, Ordering::Relaxed);
    RandomState::new().hash_one((entropy_seed, instance, now.as_nanos()))
}

#[cfg(all(test, feature = "embedded"))]
mod tests;
