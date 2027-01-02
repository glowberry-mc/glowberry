//! `player-idle-timeout`, `pause-when-empty-seconds` and
//! `max-chained-neighbor-updates` in a running game. The replays in
//! `tools/settings-probe` compare a whole server with vanilla.
use super::{
    super::{
        commands::{console, probe_run},
        entity_chunks::tests::{join_probe, load, open_config, open_game_on_threads},
    },
    *,
};
use crate::{
    config::{Config, LevelType},
    entity::mob::MobRegistry,
};

const MINUTE: Duration = Duration::from_secs(60);

fn flat(dir: &std::path::Path, change: impl FnOnce(&mut Config)) -> Game {
    let mut config = Config {
        world: dir.to_owned(),
        level_type: LevelType::Flat,
        generate_structures: false,
        seed: Some(42),
        online_mode: false,
        ..Config::default()
    };
    change(&mut config);
    open_config(config, MobRegistry::vanilla())
}

#[test]
fn adventure_and_spectator_defaults_respawn_at_the_centre_of_the_spawn_square() {
    for mode in ["adventure", "spectator"] {
        let dir = tempfile::tempdir().unwrap();
        let mut game = flat(dir.path(), |_| {});
        load(&mut game, ChunkPos { x: 0, z: 0 });
        console(&mut game, &format!("defaultgamemode {mode}"));
        console(&mut game, "setworldspawn 4 -60 6 67 -23");
        console(&mut game, "gamerule respawn_radius 3");
        let _packets = join_probe(&mut game, [8., -60., 8.]);
        game.acknowledge_spawn(0);
        game.kill(0);
        game.rng = crate::rng::Rng::seeded(42);
        game.respawn(0);
        game.run_travels();
        assert!(!game.players[0].vitals.is_dead());
        assert_eq!(game.players[0].position, [4.5, -60., 6.5]);
        game.shutdown();
    }
}

#[test]
fn first_join_finds_the_only_dry_column_in_the_spawn_square() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "setworldspawn 8 70 8");
    console(&mut game, "gamerule respawn_radius 1");
    console(&mut game, "fill 7 -60 7 9 -60 9 water");
    console(&mut game, "setblock 9 -60 7 stone");
    let (join, _packets) = queued_join(1, Uuid::new_v4(), "Alice");
    game.receive(join);
    game.finish_input();
    finish_join(&mut game, 1);
    assert_eq!(game.players[0].position, [9.5, -59., 7.5]);
}

#[test]
fn spawn_near_or_outside_the_border_forces_radius_one() {
    for (centre, width, radius, x) in [
        (8.5, 1, 2, 9.5),
        (8.0, 2, 0, 9.5),
        (8.5, 4, 0, 9.5),
        (8.0, 4, 0, 8.5),
        (45.0, 4, 0, 9.5),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut game = flat(dir.path(), |_| {});
        load(&mut game, ChunkPos { x: 0, z: 0 });
        console(&mut game, "setworldspawn 8 70 8");
        console(
            &mut game,
            &format!("worldborder center {centre:.1} {centre:.1}"),
        );
        console(&mut game, &format!("worldborder set {width}"));
        console(&mut game, &format!("gamerule respawn_radius {radius}"));
        console(&mut game, "fill 6 -60 6 10 -60 10 water");
        console(&mut game, "setblock 9 -60 7 stone");
        let (join, _packets) = queued_join(1, Uuid::new_v4(), "Alice");
        game.receive(join);
        game.finish_input();
        finish_join(&mut game, 1);
        assert_eq!(game.players[0].position[0], x, "{centre} {width} {radius}");
    }
}

#[test]
fn first_join_only_searches_the_first_1024_columns() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    for x in 0..=2 {
        for z in 0..=2 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    console(&mut game, "setworldspawn 16 70 16");
    console(&mut game, "gamerule respawn_radius 16");
    console(&mut game, "fill 0 -60 0 32 -60 32 water");
    // Row 31 starts at index 1023. Only its first column is in range.
    console(&mut game, "setblock 1 -60 31 stone");
    let (join, _alice) = queued_join(1, Uuid::new_v4(), "Alice");
    game.receive(join);
    game.finish_input();
    finish_join(&mut game, 1);
    assert_eq!(game.players[0].position, [16.5, -59., 16.5]);

    console(&mut game, "setblock 0 -60 31 stone");
    let (join, _bob) = queued_join(2, Uuid::new_v4(), "Bob");
    game.receive(join);
    game.finish_input();
    finish_join(&mut game, 2);
    assert_eq!(game.players[1].position, [0.5, -59., 31.5]);
}

