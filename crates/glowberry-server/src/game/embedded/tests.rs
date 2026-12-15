use super::*;
use crate::world::chunk::{ChunkPacket, ChunkPos};
use glowberry_data::block;
use glowberry_protocol::packets::block::BlockPos;

fn flat() -> Settings {
    let mut settings = Settings::new(42, 123, || Duration::from_secs(100));
    settings.level_type = LevelType::Flat;
    settings.game_mode = GameMode::Creative;
    settings.view_distance = 2;
    settings.generate_structures = false;
    settings
        .game_rules
        .push(("spawn_mobs".into(), RuleValue::Bool(false)));
    settings
}

#[test]
fn save_all_captures_the_block_before_a_later_command_in_the_same_tick() {
    let mut host = Embedded::open(Content(()), flat()).unwrap();
    let player = host.join("Builder", true).unwrap();
    host.tick();
    host.tick();
    host.command(player, "setblock 1 -58 1 stone").unwrap();
    host.command(player, "save-all").unwrap();
    host.command(player, "setblock 1 -58 1 glass").unwrap();
    for _ in 0..8 {
        host.tick();
    }
    // Read only what the ordinary save wrote. Taking a new snapshot first
    // would replace it with the current tick and hide a copy-on-write bug.
    let saved = host.files.snapshot().unwrap();
    let pos = BlockPos::new(1, -58, 1);
    assert_eq!(host.game.world.block(pos), block::GLASS);
    host.command(player, "setblock 1 -58 1 air").unwrap();
    let checkpoint = host.snapshot().unwrap();
    assert!(host.tick());
    assert_eq!(host.game.world.block(pos), block::AIR);
    for (files, expected) in [(saved, block::STONE), (checkpoint, block::GLASS)] {
        let mut restored = Embedded::restore(Content(()), flat(), files).unwrap();
        restored.join("Builder", true).unwrap();
        restored.tick();
        restored.tick();
        assert_eq!(restored.game.world.block(pos), expected);
    }
}

#[test]
fn rejoining_reads_the_last_player_save_without_loading_the_whole_view() {
    let mut settings = flat();
    settings.view_distance = 5;
    let mut host = Embedded::open(Content(()), settings).unwrap();
    let player = host.join("Builder", true).unwrap();
    host.command(player, "gamemode survival").unwrap();
    host.tick();
    let requested = host.game.world.waiting_chunks();
    assert!(requested > 64);
    host.leave(player);
    host.join("Builder", false).unwrap();
    assert_eq!(host.game.players[0].game_mode, GameMode::Survival);
    host.tick();
    assert!(host.game.world.loaded_chunks() < requested);
    host.tick();
    assert_eq!(host.game.world.loaded_chunks(), requested);
}

#[test]
fn nether_checkpoint_restores_the_player_and_closes_after_idle() {
    let mut host = Embedded::open(Content(()), flat()).unwrap();
    let player = host.join("Traveller", true).unwrap();
    host.command(
        player,
        "execute in minecraft:the_nether run tp @s 0.5 129 0.5",
    )
    .unwrap();
    let pos = BlockPos::new(1, 130, 1);
    for _ in 0..100 {
        host.tick();
        host.drain(player).unwrap();
        assert!(host.game.is_open(Dimension::Nether));
        host.game.enter(Dimension::Nether);
        if host.game.world.loaded(ChunkPos::of_block(pos)).is_some() {
            break;
        }
    }
    assert!(host.game.world.loaded(ChunkPos::of_block(pos)).is_some());
    host.command(player, "setblock 1 130 1 glass").unwrap();
    host.tick();
    let files = host.snapshot().unwrap();
    assert!(files.contains_key("dimensions/minecraft/the_nether/region/r.0.0.mca"));
    let mut restored = Embedded::restore(Content(()), flat(), files).unwrap();
    let player = restored.join("Traveller", true).unwrap();
    assert_eq!(restored.game.dimension(), Dimension::Nether);
    restored.tick();
    restored.tick();
    restored.game.enter(Dimension::Nether);
    assert_eq!(restored.game.world.block(pos), block::GLASS);
    restored.leave(player);
    for _ in 0..599 {
        restored.tick();
    }
    assert!(restored.game.is_open(Dimension::Nether));
    for _ in 0..40 {
        restored.tick();
    }
    assert!(!restored.game.is_open(Dimension::Nether));
    restored.finish().unwrap();
}

