//! Dedicated server diagnostics. Only an active profile collects tick times.
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    time::Duration,
};

use super::*;
use crate::host::Instant;

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let mut name =
        Builder::argument("name", CommandArgument::Function).suggests(functions::suggest);
    name.node.execute = Some(Execute::Function);
    commands.register(
        lit("debug")
            .requires(3)
            .then(lit("start").executes(start))
            .then(lit("stop").executes(stop))
            .then(lit("function").requires(2).then(name)),
    );
    commands.register(
        lit("perf")
            .requires(4)
            .then(lit("start").executes(start))
            .then(lit("stop").executes(stop)),
    );
}

fn output(game: &Game, prefix: &str) -> io::Result<(String, File)> {
    #[cfg(any(test, feature = "embedded"))]
    if crate::host::embedded() {
        return Err(io::Error::other("no report directory on this host"));
    }
    let config = &game.shared.config;
    let root = config
        .properties_path
        .as_deref()
        .and_then(std::path::Path::parent)
        .unwrap_or(&config.world);
    let dir = root.join("debug");
    fs::create_dir_all(&dir)?;
    let stamp = crate::host::system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for offset in 0..16 {
        let name = format!("{prefix}-{}.txt", stamp + offset);
        match File::create_new(dir.join(&name)) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            file => return Ok((name, file?)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[derive(Default)]
pub(in crate::game) struct Profiles {
    debug: Option<Box<Profile>>,
    perf: Option<Box<Profile>>,
}

struct Profile {
    began: Instant,
    ticks: i32,
    busy: Duration,
    longest: Duration,
    source: chain::Source,
    stopping: bool,
}

impl Profile {
    fn finish(&self, game: &Game, perf: bool) -> (Text, i32) {
        let seconds = self.began.elapsed().as_secs_f64();
        let ticks = self.ticks;
        let rate = if seconds > 0. {
            f64::from(ticks) / seconds
        } else {
            0.
        };
        let key = if perf {
            "commands.perf.stopped"
        } else {
            "commands.debug.stopped"
        };
        let args = [
            format!("{seconds:.2}").into(),
            ticks.into(),
            format!("{rate:.2}").into(),
        ];
        let message = Text::translate(key, args);
        let report = self.save(game, seconds, rate);
        if perf {
            self.source.reply(game, message.clone());
            let saved = match &report {
                Ok(name) => Text::translate("commands.perf.reportSaved", [name.clone().into()]),
                Err(_) => Text::translate("commands.perf.reportFailed", []),
            };
            self.source.reply(game, saved);
        }
        if let Err(error) = report {
            tracing::warn!(%error, "could not write tick profile");
        }
        (message, rate as i32)
    }

    fn save(&self, game: &Game, seconds: f64, rate: f64) -> io::Result<String> {
        let (name, mut file) = output(game, "profile")?;
        let (chunks, entities) = game.totals();
        let mean = self.busy.as_secs_f64() * 1000. / f64::from(self.ticks.max(1));
        let peak = self.longest.as_secs_f64() * 1000.;
        let waiting: usize = game
            .entity_worlds()
            .map(|(world, _)| world.waiting_chunks())
            .sum();
        writeln!(
            file,
            "Glowberry tick profile\n{} ticks in {seconds:.2} s ({rate:.2} TPS)\nMean work {mean:.3} ms, longest {peak:.3} ms\n{} players, {entities} entities, {chunks} loaded chunks, {waiting} pending chunks",
            self.ticks,
            game.online()
        )?;
        Ok(name)
    }
}

fn start(game: &mut Game, sender: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let source = chain::Source::new(game, sender);
    let perf = ctx.has_literal("perf");
    let profiles = &mut game.diagnostics;
    let slot = if perf {
        &mut profiles.perf
    } else {
        &mut profiles.debug
    };
    // A perf request only becomes active at the next tick boundary.
    // Another request in this tick can still replace it.
    if slot
        .as_ref()
        .is_some_and(|profile| !perf || profile.ticks != 0)
    {
        return Err(CommandError::new(if perf {
            "commands.perf.alreadyRunning"
        } else {
            "commands.debug.alreadyRunning"
        }));
    }
    *slot = Some(Box::new(Profile {
        began: Instant::now(),
        ticks: 0,
        busy: Duration::ZERO,
        longest: Duration::ZERO,
        source,
        stopping: false,
    }));
    if perf {
        sender.reply(game, Text::translate("commands.perf.started", []));
    } else {
        feedback(game, sender, Text::translate("commands.debug.started", []));
    }
    Ok(0)
}

fn stop(game: &mut Game, sender: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    if ctx.has_literal("perf") {
        let perf = game
            .diagnostics
            .perf
            .as_mut()
            .filter(|profile| profile.ticks != 0)
            .ok_or_else(|| CommandError::new("commands.perf.notRunning"))?;
        perf.stopping = true;
        Ok(0)
    } else {
        let debug = game
            .diagnostics
            .debug
            .take()
            .ok_or_else(|| CommandError::new("commands.debug.notRunning"))?;
        let (message, rate) = debug.finish(game, false);
        feedback(game, sender, message);
        Ok(rate)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Profiles {
    pub(in crate::game) fn running_perf(&self) -> bool {
        self.perf.is_some()
    }
}

pub(in crate::game) fn record(game: &mut Game, took: Duration) {
    let profiles = &mut game.diagnostics;
    if profiles.debug.is_none() && profiles.perf.is_none() {
        return;
    }
    for p in [&mut profiles.debug, &mut profiles.perf]
        .into_iter()
        .flatten()
    {
        p.ticks = p.ticks.saturating_add(1);
        p.busy += took;
        p.longest = p.longest.max(took);
    }
    if let Some(perf) = &profiles.perf
        && (perf.stopping || perf.began.elapsed() >= Duration::from_secs(10))
    {
        let perf = profiles.perf.take().unwrap();
        perf.finish(game, true);
    }
}

/// Travels with the command stack, including while it waits for a chunk.
pub(super) struct Trace {
    file: BufWriter<File>,
    name: String,
    remaining: usize,
    failed: bool,
}

impl Trace {
    pub(super) fn begin(game: &Game) -> Result<Box<Self>, CommandError> {
        let (name, file) = output(game, "debug-trace").map_err(|error| {
            tracing::warn!(%error, "could not open function trace");
            CommandError::new("commands.debug.function.traceFailed")
        })?;
        Ok(Box::new(Self {
            file: BufWriter::new(file),
            name,
            remaining: 4 << 20,
            failed: false,
        }))
    }

    pub(super) fn line(&mut self, depth: usize, input: &str) {
        if self.failed || self.remaining == 0 {
            return;
        }
        let width = depth.min(32) * 2;
        let size = input.len() + width + 1;
        if size > self.remaining {
            self.failed = writeln!(self.file, "Trace truncated at 4 MiB").is_err();
            self.remaining = 0;
        } else {
            self.failed = writeln!(self.file, "{:width$}{input}", "").is_err();
            self.remaining -= size;
        }
    }

    pub(super) fn finish(
        mut self,
        game: &Game,
        sender: Sender,
        library: &functions::Library,
        functions: &[u32],
    ) {
        if self.failed || self.file.flush().is_err() {
            sender.complain(
                game,
                Text::translate("commands.debug.function.traceFailed", []),
            );
            return;
        }
        let count: u32 = functions.iter().map(|&id| library.len(id)).sum();
        let (key, subject) = match functions {
            &[id] => (
                "commands.debug.function.success.single",
                TranslationArg::from(library.name(id).to_owned()),
            ),
            _ => (
                "commands.debug.function.success.multiple",
                (functions.len() as i32).into(),
            ),
        };
        feedback(
            game,
            sender,
            Text::translate(key, [(count as i32).into(), subject, self.name.into()]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::commands::{
        functions::tests::copy,
        replay::{Replay, component, hex, plain},
    };

    #[test]
    fn permissions_match_vanilla() {
        let Some(root) = std::env::var_os("GLOWBERRY_TICK_TRACE") else {
            return;
        };
        let trace =
            fs::read_to_string(std::path::Path::new(&root).join("perms/permissions.tsv")).unwrap();
        let mut commands = Dispatcher::new();
        register(&mut commands);
        for row in trace.lines() {
            let mut columns = row.split('\t');
            let level = columns.next().unwrap().parse().unwrap();
            let line = columns.next().unwrap();
            let reply = columns.next().unwrap();
            let parsed = commands.parse(line, 0, level);
            assert_eq!(
                parsed.execute.is_some(),
                !reply.contains("command.unknown.command"),
                "{row}"
            );
        }
        assert_eq!(trace.lines().count(), 15);
    }

    #[test]
    fn chart_levels_match_vanilla() {
        use glowberry_data::packets::play::clientbound;
        use glowberry_protocol::Reader;

        let Some(root) = std::env::var_os("GLOWBERRY_TICK_TRACE") else {
            return;
        };
        let rows =
            fs::read_to_string(std::path::Path::new(&root).join("perms/charts.tsv")).unwrap();
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        for row in rows.lines() {
            let (level, count) = row.split_once('\t').unwrap();
            let level = level.parse().unwrap();
            let uuid = replay.game.players[0].uuid;
            {
                let mut admin = replay.game.shared.admin.write().unwrap();
                admin.deop(uuid);
                if level != 0 {
                    admin.grant(uuid, "Alice".into(), level);
                }
            }
            replay.game.handle_packet(
                0,
                play::Serverbound::DebugSubscriptions(play::DebugSubscriptions {
                    tick_chart: true,
                    ..Default::default()
                }),
            );
            replay.seen = Some(Vec::new());
            replay.tick();
            replay
                .game
                .record_tick(Duration::from_millis(2), Duration::ZERO);
            replay.receive();
            let sent =
                replay.seen.take().unwrap().into_iter().any(|(_, body)| {
                    Reader::new(&body).varint().unwrap() == clientbound::DEBUG_SAMPLE
                });
            assert_eq!(sent, count != "0", "{row}");
            replay
                .game
                .handle_packet(0, play::Serverbound::DebugSubscriptions(Default::default()));
        }
        assert_eq!(rows.lines().count(), 5);
        replay.game.shutdown();
    }

    #[test]
    fn chunk_listeners_resume_before_hives_after_the_packet_limit() {
        use glowberry_data::packets::play::clientbound;
        use glowberry_protocol::Reader;
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.run("tp Alice 0 -60 0");
        replay.wait(0.5);
        replay.run("fill 0 -60 0 15 -59 15 sculk_sensor");
        replay.run("setblock 6 -58 3 calibrated_sculk_sensor");
        replay.run("setblock 1 -58 1 beehive");
        replay.tick();
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                listeners: true,
                hives: true,
                ..Default::default()
            },
        );
        // Send a resident chunk again without loading or placing its blocks.
        let pos = crate::world::chunk::ChunkPos { x: 0, z: 0 };
        let chunks = &mut replay.game.players[0].chunks;
        assert!(chunks.sent.remove(&pos));
        chunks.pending.push(pos);
        let mut values = || {
            replay.seen = Some(Vec::new());
            replay.tick();
            replay
                .seen
                .take()
                .unwrap()
                .into_iter()
                .filter_map(|(_, body)| {
                    let mut reader = Reader::new(&body);
                    (reader.varint().unwrap() == clientbound::DEBUG_BLOCK_VALUE).then_some(body)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(values().len(), 512);
        let rest = values();
        assert_eq!(rest.len(), 2);
        assert_eq!(
            rest[0],
            glowberry_protocol::packets::encode(&play::BlockListener(
                glowberry_protocol::packets::block::BlockPos::new(6, -58, 3),
                16
            ))
        );
        assert!(values().is_empty());
        replay.game.shutdown();
    }

    #[test]
    fn respawn_moves_listener_collection_to_the_destination() {
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                listeners: true,
                ..Default::default()
            },
        );
        replay
            .game
            .finish_respawn(0, Dimension::Nether, [0., 80., 0.], [0.; 2]);
        assert!(replay.game.world.debug_events.is_some());
        replay.game.enter(Dimension::Overworld);
        assert!(replay.game.world.debug_events.is_none());
        replay.game.shutdown();
    }

    #[test]
    fn block_overlays_match_vanilla() {
        use glowberry_data::packets::play::clientbound;
        use glowberry_protocol::Reader;
        let Some(root) = std::env::var_os("GLOWBERRY_OVERLAY_TRACE") else {
            return;
        };
        let rows = fs::read_to_string(std::path::Path::new(&root).join("values.tsv")).unwrap();
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.run("tp Alice 0 -60 0");
        replay.wait(0.5);
        replay.run("setblock 1 -60 1 beehive");
        replay.run("setblock 3 -60 3 sculk_sensor");
        replay.run("setblock 2 -61 1 campfire");
        replay.run("setblock 2 -60 1 bee_nest");
        for scene in [
            "subscribe",
            "repeat",
            "change",
            "listeners",
            "remove",
            "off",
            "again",
            "deop",
            "denied",
        ] {
            replay.seen = Some(Vec::new());
            match scene {
                "change" => {
                    replay.run("setblock 1 -60 1 beehive[honey_level=4]");
                    replay.run("setblock 4 -60 3 sculk_shrieker");
                    replay.run("setblock 2 -60 1 bee_nest[honey_level=3]");
                }
                "listeners" => {
                    replay.run("setblock 7 -60 3 sculk_sensor");
                    replay.run("setblock 8 -60 3 calibrated_sculk_sensor");
                    replay.run("setblock 9 -60 3 sculk_catalyst");
                }
                "remove" => {
                    replay.run("setblock 7 -60 3 air");
                    replay.run("setblock 1 -60 1 air");
                }
                "deop" => {
                    replay.run("deop Alice");
                    replay.run("setblock 7 -60 1 beehive");
                }
                _ => replay.game.subscribe_chart(
                    0,
                    play::DebugSubscriptions {
                        listeners: scene != "off",
                        hives: scene != "off",
                        ..Default::default()
                    },
                ),
            }
            replay.tick();
            let mut actual: Vec<_> = replay
                .seen
                .take()
                .unwrap()
                .into_iter()
                .filter_map(|(_, body)| {
                    let mut reader = Reader::new(&body);
                    (reader.varint().unwrap() == clientbound::DEBUG_BLOCK_VALUE)
                        .then(|| reader.bytes(reader.remaining()).unwrap().to_vec())
                })
                .collect();
            let mut expected: Vec<_> = rows
                .lines()
                .filter_map(|line| {
                    let mut columns = line.split('\t');
                    (columns.next()? == scene && columns.next()? == "debug/block_value")
                        .then(|| hex(columns.next().unwrap()))
                })
                .filter(|body| {
                    matches!(
                        i32::from(body[8]),
                        glowberry_data::debug_subscription::BEE_HIVES
                            | glowberry_data::debug_subscription::GAME_EVENT_LISTENERS
                    )
                })
                .collect();
            actual.sort();
            expected.sort();
            assert_eq!(actual, expected, "{scene}");
        }
        replay.game.shutdown();
    }

    #[test]
    fn entity_path_follows_the_chase() {
        use glowberry_data::{debug_subscription, packets::play::clientbound};
        use glowberry_protocol::Reader;

        // Compare the route, cursor, tolerance and progress timer. The search
        // queues and scores are scratch space in Glowberry.
        let route = |body: &[u8]| {
            let mut r = Reader::new(body);
            let entity = r.varint().unwrap();
            assert_eq!(r.varint().unwrap(), debug_subscription::ENTITY_PATHS);
            assert!(r.bool().unwrap());
            let header = r.bytes(13).unwrap().to_vec();
            let mut nodes = Vec::new();
            for _ in 0..r.varint().unwrap() {
                nodes.push(r.bytes(22).unwrap().to_vec());
                r.f32().unwrap();
            }
            for _ in 0..3 {
                let count = r.varint().unwrap();
                r.bytes(count as usize * 26).unwrap();
            }
            let tail = (r.f32().unwrap(), r.varint().unwrap());
            assert_eq!(r.remaining(), 0);
            (entity, (header, nodes, tail))
        };
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        for command in [
            "op Alice",
            "difficulty normal",
            "gamemode survival Alice",
            "tp Alice 0 -60 0",
            "time set midnight",
            "gamerule spawn_mobs false",
        ] {
            replay.run(command);
        }
        replay.wait(0.5);
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                paths: true,
                ..Default::default()
            },
        );
        replay.run("kill @e[type=!player]");
        replay.run("summon husk 9.5 -60 0.5 {Tags:[chaser],NoAI:1b,PersistenceRequired:1b}");
        replay.wait(0.5);
        // Start the chase deterministically, without waiting for a targeting roll.
        let slot = replay.tagged("chaser");
        let game = &mut replay.game;
        let mob = game.entities.mob_mut(slot);
        let husk_id = mob.id;
        assert!(game.players[0].tracking.contains(&husk_id));
        mob.chase_melee(
            &game.world,
            &mut game.pathfinder,
            [0.5, -60., 0.5],
            true,
            &mut game.rng,
        );
        assert!(mob.follow_path(&game.world, 1.).is_some());
        replay.seen = Some(Vec::new());
        game.send_debug_values();
        replay.receive();
        let (entity, actual) = replay
            .seen
            .take()
            .unwrap()
            .into_iter()
            .find_map(|(_, body)| {
                let mut r = Reader::new(&body);
                (r.varint().unwrap() == clientbound::DEBUG_ENTITY_VALUE)
                    .then(|| route(r.bytes(r.remaining()).unwrap()))
            })
            .expect("a route to the player");
        assert_eq!(entity, husk_id);
        assert_eq!(actual.1.len(), 10);
        assert_eq!(actual.2, (0.45, 100));
        if let Some(root) = std::env::var_os("GLOWBERRY_ENTITY_PATH_TRACE") {
            let rows = fs::read_to_string(std::path::Path::new(&root).join("values.tsv")).unwrap();
            // Some start with a stroll.
            let chase = rows
                .lines()
                .filter_map(|line| line.split_once("\tdebug/entity_value\t"))
                .map(|(_, body)| route(&hex(body)).1)
                .find(|(header, nodes, _)| (header, &nodes[0]) == (&actual.0, &actual.1[0]))
                .expect("vanilla's route to the player");
            assert_eq!(actual, chase);
        }
        replay.game.shutdown();
    }

    #[test]
    fn idle_bee_and_breeze_overlays_match_vanilla() {
        use glowberry_data::{debug_subscription, packets::play::clientbound};
        use glowberry_protocol::Reader;
        let Some(root) = std::env::var_os("GLOWBERRY_OVERLAY_TRACE") else {
            return;
        };
        let rows = fs::read_to_string(std::path::Path::new(&root).join("values.tsv")).unwrap();
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.run("difficulty normal");
        replay.run("tp Alice 0 -60 0");
        replay.wait(0.5);
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                breezes: true,
                bees: true,
                ..Default::default()
            },
        );
        replay.seen = Some(Vec::new());
        replay.run("summon bee 4 -59 6 {NoAI:1b,hive_pos:[I;1,-60,1],flower_pos:[I;4,-60,6],TicksSincePollination:720}");
        replay.run("summon breeze 3 -60 4 {NoAI:1b}");
        replay.wait(0.5);
        let mut actual: Vec<_> = replay
            .seen
            .take()
            .unwrap()
            .into_iter()
            .filter_map(|(_, body)| {
                let mut reader = Reader::new(&body);
                if reader.varint().unwrap() != clientbound::DEBUG_ENTITY_VALUE {
                    return None;
                }
                reader.varint().unwrap();
                Some(reader.bytes(reader.remaining()).unwrap().to_vec())
            })
            .collect();
        // Network ids vary with the other mobs spawned in the plot.
        let mut expected: Vec<_> = rows
            .lines()
            .filter_map(|line| {
                let body = hex(line.strip_prefix("listeners\tdebug/entity_value\t")?);
                let mut reader = Reader::new(&body);
                reader.varint().unwrap();
                let value = reader.bytes(reader.remaining()).unwrap();
                match i32::from(value[0]) {
                    debug_subscription::BEES
                        if value.get(2) == Some(&1) && value.get(11) == Some(&1) =>
                    {
                        Some(value.to_vec())
                    }
                    debug_subscription::BREEZES if value.get(2) == Some(&0) => Some(value.to_vec()),
                    _ => None,
                }
            })
            .collect();
        expected.sort();
        actual.sort();
        assert_eq!(expected.len(), 2);
        assert_eq!(actual, expected);
        replay.game.shutdown();
    }

    #[test]
    fn overlay_filters_impossible_claims_before_expanding_sections() {
        use crate::entity::mob::villager::Place;
        use glowberry_protocol::packets::block::BlockPos;
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.run("summon villager 4 -60 2 {NoAI:1b}");
        let slot = replay
            .game
            .entities
            .mob_slots()
            .find(|&s| replay.game.entities.mob(s).villager().is_some())
            .unwrap();
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                villages: true,
                ..Default::default()
            },
        );
        for y in [i32::MAX, i32::MIN, -65, 320, -64] {
            let villager = replay.game.entities.mob_mut(slot).villager_mut().unwrap();
            villager.memories.home = Some(Place {
                dimension: 0,
                pos: BlockPos::new(6, y, 2),
            });
            let markers = block_markers(&mut replay);
            if y == -64 {
                assert!(markers.iter().any(|p| p.y == -72));
            } else {
                assert!(markers.is_empty());
            }
        }
        replay.game.shutdown();
    }

    fn block_markers(replay: &mut Replay) -> Vec<glowberry_protocol::packets::block::BlockPos> {
        use glowberry_data::packets::play::clientbound;
        use glowberry_protocol::{Reader, packets::block::BlockPos};
        replay.seen = Some(Vec::new());
        replay.game.send_debug_values();
        replay.receive();
        replay
            .seen
            .take()
            .unwrap()
            .into_iter()
            .filter_map(|(_, body)| {
                let mut r = Reader::new(&body);
                (r.varint().unwrap() == clientbound::DEBUG_BLOCK_VALUE)
                    .then(|| BlockPos::from_packed(r.i64().unwrap()))
            })
            .collect()
    }

    #[test]
    fn overlay_clips_large_intersections_to_sent_chunks_after_hives() {
        use crate::world::chunk::ChunkPos;
        use glowberry_protocol::packets::block::BlockPos;
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.run("tp Alice 0.5 -60 0.5");
        replay.run("setblock 1 -60 1 beehive");
        replay.run("summon interaction 8 -58 8 {width:1000000f,height:1f}");
        replay.wait(0.5);
        let origin = ChunkPos { x: 0, z: 0 };
        replay.game.players[0]
            .chunks
            .sent
            .retain(|&pos| pos == origin);
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                hives: true,
                intersections: true,
                ..Default::default()
            },
        );
        let markers = block_markers(&mut replay);
        assert!(markers.iter().all(|&pos| ChunkPos::of_block(pos) == origin));
        assert_eq!(markers[0], BlockPos::new(1, -60, 1));
        assert_eq!(markers.iter().filter(|p| p.y == -58).count(), 256);
        replay.game.shutdown();
    }

    #[test]
    fn village_and_intersection_markers_match_vanilla() {
        use crate::entity::mob::villager::Place;
        use glowberry_data::{debug_subscription as debug, packets::play::clientbound};
        use glowberry_protocol::Reader;
        use glowberry_protocol::packets::block::BlockPos;

        let Some(root) = std::env::var_os("GLOWBERRY_OVERLAY_TRACE") else {
            return;
        };
        let rows = fs::read_to_string(std::path::Path::new(&root).join("values.tsv")).unwrap();
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.run("tp Alice 0 -60 0");
        replay.wait(0.5);
        replay.run("summon villager 4 -60 2 {NoAI:1b}");
        replay.wait(0.5);
        let slot = replay
            .game
            .entities
            .mob_slots()
            .find(|&s| replay.game.entities.mob(s).villager().is_some())
            .unwrap();
        let villager = replay.game.entities.mob_mut(slot).villager_mut().unwrap();
        villager.memories.home = Some(Place {
            dimension: 0,
            pos: BlockPos::new(6, -60, 2),
        });
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                villages: true,
                intersections: true,
                brains: true,
                ..Default::default()
            },
        );
        replay.seen = Some(Vec::new());
        replay.tick();
        let mut actual = Vec::new();
        let mut brain = false;
        for (_, body) in replay.seen.take().unwrap() {
            let mut r = Reader::new(&body);
            match r.varint().unwrap() {
                clientbound::DEBUG_BLOCK_VALUE => {
                    actual.push(r.bytes(r.remaining()).unwrap().to_vec())
                }
                clientbound::DEBUG_ENTITY_VALUE => {
                    r.varint().unwrap();
                    assert_eq!(r.varint().unwrap(), debug::BRAINS);
                    assert!(r.bool().unwrap());
                    assert_eq!(
                        r.string(64).unwrap(),
                        replay.game.entities.mob(slot).uuid.to_string()
                    );
                    assert_eq!(r.string(64).unwrap(), "minecraft:none");
                    brain = true;
                }
                _ => {}
            }
        }
        assert!(brain);
        // Vanilla's villager may not have claimed the bell on subscription.
        let mut expected = rows
            .lines()
            .filter_map(|line| {
                let body = hex(line.strip_prefix("village\tdebug/block_value\t")?);
                (i32::from(body[8]) == debug::VILLAGE_SECTIONS).then_some(body)
            })
            .collect::<Vec<_>>();
        expected.sort();
        expected.dedup();
        assert_eq!(expected.len(), 27);
        assert!(actual.contains(&hex("0000000000000fc4060102")));
        actual.retain(|body| i32::from(body[8]) == debug::VILLAGE_SECTIONS);
        actual.sort();
        assert_eq!(actual, expected);
        replay.game.shutdown();
    }

    #[test]
    fn raid_overlay_matches_vanilla() {
        use crate::world::raids::Raid;
        use glowberry_data::{debug_subscription, packets::play::clientbound};
        use glowberry_protocol::{Reader, packets::block::BlockPos};
        let Some(root) = std::env::var_os("GLOWBERRY_OVERLAY_TRACE") else {
            return;
        };
        let rows = fs::read_to_string(std::path::Path::new(&root).join("values.tsv")).unwrap();
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.run("op Alice");
        replay.run("tp Alice 0 -60 0");
        replay.wait(0.5);
        replay.run("tick freeze");
        replay.game.subscribe_chart(
            0,
            play::DebugSubscriptions {
                raids: true,
                ..Default::default()
            },
        );
        for scene in ["subscribe", "repeat", "raid", "remove"] {
            replay.seen = Some(Vec::new());
            if scene == "raid" {
                let centre =
                    rows.lines()
                        .find_map(|line| {
                            let body = hex(line.strip_prefix("raid\tdebug/chunk_value\t")?);
                            (body.len() == 19 && i32::from(body[8]) == debug_subscription::RAIDS)
                                .then(|| {
                                    BlockPos::from_packed(i64::from_be_bytes(
                                        body[11..].try_into().unwrap(),
                                    ))
                                })
                        })
                        .expect("active raid");
                replay.game.world.raids.list.push(Raid::new(1, centre, 3));
            } else if scene == "remove" {
                replay.game.world.raids.list.clear();
            }
            replay.tick();
            let actual: Vec<_> = replay
                .seen
                .take()
                .unwrap()
                .into_iter()
                .filter_map(|(_, body)| {
                    let mut reader = Reader::new(&body);
                    if reader.varint().unwrap() != clientbound::DEBUG_CHUNK_VALUE
                        || reader.i64().unwrap() != 0
                    {
                        return None;
                    }
                    Some(reader.bytes(reader.remaining()).unwrap().to_vec())
                })
                .collect();
            let expected: Vec<_> = rows
                .lines()
                .filter_map(|line| {
                    let value = hex(line
                        .strip_prefix(scene)?
                        .strip_prefix("\tdebug/chunk_value\t0000000000000000")?);
                    (i32::from(value[0]) == debug_subscription::RAIDS).then_some(value)
                })
                .collect();
            assert_eq!(actual, expected, "{scene}");
        }
        replay.game.shutdown();
    }

    #[test]
    fn neighbour_overlay_matches_vanilla() {
        use glowberry_data::packets::play::clientbound;
        use glowberry_protocol::Reader;
        let Some(root) = std::env::var_os("GLOWBERRY_TICK_TRACE") else {
            return;
        };
        let rows =
            fs::read_to_string(std::path::Path::new(&root).join("perms/events.tsv")).unwrap();
        let mut checked = 0;
        for level in 0..=4 {
            let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
            replay.join("Alice");
            replay.arrive();
            replay.run("tp Alice 0 -60 0");
            replay.run("gamerule spawn_mobs false");
            replay.run("kill @e[type=!player]");
            let uuid = replay.game.players[0].uuid;
            {
                let mut admin = replay.game.shared.admin.write().unwrap();
                admin.deop(uuid);
                if level != 0 {
                    admin.grant(uuid, "Alice".into(), level);
                }
            }
            replay.game.handle_packet(
                0,
                play::Serverbound::DebugSubscriptions(play::DebugSubscriptions {
                    neighbours: true,
                    events: true,
                    ..Default::default()
                }),
            );
            for row in rows.lines() {
                let mut fields = row.split('\t');
                if fields.next().unwrap().parse::<u8>().unwrap() != level {
                    continue;
                }
                let line = fields.next().unwrap();
                replay.seen = Some(Vec::new());
                replay.run(line);
                replay.tick();
                replay.receive();
                let packets: Vec<_> = replay
                    .seen
                    .take()
                    .unwrap()
                    .into_iter()
                    .filter_map(|(_, body)| {
                        let mut reader = Reader::new(&body);
                        (reader.varint().unwrap() == clientbound::DEBUG_EVENT)
                            .then(|| reader.bytes(reader.remaining()).unwrap().to_vec())
                    })
                    .collect();
                assert_eq!(packets, fields.map(hex).collect::<Vec<_>>(), "{row}");
                checked += 1;
            }
            replay
                .game
                .handle_packet(0, play::Serverbound::DebugSubscriptions(Default::default()));
            assert!(replay.game.world.debug_events.is_none());
            replay.game.shutdown();
        }
        assert_eq!(checked, 45);
    }

    #[test]
    fn debug_subscriptions_follow_the_operator_until_deop_or_logout() {
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.join("Bob");
        replay.arrive();
        let request = play::DebugSubscriptions {
            neighbours: true,
            events: true,
            tick_chart: true,
            ..Default::default()
        };
        replay.run("op Alice");
        replay.run("deop Bob");
        replay.game.subscribe_chart(0, request);
        replay
            .game
            .world
            .debug_events
            .as_mut()
            .unwrap()
            .push(play::DebugEvent::Game(0, [0.; 3]));
        replay.game.subscribe_chart(1, request);
        assert_eq!(
            replay
                .game
                .world
                .debug_events
                .as_ref()
                .unwrap()
                .pending
                .len(),
            1
        );
        replay.run("deop Alice");
        assert!(replay.game.world.debug_events.is_none());
        assert!(replay.game.tick_chart.is_none());
        replay.run("op Alice");
        replay.game.subscribe_chart(0, request);
        let player = replay.game.take_player(0, Dimension::Nether);
        replay.game.add_player(player);
        assert!(replay.game.world.debug_events.is_some());
        replay.leave("Alice");
        assert!(replay.game.open_worlds().all(|w| w.debug_events.is_none()));
        assert!(replay.game.tick_chart.is_none());
        replay.game.shutdown();
    }

    #[test]
    fn tick_chart_matches_vanilla() {
        use bytes::BytesMut;
        use glowberry_data::packets::play::{clientbound, serverbound};
        use glowberry_protocol::{Reader, WriteExt};

        let Some(root) = std::env::var_os("GLOWBERRY_TICK_TRACE") else {
            return;
        };
        let trace =
            fs::read_to_string(std::path::Path::new(&root).join("diagnostics/diagnostics.tsv"))
                .unwrap();
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        let mut checked = 0;
        for row in trace.split("\nsubscribe\t").skip(1) {
            let mut rows = row.lines();
            let (op, kinds) = rows.next().unwrap().split_once('\t').unwrap();
            if op == "False" {
                replay
                    .game
                    .shared
                    .admin
                    .write()
                    .unwrap()
                    .deop(Uuid::from_u128(1));
            }
            let kinds: Vec<i32> = serde_json::from_str(kinds).unwrap();
            let mut request = BytesMut::new();
            request.put_varint(serverbound::DEBUG_SUBSCRIPTION_REQUEST);
            request.put_varint(kinds.len() as i32);
            for kind in kinds {
                request.put_varint(kind);
            }
            replay
                .game
                .handle_packet(0, play::Serverbound::decode(&request).unwrap());
            replay.seen = Some(Vec::new());
            replay.tick();
            replay
                .game
                .record_tick(Duration::from_millis(2), Duration::from_millis(1));
            replay.receive();
            // A single sample can already be in flight at unsubscribe.
            let expected = rows.find_map(|row| {
                let (count, bytes) = row
                    .strip_prefix("subscribed\tdebug_sample\t")?
                    .split_once('\t')?;
                (count.parse::<u32>().unwrap() > 1).then(|| hex(bytes))
            });
            let mut sent = 0;
            for (_, body) in replay.seen.take().unwrap() {
                let mut r = Reader::new(&body);
                if r.varint().unwrap() != clientbound::DEBUG_SAMPLE {
                    continue;
                }
                let mut sample = Reader::new(expected.as_deref().expect("subscribed operator"));
                assert_eq!(r.varint().unwrap(), sample.varint().unwrap());
                let [total, tick, tasks, idle] = std::array::from_fn(|_| r.i64().unwrap());
                assert_eq!([tick, tasks], [2_000_000, 1_000_000]);
                assert_eq!(total, tick + tasks + idle);
                sample.bytes(32).unwrap();
                assert_eq!(r.varint().unwrap(), sample.varint().unwrap());
                assert_eq!(r.remaining(), 0);
                sent += 1;
            }
            assert_eq!(sent, usize::from(expected.is_some()));
            checked += 1;
        }
        assert_eq!(checked, 8);
        replay.game.shutdown();
    }

    #[test]
    fn perf_finishes_on_the_next_tick_and_reports_only_once() {
        let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
        replay.join("Alice");
        replay.arrive();
        replay.frozen = true;
        for manual in [true, false] {
            let (_, result) = replay.value("perf start");
            assert_eq!(result, ["1", "0"]);
            if manual {
                assert_eq!(replay.value("perf start").1, ["1", "0"]);
                assert_eq!(replay.value("perf stop").1, ["0", "0"]);
                replay.tick();
                replay
                    .game
                    .record_tick(Duration::from_millis(1), Duration::ZERO);
                assert_eq!(replay.value("perf start").1, ["0", "0"]);
                for _ in 0..2 {
                    let (chat, outcome) = replay.value("perf stop");
                    assert!(chat.is_empty());
                    assert_eq!(outcome, ["1", "0"]);
                }
            } else {
                replay
                    .game
                    .shared
                    .admin
                    .write()
                    .unwrap()
                    .deop(Uuid::from_u128(1));
                let p = replay.game.diagnostics.perf.as_mut().unwrap();
                p.began = p.began - Duration::from_secs(10);
            }
            replay.tick();
            replay
                .game
                .record_tick(Duration::from_millis(7), Duration::ZERO);
            let messages = replay.chat();
            assert_eq!(messages.len(), 2);
            assert!(plain(&messages[0]).starts_with("Stopped performance profiling"));
            let saved = plain(&messages[1]);
            let name = saved.strip_prefix("Created debug report in ").unwrap();
            let path = replay.dir.path().join("debug").join(name);
            assert!(
                fs::read_to_string(path)
                    .unwrap()
                    .contains("longest 7.000 ms")
            );
            assert!(!replay.game.diagnostics.running_perf());
        }
        replay.game.shutdown();
    }

    #[test]
    fn diagnostics_match_vanilla() {
        replay_diagnostics("diagnostics", 13);
    }

    #[test]
    fn diagnostic_limits_match_vanilla() {
        replay_diagnostics("diagnostic_limits", 10);
    }

    fn replay_diagnostics(mode: &str, count: usize) {
        let Some(root) = std::env::var_os("GLOWBERRY_TICK_TRACE") else {
            return;
        };
        let root = std::path::Path::new(&root).join(mode);
        let text = fs::read_to_string(root.join(format!("{mode}.tsv"))).unwrap();
        let dir = tempfile::tempdir().unwrap();
        copy(&root.join("packs/server"), &dir.path().join("datapacks"));
        let mut replay = Replay::open(
            dir,
            r#"{"level-type":"minecraft:flat","function-permission-level":4}"#,
        );
        replay.join("Alice");
        replay.arrive();
        let mut rows = text
            .lines()
            .map(|row| row.split('\t').collect::<Vec<_>>())
            .peekable();
        let mut checked = 0;
        while let Some(row) = rows.next() {
            if row[0] == "do" {
                replay.run(row[1]);
            }
            if row[0] != "value" || row[1] == "version" {
                continue;
            }
            let line = row[1];
            if line.starts_with("jfr ") {
                break;
            }
            let (ours, outcome) = replay.value(line);
            let mut expected = Vec::new();
            while let Some(reply) = rows.next_if(|row| row[0] == "reply") {
                expected.extend(component(&hex(reply[1])));
            }
            let result = rows.next().unwrap();
            assert_eq!(result[0], "outcome");
            assert_eq!(outcome[0], result[1], "{line}");
            if line != "debug stop" || outcome[0] == "0" {
                assert_eq!(outcome[1], result[2], "{line}");
            }
            assert_eq!(ours.len(), expected.len(), "{line}");
            for (got, wanted) in ours.iter().zip(&expected) {
                let got = plain(got);
                let wanted = plain(wanted);
                if let Some((description, _)) = wanted.split_once("debug-trace-") {
                    let name = got.strip_prefix(description).unwrap();
                    let trace =
                        fs::read_to_string(replay.dir.path().join("debug").join(name)).unwrap();
                    match line {
                        "debug function t:macro" => assert!(trace.is_empty()),
                        "debug function t:wait" => {
                            assert!(
                                trace.contains("Failed ") && trace.contains("Result 1"),
                                "{trace}"
                            );
                        }
                        "debug function t:plain" | "debug function t:skip" => {
                            assert!(!trace.is_empty())
                        }
                        _ => assert!(trace.contains("say one") && trace.contains("say two")),
                    }
                } else if wanted.starts_with("Stopped tick profiling") {
                    assert!(got.starts_with("Stopped tick profiling"), "{got}");
                } else {
                    assert_eq!(got, wanted, "{line}");
                }
            }
            if line == "debug function t:loop" {
                let traces = fs::read_dir(replay.dir.path().join("debug")).unwrap();
                assert!(traces.filter_map(Result::ok).any(|entry| {
                    fs::read_to_string(entry.path())
                        .unwrap()
                        .matches("function t:loop")
                        .count()
                        > 1
                }));
            }
            replay.tick();
            replay
                .game
                .record_tick(Duration::from_millis(2), Duration::ZERO);
            checked += 1;
        }
        assert_eq!(checked, count);
        replay.game.shutdown();
    }
}