#[test]
fn a_player_who_does_nothing_is_disconnected() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |config| config.player_idle_timeout.set(1));
    let mut packets = join_probe(&mut game, [0.5, 200., 0.5]);
    game.players[0].awaiting_teleport = None;
    let ago = |game: &mut Game| {
        game.players[0].last_active = Instant::now() - MINUTE * 2;
    };

    // Any sign of life starts the minute again.
    ago(&mut game);
    game.handle_packet(0, play::Serverbound::Punch);
    game.tick();
    assert_eq!(game.players.len(), 1);
    // Looking about on the spot is none.
    ago(&mut game);
    let position = game.players[0].position;
    game.move_player(
        0,
        play::MovePlayer {
            position: Some(position),
            rotation: Some([90., 10.]),
            on_ground: true,
        },
    );
    while packets.try_recv().is_ok() {}
    game.tick();
    assert!(game.players.is_empty());
    let mut sent = std::iter::from_fn(|| packets.try_recv().ok());
    let kick = b"multiplayer.disconnect.idling";
    assert!(sent.any(|packet| packet.windows(kick.len()).any(|part| part == kick)));

    // Steering a boat counts, sitting in one doesn't.
    let _packets = join_probe(&mut game, [0.5, -60., 0.5]);
    game.players[0].awaiting_teleport = None;
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "summon oak_boat 0.5 -60 0.5 {NoGravity:1b}");
    let boat = "@e[type=oak_boat,limit=1]";
    console(&mut game, &format!("ride ZombieProbe mount {boat}"));
    assert_ne!(game.players[0].controls.vehicle, 0);
    game.players[0].awaiting_teleport = None;
    for (x, stays) in [(0.6, true), (0.6, false)] {
        ago(&mut game);
        let report = play::VehiclePosition {
            position: [x, -60., 0.5],
            rotation: [0.; 2],
        };
        game.handle_packet(0, play::Serverbound::MoveVehicle(report, true));
        game.tick();
        assert_eq!(game.players.len() == 1, stays);
    }

    // Zero is off, and the command changes it at once.
    let _packets = join_probe(&mut game, [0.5, 200., 0.5]);
    console(&mut game, "setidletimeout 0");
    ago(&mut game);
    game.tick();
    assert_eq!(game.players.len(), 1);
    console(&mut game, "setidletimeout 1");
    game.tick();
    assert!(game.players.is_empty());
}

fn pass(game: &mut Game, ticks: u32) {
    for _ in 0..ticks {
        game.consider_pause();
        game.tick();
    }
}

/// Runs a paused game until its thread would sleep.
fn settle(game: &mut Game) -> Duration {
    (0..1000)
        .find_map(|_| {
            pass(game, 1);
            game.rest()
        })
        .expect("the game never settled")
}

#[test]
fn pausing_releases_frozen_pearl_chunks_in_every_dimension() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |config| config.pause_when_empty_seconds.set(1));
    game.set_frozen(true);
    for dimension in [Dimension::Nether, Dimension::Overworld] {
        game.enter(dimension);
        game.entities
            .pearl_holds
            .push((ChunkPos { x: 0, z: 0 }, i64::MAX));
    }
    pass(&mut game, 19);
    assert_eq!(game.entities.pearl_holds.len(), 1);
    pass(&mut game, 1);
    assert!(game.entities.pearl_holds.is_empty());
    assert!(
        game.parked
            .iter()
            .all(|d| d.entities.pearl_holds.is_empty())
    );
    game.shutdown();
}

#[test]
fn an_empty_world_pauses_and_a_join_wakes_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |config| config.pause_when_empty_seconds.set(2));
    let packets = join_probe(&mut game, [0.5, 200., 0.5]);
    pass(&mut game, 100);
    let ran = game.world.game_time();
    assert!(ran >= 100, "it paused with somebody online");
    game.leave(1, None);
    drop(packets);
    pass(&mut game, 200);
    // The fortieth tick is the first to stand still.
    assert_eq!(game.world.game_time(), ran + 39);

    // Nothing is left to do, so only an event wakes the thread.
    assert_eq!(settle(&mut game), Duration::MAX);
    // A change is saved within the time between two autosaves.
    console(&mut game, "time set 6000");
    let wake = settle(&mut game);
    assert!((MINUTE * 4..=MINUTE * 5).contains(&wake), "{wake:?}");
    assert_eq!(game.world.game_time(), ran + 39);

    let _packets = join_probe(&mut game, [0.5, 200., 0.5]);
    pass(&mut game, 10);
    assert!(game.rest().is_none());
    assert_eq!(game.world.game_time(), ran + 49);
}