#[test]
fn seed_42_matches_disk_server_around_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let mut disk = World::open(&Config {
        world: dir.path().to_owned(),
        seed: Some(42),
        // TODO(fix/worldgen-determinism): remove the single worker and
        // serial requests once both hosts can replay the same decoration
        // order. See docs/worlddiff.md for the seed 42 divergence.
        worldgen_threads: 1,
        ..Config::default()
    })
    .unwrap();
    // The unit test binary already provides the same four images via dev-data.
    let mut local = Embedded::open(Content(()), Settings::new(42, 123, || Duration::ZERO)).unwrap();
    let mut external = scheduled(Settings::new(42, 123, || Duration::ZERO));
    let mut worker = WorldgenWorker::new(Content(()));
    assert_eq!(disk.spawn().pos, local.game.world.spawn().pos);
    let [x, _, z] = disk.spawn().pos;
    let centre = ChunkPos {
        x: x >> 4,
        z: z >> 4,
    };
    let view = crate::world::View {
        center: centre,
        radius: 2,
    };
    disk.set_views(vec![view]);
    local.game.world.set_views(vec![view]);
    external.game.world.set_views(vec![view]);
    // Give each pipeline the same sequence of tickets. Wait for each chunk
    // to settle so that we compare light with the same neighbours present.
    let positions = (-1..=1).flat_map(|dz| {
        (-1..=1).map(move |dx| ChunkPos {
            x: centre.x + dx,
            z: centre.z + dz,
        })
    });
    for pos in positions.clone() {
        let deadline = std::time::Instant::now() + Duration::from_secs(180);
        while disk.chunk(pos).is_none() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            disk.tick();
        }
        local.host.run(|| {
            let world = &mut local.game.world;
            while world.chunk(pos).is_none() {
                assert!(std::time::Instant::now() < deadline);
                world.tick();
            }
        });
        while external.game.world.chunk(pos).is_none() {
            assert!(std::time::Instant::now() < deadline);
            external.host.run(|| external.game.world.tick());
            while let Some(job) = external.take_worldgen_job() {
                external.complete_worldgen_job(&worker.run(job)).unwrap();
            }
        }
    }
    for pos in positions {
        let packet = |world: &World| {
            glowberry_protocol::encode(&ChunkPacket {
                pos,
                chunk: world.loaded(pos).unwrap(),
            })
        };
        let (expected, actual) = (packet(&disk), packet(&local.game.world));
        assert!(
            packet(&external.game.world) == actual,
            "worker packet at {pos:?}"
        );
        assert!(
            expected == actual,
            "chunk {pos:?} differs at byte {:?}",
            expected.iter().zip(&actual).position(|(a, b)| a != b)
        );
    }
    disk.shutdown();
    external.finish().unwrap();
    local.finish().unwrap();
}

fn scheduled(mut settings: Settings) -> Embedded {
    settings.external_worldgen = true;
    Embedded::open(Content(()), settings).unwrap()
}

fn request_square(server: &mut Embedded, radius: i32) {
    server.host.run(|| {
        let world = &mut server.game.world;
        world.set_views(vec![crate::world::View {
            center: ChunkPos { x: 0, z: 0 },
            radius: 2 * radius + 1,
        }]);
        for r in 0..=radius {
            for z in -r..=r {
                for x in -r..=r {
                    if x.abs().max(z.abs()) == r {
                        world.chunk(ChunkPos { x, z });
                    }
                }
            }
        }
        world.tick();
    });
}

#[test]
fn worker_loans_complete_out_of_order_and_checkpoint_before_promotion() {
    let mut settings = flat();
    settings.generate_structures = true;
    let mut server = scheduled(settings);
    let mut worker = WorldgenWorker::new(Content(()));
    request_square(&mut server, 0);
    let first = server.take_worldgen_job().unwrap();
    let second = server.take_worldgen_job().unwrap();
    assert!(server.snapshot().is_err());
    let reply = worker.run(second);
    server.complete_worldgen_job(&reply).unwrap();
    assert!(server.complete_worldgen_job(&reply).is_err());
    server.complete_worldgen_job(&worker.run(first)).unwrap();
    let mut stages = [0; 3];
    while let Some(job) = server.take_worldgen_job() {
        stages[usize::from(job.stage())] += 1;
        server.complete_worldgen_job(&worker.run(job)).unwrap();
    }
    assert_eq!(stages, [23, 9, 1]);
    assert_eq!(server.game.world.loaded_chunks(), 0);
    let checkpoint = server.snapshot().unwrap();
    server.host.run(|| server.game.world.tick());
    let pos = ChunkPos { x: 0, z: 0 };
    let region = glowberry_anvil::region::MemoryRegion::from_bytes(
        &checkpoint["dimensions/minecraft/overworld/region/r.0.0.mca"],
    )
    .unwrap();
    let saved = region.read(0, 0, || unreachable!()).unwrap().unwrap();
    let data = glowberry_anvil::ChunkData::from_bytes(&saved).unwrap();
    assert_eq!(&*data.status, "minecraft:features");
    assert!(!data.light_on);
    let mut restored = Embedded::restore(Content(()), flat(), checkpoint).unwrap();
    request_square(&mut restored, 0);
    for _ in 0..40 {
        if restored.game.world.loaded(pos).is_some() {
            break;
        }
        restored.host.run(|| restored.game.world.tick());
    }
    // Anvil compacts palettes in first-appearance order. Compare the
    // decoded columns and both light channels after the restart.
    let column = |host: &Embedded, at: BlockPos| {
        let world = &host.game.world;
        (world.block(at), world.sky_light(at), world.block_light(at))
    };
    assert!(restored.game.world.loaded(pos).is_some());
    for x in 0..16 {
        for z in 0..16 {
            for y in -64..320 {
                let at = BlockPos::new(x, y, z);
                assert_eq!(column(&restored, at), column(&server, at), "{at:?}");
            }
        }
    }
    server.finish().unwrap();
    restored.finish().unwrap();
}

#[test]
#[ignore = "release benchmark with isolated worker inputs"]
fn worldgen_host_benchmark() {
    use std::sync::mpsc::channel;
    for workers in [1, 4] {
        let mut server = scheduled(Settings::new(42, 123, || Duration::ZERO));
        let (results, replies) = channel();
        let mut idle = Vec::new();
        let mut threads = Vec::new();
        let mut inputs = Vec::new();
        for index in 0..workers {
            let (tx, jobs) = channel::<WorldgenJob>();
            inputs.push(tx);
            idle.push(index);
            let results = results.clone();
            threads.push(std::thread::spawn(move || {
                let mut worker = WorldgenWorker::new(Content(()));
                while let Ok(job) = jobs.recv() {
                    let stage = job.stage();
                    let result = worker.run(job);
                    results.send((index, stage, result)).unwrap();
                }
            }));
        }
        let mut stats = [[0usize; 5]; 3];
        let start = std::time::Instant::now();
        request_square(&mut server, 7);
        let mut active = 0;
        let mut count = 0usize;
        loop {
            while !idle.is_empty() {
                let Some(job) = server.take_worldgen_job() else {
                    break;
                };
                let row = &mut stats[job.stage() as usize];
                row[0] += 1;
                row[1] += job.as_ref().len();
                row[3] = row[3].max(job.as_ref().len());
                inputs[idle.pop().unwrap()].send(job).unwrap();
                active += 1;
            }
            if active > 0 {
                let (index, stage, reply) = replies.recv_timeout(Duration::from_secs(60)).unwrap();
                let row = &mut stats[usize::from(stage)];
                row[2] += reply.as_ref().len();
                row[4] = row[4].max(reply.as_ref().len());
                server.complete_worldgen_job(&reply).unwrap();
                idle.push(index);
                active -= 1;
                count += 1;
            }
            if active == 0 || count.is_multiple_of(16) {
                server.host.run(|| server.game.world.tick());
                if active == 0 && server.game.world.waiting_chunks() == 0 {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(180));
            }
        }
        assert_eq!(server.game.world.loaded_chunks(), 225);
        println!(
            "{workers} workers {:?}, count, input, output, max input, max output {stats:?}",
            start.elapsed()
        );
        drop(inputs);
        server.finish().unwrap();
        for thread in threads {
            thread.join().unwrap();
        }
    }
}