#[test]
fn a_join_where_everything_is_loaded_ends_the_pause() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |config| {
        config.pause_when_empty_seconds.set(1);
        config.view_distance.set(2);
    });
    console(&mut game, "forceload add -80 -80 80 80");
    settle(&mut game);
    let stood = game.world.game_time();
    let (join, _packets) = queued_join(1, Uuid::new_v4(), "Alice");
    let (send, events) = std::sync::mpsc::channel();
    send.send(join).unwrap();
    let mut handling = Duration::ZERO;
    assert!(handle_next(
        &mut game,
        &events,
        Duration::ZERO,
        &mut handling
    ));
    assert!(game.handle_queued(&events));
    // The tick they join in was already standing still.
    while game.online() == 0 {
        pass(&mut game, 1);
        assert_eq!(game.rest(), None);
    }
    assert_eq!(game.world.waiting_chunks(), 0);
    pass(&mut game, 5);
    assert_eq!(game.world.game_time(), stood + 5);
}

#[test]
fn what_a_paused_tick_finishes_is_seen_to_before_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |config| config.pause_when_empty_seconds.set(1));
    pass(&mut game, 19);
    // It waits for the chunk in the middle, so the pause and its save come
    // first.
    load(&mut game, ChunkPos { x: 0, z: 0 });
    load(&mut game, ChunkPos { x: 2, z: 0 });
    console(&mut game, "fill 1 100 1 40 100 1 glowstone");
    assert_eq!(game.later.len(), 1);
    assert_ne!(settle(&mut game), Duration::MAX, "nothing would save it");
    assert_eq!(game.world.loaded_chunks(), 0);

    // The deferred fill's light survives unload. The next edit can still
    // take it away after the pause released the lighting scratch.
    for x in 0..=2 {
        load(&mut game, ChunkPos { x, z: 0 });
    }
    let above = BlockPos::new(24, 101, 1);
    assert_eq!(game.world.block_light(above), 14);
    console(&mut game, "fill 1 100 1 40 100 1 air");
    settle(&mut game);
    load(&mut game, ChunkPos { x: 1, z: 0 });
    assert_eq!(game.world.block_light(above), 0);

    // With its last chunk let go the Nether has nothing to stay open for.
    let nether = "execute in the_nether run forceload";
    console(&mut game, &format!("{nether} add 0 0"));
    settle(&mut game);
    assert!(game.is_open(Dimension::Nether));
    console(&mut game, &format!("{nether} remove all"));
    settle(&mut game);
    assert!(!game.is_open(Dimension::Nether));
}

#[test]
fn entity_ranges_include_the_last_block_of_the_smaller_view() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| ());
    let centre = ChunkPos { x: 0, z: 0 };
    let _packets = join_probe(&mut game, [8.5, 100., 8.5]);
    load(&mut game, centre);
    console(&mut game, "gamerule spawn_mobs false");
    game.players[0].chunks.sent.insert(centre);
    for (name, limit) in [
        ("minecart", 80),
        ("cow", 80),
        ("snowball", 64),
        ("armor_stand", 80),
    ] {
        let slot = game
            .summon(
                &format!("minecraft:{name}"),
                [8.5, 160., 8.5],
                Default::default(),
            )
            .unwrap();
        for (server, client, edge) in [(5, 2, 32), (3, 6, 48), (5, 6, limit)] {
            game.shared.config.view_distance.set(server);
            let view = game.view_for(centre, client);
            let player = &mut game.players[0];
            player.view = view;
            for distance in [30, edge, edge + 1] {
                player.position[0] = 8.5 + f64::from(distance);
                assert_eq!(
                    items::visible(&game.entities, slot, player, 100),
                    distance <= edge,
                    "{name} server {server} client {client} distance {distance}"
                );
            }
        }
    }
}

/// As the settings probe recorded: a rider at any height counts, a vehicle
/// doesn't count for its riders.
#[test]
fn vehicles_and_knots_are_heard_of_as_far_as_vanillas() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| ());
    let _packets = join_probe(&mut game, [0.5, 100., 0.5]);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    game.players[0].chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    game.players[0].view.radius = 32;
    console(&mut game, "setblock 8 100 8 oak_fence");
    let still = "NoAI:1b,NoGravity:1b";
    let on = |riders: &str| format!("bat 8.5 100 8.5 {{{still},Passengers:[{riders}]}}");
    let pig = format!("{{id:pig,{still}}}");
    let tower = format!("{{id:bat,{still},Passengers:[{{id:minecart,Passengers:[{pig}]}}]}}");
    let mut heard = |summon: &str| {
        console(&mut game, &format!("summon {summon}"));
        game.tick();
        let mut slots = (0..game.entities.len()).map(|index| game.entities.at(index));
        let entity = slots.find(|slot| slot.is_mob()).unwrap();
        let entity = slots.find(|&s| game.entities.is_knot(s)).unwrap_or(entity);
        let ranges = [100, 50, 10].map(|percentage| {
            let player = &mut game.players[0];
            (0..500).rfind(|&away| {
                player.position = [8.5 + f64::from(away), 100., 8.5];
                items::visible(&game.entities, entity, player, percentage)
            })
        });
        console(&mut game, "kill @e[type=!player]");
        (0..30).for_each(|_| game.tick());
        ranges.map(Option::unwrap)
    };
    assert_eq!(heard(&on("")), [80, 40, 8]);
    assert_eq!(heard(&on(&pig)), [160, 80, 16]);
    assert_eq!(heard(&on(&tower)), [160, 80, 16]);
    let carrier = format!("pig 8.5 100 8.5 {{{still},leash:[I;8,100,8]}}");
    assert_eq!(heard(&carrier), [160, 80, 16]);
}

#[test]
fn a_kill_during_a_pause_loses_nothing_from_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |config| config.pause_when_empty_seconds.set(1));
    let here = ChunkPos { x: 0, z: 0 };
    load(&mut game, here);
    console(&mut game, "forceload add 0 0");
    console(&mut game, "setblock 1 100 1 gold_block");
    settle(&mut game);
    // An IO thread goes on writing while the game's sleeps. This one shares it.
    pass(&mut game, 5);
    // What is on disk now is all a kill would leave.
    let killed = tempfile::tempdir().unwrap();
    copy(dir.path(), killed.path());
    let mut game = open_game_on_threads(killed.path());
    load(&mut game, here);
    let gold = "execute if block 1 100 1 gold_block";
    assert_eq!(probe_run(&mut game, gold), [Some(1)]);
    game.shutdown();
}

/// A block of redstone at the end of a line of wire. The lengths and places
/// are vanilla's.
#[test]
fn one_change_sets_off_as_many_updates_as_the_limit_allows() {
    for (limit, lit, dropped) in [
        (0, 0, Some([-1, -60, 8])),
        (1, 1, Some([0, -60, 8])),
        (7, 1, Some([1, -59, 8])),
        (30, 4, Some([3, -60, 9])),
        (100, 9, Some([7, -60, 8])),
        (-1, 14, None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut game = flat(dir.path(), |config| {
            config.max_chained_neighbour_updates = limit;
        });
        load(&mut game, ChunkPos { x: 0, z: 0 });
        load(&mut game, ChunkPos { x: -1, z: 0 });
        for x in 1..15 {
            console(&mut game, &format!("setblock {x} -60 8 redstone_wire"));
        }
        game.changes.take_dropped();
        console(&mut game, "setblock 0 -60 8 redstone_block");
        let skipped = game.changes.take_dropped();
        assert_eq!(skipped.map(|pos| [pos.x, pos.y, pos.z]), dropped, "{limit}");
        for x in 1..15 {
            let power = if x <= lit { 16 - x } else { 0 };
            let wire = format!("execute if block {x} -60 8 redstone_wire[power={power}]");
            assert_eq!(probe_run(&mut game, &wire), [Some(1)], "{limit}: {wire}");
        }
    }
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

#[test]
fn first_join_releases_searched_chunks_after_an_unload() {
    for quit in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut game = flat(dir.path(), |config| {
            config.generator_settings = r#"{"biome":"minecraft:plains","layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:water","height":5}],"structure_overrides":[]}"#.into();
        });
        console(&mut game, "setworldspawn 4096 -50 4096");
        console(&mut game, "gamerule respawn_radius 1000");
        let (join, _packets) = queued_join(1, Uuid::new_v4(), "Alice");
        game.receive(join);
        game.finish_input();
        let mut wait = crate::world::wait::Wait::new("first spawn");
        while game.joining[0].requested.len() < 3 {
            wait.on_world(&game.world);
            game.world.tick();
            game.finish_joins();
        }
        let first = game.joining[0].requested[0];
        game.unload_chunks();
        assert!(game.world.loaded(first).is_some());
        if quit {
            game.handle(Event::Leave { conn: 1 });
        } else {
            game.shared.config.max_players.set(0);
        }
        game.finish_joins();
        game.unload_chunks();
        assert!(game.world.loaded(first).is_none());
        game.shutdown();
    }
}

#[test]
fn first_join_faces_world_spawn_but_rejoining_keeps_the_saved_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    console(&mut game, "setworldspawn 4 -60 6 540 -100");
    let uuid = Uuid::new_v4();
    let (join, _packets) = queued_join(1, uuid, "Alice");
    game.receive(join);
    game.finish_input();
    finish_join(&mut game, 1);
    let player = &mut game.players[0];
    assert_eq!([player.yaw, player.pitch], [-180., -90.]);
    player.yaw = 31.;
    player.pitch = 8.;
    game.leave(1, None);
    let (join, _next) = queued_join(2, uuid, "Alice");
    game.receive(join);
    game.finish_input();
    finish_join(&mut game, 2);
    let player = &game.players[0];
    assert_eq!([player.yaw, player.pitch], [31., 8.]);
    game.shutdown();
}