#[test]
fn lost_light_reply_can_be_reissued_after_failed_shutdown() {
    let mut settings = flat();
    settings.generate_structures = true;
    let mut server = scheduled(settings);
    let mut worker = WorldgenWorker::new(Content(()));
    request_square(&mut server, 0);
    let light = loop {
        let job = server.take_worldgen_job().unwrap();
        if job.stage() == 2 {
            break job;
        }
        server.complete_worldgen_job(&worker.run(job)).unwrap();
    };
    assert!(WorldgenReply::from_bytes(light.as_ref().to_vec()).is_err());
    let damaged = worker.run(light.clone()).into_bytes();
    assert!(WorldgenJob::from_bytes(damaged.clone()).is_err());
    for len in [0, damaged.len() - 1, damaged.len() + 1] {
        let mut bytes = damaged.clone();
        bytes.resize(len, 0);
        assert!(WorldgenReply::from_bytes(bytes).is_err());
    }
    let mut corrupt = damaged;
    corrupt[32] ^= 1;
    assert!(WorldgenReply::from_bytes(corrupt).is_err());
    assert!(server.snapshot().is_err());
    let Err(FinishError::Outstanding(mut server)) = server.finish() else {
        panic!("lost running server")
    };
    assert!(server.worldgen_in_flight());
    let mut replacement = WorldgenWorker::new(Content(()));
    let job = WorldgenJob::from_bytes(light.into_bytes()).unwrap();
    let reply = WorldgenReply::from_bytes(replacement.run(job).into_bytes()).unwrap();
    server.complete_worldgen_job(&reply).unwrap();
    assert!(!server.worldgen_in_flight());
    server.host.run(|| server.game.world.tick());
    assert_eq!(server.game.world.sky_light(BlockPos::new(0, 300, 0)), 15);
    server.finish().unwrap();
}

#[test]
fn serial_workers_match_inline_saved_chunks_including_storage_fallback() {
    let settings = || Settings::new(42, 123, || Duration::ZERO);
    let mut inline = Embedded::open(Content(()), settings()).unwrap();
    let mut external = scheduled(settings());
    let mut worker = WorldgenWorker::new(Content(()));
    let deadline = std::time::Instant::now() + Duration::from_secs(180);
    let mut forced = false;
    for server in [&mut inline, &mut external] {
        request_square(server, 4);
        // The inline driver admits 64 requests per pass. Admit the rest
        // of the 81 tickets before draining the external priority queue.
        server.host.run(|| server.game.world.tick_at(1));
        while server.game.world.waiting_chunks() != 0 {
            assert!(std::time::Instant::now() < deadline);
            while let Some(job) = server.take_worldgen_job() {
                worker.force_storage = !forced && job.stage() == 1;
                forced |= worker.force_storage;
                server.complete_worldgen_job(&worker.run(job)).unwrap();
            }
            // Install at the same game time so relative tick delays become
            // identical deadlines regardless of the number of scheduler passes.
            server.host.run(|| server.game.world.tick_at(1));
        }
    }
    assert!(forced);
    for z in -4..=4 {
        for x in -4..=4 {
            let pos = ChunkPos { x, z };
            let saved = |server: &Embedded| {
                let mut bytes = Vec::new();
                crate::world::embedded::save_bytes(
                    pos,
                    server.game.world.loaded(pos).unwrap(),
                    None,
                    1,
                    &mut bytes,
                )
                .unwrap();
                bytes
            };
            assert!(saved(&inline) == saved(&external), "saved chunk {pos:?}");
        }
    }
    inline.finish().unwrap();
    external.finish().unwrap();
}