#[test]
fn unreadable_player_scattered_without_overwriting_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "setworldspawn 8 70 8");
    console(&mut game, "gamerule respawn_radius 1");
    console(&mut game, "fill 7 -60 7 9 -60 9 water");
    console(&mut game, "setblock 9 -60 7 stone");
    let uuid = Uuid::new_v4();
    let folder = dir.path().join("players/data");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("{uuid}.dat"));
    std::fs::write(&file, b"unreadable").unwrap();
    let (join, _packets) = queued_join(1, uuid, "Alice");
    game.receive(join);
    game.finish_input();
    finish_join(&mut game, 1);
    assert_eq!(game.players[0].position, [9.5, -59., 7.5]);
    assert!(game.players[0].data.is_none());
    game.shutdown();
    assert_eq!(std::fs::read(file).unwrap(), b"unreadable");
}

#[test]
fn saved_world_spawn_uses_the_dimension_and_checks_clearance_from_the_saved_height() {
    for (dim, roof, y, expected) in [
        (Dimension::Nether, "stone", 95, 91.),
        (Dimension::Nether, "lava", 119, 125.),
        (Dimension::Nether, "stone", 160, 125.),
        (Dimension::End, "stone", 95, 125.),
        (Dimension::Overworld, "water", 95, 91.),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut game = flat(dir.path(), |_| {});
        console(&mut game, "gamerule respawn_radius 0");
        game.enter(dim);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        console(
            &mut game,
            &format!("execute in {} run setworldspawn 8 {y} 8", dim.id()),
        );
        game.shutdown();

        let mut game = flat(dir.path(), |_| {});
        game.enter(dim);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        for command in [
            "fill 8 91 8 8 200 8 air",
            "setblock 8 90 8 stone",
            &format!("fill 8 120 8 8 124 8 {roof}"),
        ] {
            console(&mut game, &format!("execute in {} run {command}", dim.id()));
        }
        game.enter(Dimension::Overworld);
        let (join, _packets) = queued_join(1, Uuid::new_v4(), "Alice");
        game.receive(join);
        game.finish_input();
        finish_join(&mut game, 1);
        assert_eq!(game.dimension(), dim);
        assert_eq!(game.players[0].position, [8.5, expected, 8.5]);
        game.acknowledge_spawn(0);
        game.kill(0);
        game.respawn(0);
        game.run_travels();
        assert!(!game.players[0].vitals.is_dead());
        assert_eq!(game.players[0].position, [8.5, expected, 8.5]);
        game.shutdown();
    }
}

#[test]
fn respawn_radius_uses_the_destination_border() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for line in [
        "setworldspawn 8 170 8",
        "gamerule respawn_radius 2",
        "fill 6 150 6 10 150 10 water",
        "setblock 10 160 10 stone",
        "execute in the_nether run worldborder set 2",
    ] {
        console(&mut game, line);
    }
    let _packets = join_probe(&mut game, [8., -60., 8.]);
    game.change_dimension(0, Dimension::Nether, [8., 160., 8.], [0.; 2], false);
    game.acknowledge_spawn(0);
    game.kill(0);
    game.respawn(0);
    game.run_travels();
    game.locate(1).unwrap();
    assert_eq!(game.dimension(), Dimension::Overworld);
    assert_eq!(game.players[0].position, [10.5, 161., 10.5]);
    game.shutdown();
}

#[test]
fn outside_the_border_only_respawns_move_to_the_border_centre() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    for x in [0, 2] {
        load(&mut game, ChunkPos { x, z: x });
    }
    for line in [
        "setworldspawn 8 100 8",
        "worldborder center 40.5 40.5",
        "worldborder set 10",
        "gamerule respawn_radius 0",
        "fill 38 160 38 42 160 42 water",
        "setblock 42 165 42 stone",
    ] {
        console(&mut game, line);
    }
    let (join, _packets) = queued_join(1, Uuid::new_v4(), "Alice");
    game.receive(join);
    game.finish_input();
    finish_join(&mut game, 1);
    assert!((7.5..=9.5).contains(&game.players[0].position[0]));
    for (radius, expected) in [(0, [40.5, 161., 40.5]), (2, [42.5, 166., 42.5])] {
        console(&mut game, &format!("gamerule respawn_radius {radius}"));
        game.acknowledge_spawn(0);
        game.kill(0);
        game.respawn(0);
        game.run_travels();
        assert_eq!(game.players[0].position, expected);
    }
    game.shutdown();
}

#[test]
fn moving_world_spawn_does_not_redirect_a_pending_respawn() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    console(&mut game, "setworldspawn 4096 -50 4096 37 18");
    console(&mut game, "gamerule respawn_radius 0");
    let _packets = join_probe(&mut game, [8., -60., 8.]);
    game.acknowledge_spawn(0);
    game.kill(0);
    game.respawn(0);
    game.run_travels();
    assert!(game.players[0].vitals.is_dead());
    console(
        &mut game,
        "execute in the_end run setworldspawn 24 139 8 82 25",
    );
    game.enter(Dimension::Overworld);
    game.world.wait_for_chunks();
    game.run_travels();
    assert_eq!(game.dimension(), Dimension::Overworld);
    let player = &game.players[0];
    assert_eq!(player.position, [4096.5, -60., 4096.5]);
    assert_eq!([player.yaw, player.pitch], [37., 18.]);
    game.shutdown();
}

#[test]
fn centre_fallback_can_stand_in_a_waterlogged_plant() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    load(&mut game, ChunkPos { x: 0, z: 0 });
    console(&mut game, "setworldspawn 8 123 8");
    console(&mut game, "gamerule respawn_radius 0");
    console(&mut game, "setblock 8 90 8 stone");
    for (kind, y) in [
        ("water", 92.),
        ("lava", 92.),
        ("seagrass", 91.),
        ("kelp", 91.),
        ("bubble_column", 91.),
        ("oak_sign[waterlogged=true]", 91.),
        ("oak_slab[waterlogged=true]", 92.),
    ] {
        console(&mut game, &format!("setblock 8 91 8 {kind}"));
        let (join, _packets) = queued_join(1, Uuid::new_v4(), "Alice");
        game.receive(join);
        game.finish_input();
        finish_join(&mut game, 1);
        assert_eq!(game.players[0].position[1], y, "{kind}");
        game.leave(1, None);
    }
    game.shutdown();
}

#[test]
fn missing_player_dimension_keeps_the_position_in_the_spawn_dimension() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = flat(dir.path(), |_| {});
    console(&mut game, "execute in the_end run setworldspawn 8 140 8");
    for dim in [
        None,
        Some("minecraft:nowherezz"),
        Some("otherpack:overworld"),
    ] {
        let uuid = Uuid::new_v4();
        let mut data = PlayerData::new(uuid.as_u128(), WORLD_VERSION);
        data.set_pos([7.5, 75., 9.5]);
        if let Some(id) = dim {
            data.set_dimension(id);
        }
        data.write(dir.path(), uuid.as_u128()).unwrap();
        let (join, _packets) = queued_join(1, uuid, "Alice");
        game.receive(join);
        game.finish_input();
        finish_join(&mut game, 1);
        assert_eq!(game.dimension(), Dimension::End, "{dim:?}");
        assert_eq!(game.players[0].position, [7.5, 75., 9.5]);
        game.leave(1, None);
        game.enter(Dimension::Overworld);
    }
    game.shutdown();
}
