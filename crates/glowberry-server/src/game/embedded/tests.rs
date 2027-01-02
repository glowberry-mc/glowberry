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
fn client_chunk_ring_is_sent_and_released_in_the_embedded_host() {
    use glowberry_data::packets::play::{clientbound, serverbound};
    use glowberry_protocol::Reader;
    let mut host = Embedded::open(Content(()), flat()).unwrap();
    let player = host.join("Builder", true).unwrap();
    let mut wait = crate::world::wait::Wait::new("embedded chunk batches");
    let mut received = std::collections::HashSet::new();
    while host.game.players.is_empty()
        || !host.game.players[0].chunks.pending.is_empty()
        || host.game.world.waiting_chunks() != 0
    {
        wait.on_world(&host.game.world);
        assert!(host.tick());
        for body in host.drain(player).unwrap() {
            let mut r = Reader::new(&body);
            match r.varint().unwrap() {
                clientbound::LEVEL_CHUNK_WITH_LIGHT => assert!(received.insert(r.i64().unwrap())),
                clientbound::CHUNK_BATCH_FINISHED => {
                    let mut ack = BytesMut::new();
                    ack.put_varint(serverbound::CHUNK_BATCH_RECEIVED);
                    ack.extend_from_slice(&64_f32.to_be_bytes());
                    host.packet(player, &ack).unwrap();
                }
                _ => {}
            }
        }
    }
    assert_eq!(received.len(), 49);
    // At distance two the existing player tickets already cover the ring.
    assert_eq!(host.game.world.loaded_chunks(), 81);
    host.leave(player);
    while host.game.world.loaded_chunks() != 0 {
        wait.on_world(&host.game.world);
        assert!(host.tick());
    }
    host.finish().unwrap();
}

#[test]
fn restored_flat_world_keeps_its_layers_and_pending_bonus_chest() {
    let mut settings = flat();
    settings.generator_settings = r#"{"layers":[{"block":"minecraft:stone","height":12}]}"#.into();
    settings.bonus_chest = true;
    let files = Embedded::open(Content(()), settings)
        .unwrap()
        .finish()
        .unwrap();
    let mut server = Embedded::restore(Content(()), flat(), files).unwrap();
    request_square(&mut server, 0);
    let world = &server.game.world;
    assert_eq!(world.spawn().pos, [0, -52, 0]);
    assert_eq!(world.block(BlockPos::new(0, -53, 0)), block::STONE);
    let chests = (0..16)
        .flat_map(|x| (0..16).map(move |z| BlockPos::new(x, -52, z)))
        .filter(|&at| world.block(at) == block::CHEST && world.block_entity(at).is_some());
    assert_eq!(chests.count(), 1);
    server.finish().unwrap();
}

#[test]
fn snapshot_refuses_to_export_a_failed_chunk_write() {
    let mut host = Embedded::open(Content(()), flat()).unwrap();
    request_square(&mut host, 0);
    let path = "dimensions/minecraft/overworld/region/r.0.0.mca";
    host.files.set_file(path, vec![0]);
    host.game
        .world
        .set_block(BlockPos::new(1, -58, 1), block::GLASS);
    assert!(host.snapshot().is_err());
    host.files.set_file(path, vec![0; 8192]);
    host.snapshot().unwrap();
    host.finish().unwrap();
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
fn another_join_preserves_the_order_of_queued_commands() {
    let mut host = Embedded::open(Content(()), flat()).unwrap();
    let alice = host.join("Alice", true).unwrap();
    host.command(alice, "gamemode survival").unwrap();
    // Make the spawn chunk available so Bob's join completes Alice's login.
    host.host.run(|| host.game.world.stand_still());
    host.join("Bob", false).unwrap();
    host.command(alice, "gamemode adventure").unwrap();
    host.tick();
    host.tick();
    assert_eq!(host.game.players[0].game_mode, GameMode::Adventure);
}

#[test]
fn rejoining_reads_the_last_player_save_without_loading_the_whole_view() {
    let mut settings = flat();
    settings.view_distance = 5;
    let mut host = Embedded::open(Content(()), settings).unwrap();
    let player = host.join("Builder", true).unwrap();
    host.command(player, "gamemode survival").unwrap();
    let mut wait = crate::world::wait::Wait::new("first login");
    while host.game.players.is_empty() {
        wait.on_world(&host.game.world);
        assert!(host.tick());
    }
    let requested = host.game.world.waiting_chunks() + host.game.world.loaded_chunks();
    host.tick();
    assert!(requested > 64);
    host.leave(player);
    host.join("Builder", false).unwrap();
    assert_eq!(host.game.players[0].game_mode, GameMode::Survival);
    host.tick();
    assert!(host.game.world.loaded_chunks() < requested);
    while host.game.world.waiting_chunks() != 0 {
        wait.on_world(&host.game.world);
        host.tick();
    }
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
        if !host.game.is_open(Dimension::Nether) {
            continue;
        }
        host.game.enter(Dimension::Nether);
        if host.game.world.loaded(ChunkPos::of_block(pos)).is_some() {
            break;
        }
    }
    assert!(host.game.is_open(Dimension::Nether));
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
        // Match the embedded hosts' serial requests. Overlapping decorations
        // can legitimately differ with worker completion order, even in
        // vanilla. See docs/worlddiff.md, “Seed 42 around spawn”.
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
fn first_login_can_wait_for_a_worldgen_worker() {
    let mut settings = flat();
    settings.generate_structures = true;
    let mut server = scheduled(settings);
    let mut worker = WorldgenWorker::new(Content(()));
    let player = server.join("Builder", true).unwrap();
    server.command(player, "gamemode survival").unwrap();
    let mut wait = crate::world::wait::Wait::new("worker login");
    while server
        .game
        .players
        .first()
        .is_none_or(|p| p.game_mode != GameMode::Survival)
    {
        wait.on_world(&server.game.world);
        assert!(server.tick());
        if let Some(job) = server.take_worldgen_job() {
            server.complete_worldgen_job(&worker.run(job)).unwrap();
        }
    }
    server.finish().unwrap();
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
    for index in [0, 8, 16, 17, 18, 32, light.as_ref().len() - 1] {
        let mut bytes = light.clone().into_bytes();
        bytes[index] ^= 1;
        assert!(WorldgenJob::from_bytes(bytes).is_err());
    }
    for len in [0, light.as_ref().len() - 1, light.as_ref().len() + 1] {
        let mut bytes = light.clone().into_bytes();
        bytes.resize(len, 0);
        assert!(WorldgenJob::from_bytes(bytes).is_err());
    }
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

fn forge_reply(mut payload: Vec<u8>) -> WorldgenReply {
    let len = payload.len() as u32;
    payload.extend_from_slice(&len.to_be_bytes());
    let crc = crc32fast::hash(&payload);
    payload.extend_from_slice(&crc.to_be_bytes());
    WorldgenReply::from_bytes(payload).unwrap()
}

fn reply_payload(reply: &WorldgenReply) -> &[u8] {
    let bytes = reply.as_ref();
    &bytes[..bytes.len() - 8]
}

fn put_valid_uniform_section(out: &mut Vec<u8>) {
    use bytes::BufMut;
    out.put_u16(0); // non_air
    out.put_u8(0); // blocks uniform
    out.put_u16(0); // air
    out.put_u16(0); // fluids
    out.put_u16(0); // random_blocks
    out.put_u8(0); // biomes uniform
    out.put_u16(0); // biome 0
}

fn put_valid_chunk_after_sections(out: &mut Vec<u8>, terrain: bool) {
    use bytes::BufMut;
    for _ in 0..(6 * crate::world::chunk::HEIGHTMAP_WORDS) {
        out.put_u64(0);
    }
    out.put_u32(0); // post_processing
    if terrain {
        out.put_u8(0); // no noise_biomes
    }
    out.put_u8(0); // no extra
}

fn put_valid_empty_chunk(out: &mut Vec<u8>, terrain: bool) {
    for _ in 0..24 {
        put_valid_uniform_section(out);
    }
    put_valid_chunk_after_sections(out, terrain);
}

fn put_trailing_chunks(out: &mut Vec<u8>, count: usize, needs_storage: bool) {
    use bytes::BufMut;
    for _ in 0..count {
        if needs_storage {
            out.put_u8(1);
        }
        put_valid_empty_chunk(out, false);
    }
}

/// Builds forged chunks with a complete valid tail after the single bad field
/// (except for OOM count guards) so each validation check is the only reason
/// the decoder rejects its case.
fn chunk_attack_payloads(
    prefix: &[u8],
    terrain: bool,
    trailing_chunks: usize,
    needs_storage: bool,
) -> Vec<(&'static str, Vec<u8>)> {
    use crate::world::palette::Entry;
    use bytes::BufMut;

    let block_count = glowberry_data::BLOCK_STATE_COUNT as u16;
    let block_global_bits = glowberry_data::BlockState::global_bits();
    let biome_count = <u16 as Entry>::id_count() as u16;
    let biome_global_bits = <u16 as Entry>::global_bits();

    let mut cases: Vec<(&'static str, Vec<u8>)> = Vec::new();
    let finish_section0 = |buf: &mut Vec<u8>, with_biomes: bool| {
        if with_biomes {
            buf.put_u16(0); // fluids
            buf.put_u16(0); // random_blocks
            buf.put_u8(0); // biomes uniform
            buf.put_u16(0); // biome 0
        }
        for _ in 0..23 {
            put_valid_uniform_section(buf);
        }
        put_valid_chunk_after_sections(buf, terrain);
        put_trailing_chunks(buf, trailing_chunks, needs_storage);
    };

    // Uniform block id out of range.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(0);
    bad.put_u16(block_count);
    finish_section0(&mut bad, true);
    cases.push(("uniform block id out of range", bad));

    // Uniform biome id out of range.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u8(0);
    bad.put_u16(biome_count);
    finish_section0(&mut bad, false);
    cases.push(("uniform biome id out of range", bad));

    // Invalid compacted flag (2) on packed blocks.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(4);
    bad.put_u8(2);
    bad.put_u16(2);
    bad.put_u16(0);
    bad.put_u16(1);
    for _ in 0..256 {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("invalid compacted flag", bad));

    // Global block palette with compacted=1.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(block_global_bits);
    bad.put_u8(1);
    bad.put_u16(0);
    for _ in 0..4096usize.div_ceil(64 / usize::from(block_global_bits)) {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("global palette marked compacted", bad));

    // Global block palette with wrong bit width.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(4);
    bad.put_u8(0);
    bad.put_u16(0);
    for _ in 0..256 {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("global palette wrong bit width", bad));

    // Local block palette with bits below MIN_BITS (3 < 4).
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(3);
    bad.put_u8(0);
    bad.put_u16(2);
    bad.put_u16(0);
    bad.put_u16(1);
    for _ in 0..4096usize.div_ceil(64 / 3) {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("local block bits below MIN_BITS", bad));

    // Local block palette with bits above MAX_LOCAL_BITS (9 > 8).
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(9);
    bad.put_u8(0);
    bad.put_u16(2);
    bad.put_u16(0);
    bad.put_u16(1);
    for _ in 0..4096usize.div_ceil(64 / 9) {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("local block bits above MAX_LOCAL_BITS", bad));

    // Packed section with bits > 64 (would divide by zero in 64 / bits).
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(65);
    bad.put_u8(0);
    bad.put_u16(1);
    bad.put_u16(0);
    cases.push(("bits > 64 divide-by-zero guard", bad));

    // Packed section with bits = 17 (would index past SLOTS).
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(17);
    bad.put_u8(0);
    bad.put_u16(0);
    cases.push(("bits = 17 past SLOTS guard", bad));

    // Local palette longer than 2^bits (17 > 16 at 4 bits).
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(4);
    bad.put_u8(0);
    bad.put_u16(17);
    for i in 0..17u16 {
        bad.put_u16(i);
    }
    for _ in 0..256 {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("local palette len exceeds 2^bits", bad));

    // Local block palette entry out of range.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(4);
    bad.put_u8(0);
    bad.put_u16(2);
    bad.put_u16(0);
    bad.put_u16(block_count);
    for _ in 0..256 {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("local block palette entry out of range", bad));

    // Local biome palette entry out of range.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u8(2);
    bad.put_u8(0);
    bad.put_u16(2);
    bad.put_u16(0);
    bad.put_u16(biome_count);
    for _ in 0..128 {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, false);
    cases.push(("local biome palette entry out of range", bad));

    // Out-of-range packed index in a 4-bit local block palette (index 2 >= 2).
    let mut bad = prefix.to_vec();
    bad.put_u16(1);
    bad.put_u8(4);
    bad.put_u8(0);
    bad.put_u16(2);
    bad.put_u16(0);
    bad.put_u16(1);
    bad.put_u64(2);
    for _ in 1..256 {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("packed index out of range (4-bit local blocks)", bad));

    // Out-of-range packed index in the last active lane (entry 4095) of a 5-bit local block palette.
    let mut bad = prefix.to_vec();
    bad.put_u16(1);
    bad.put_u8(5);
    bad.put_u8(0);
    bad.put_u16(20);
    for i in 0..20u16 {
        bad.put_u16(i);
    }
    for _ in 0..341 {
        bad.put_u64(0);
    }
    bad.put_u64(20u64 << (3 * 5));
    finish_section0(&mut bad, true);
    cases.push(("packed index out of range (5-bit tail lane)", bad));

    // Out-of-range packed index in a global block palette.
    let mut bad = prefix.to_vec();
    bad.put_u16(1);
    bad.put_u8(block_global_bits);
    bad.put_u8(0);
    bad.put_u16(0);
    bad.put_u64(u64::from(block_count));
    for _ in 1..4096usize.div_ceil(64 / usize::from(block_global_bits)) {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, true);
    cases.push(("packed index out of range (global blocks)", bad));

    // Out-of-range packed index in a 2-bit local biome palette (index 3 >= 3).
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u8(2);
    bad.put_u8(0);
    bad.put_u16(3);
    bad.put_u16(0);
    bad.put_u16(1);
    bad.put_u16(2);
    bad.put_u64(3);
    for _ in 1..128 {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, false);
    cases.push(("packed index out of range (2-bit local biomes)", bad));

    // Out-of-range packed index in a 3-bit local biome palette's tail lane (entry 4095).
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u8(3);
    bad.put_u8(0);
    bad.put_u16(5);
    for i in 0..5u16 {
        bad.put_u16(i);
    }
    for _ in 0..195 {
        bad.put_u64(0);
    }
    bad.put_u64(5);
    finish_section0(&mut bad, false);
    cases.push(("packed index out of range (3-bit biome tail lane)", bad));

    // Out-of-range packed index in a global biome palette.
    let mut bad = prefix.to_vec();
    bad.put_u16(0);
    bad.put_u8(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u16(0);
    bad.put_u8(biome_global_bits);
    bad.put_u8(0);
    bad.put_u16(0);
    bad.put_u64(u64::from(biome_count));
    for _ in 1..4096usize.div_ceil(64 / usize::from(biome_global_bits)) {
        bad.put_u64(0);
    }
    finish_section0(&mut bad, false);
    cases.push(("packed index out of range (global biomes)", bad));

    // Build a valid 24-section + 6-heightmap chunk prefix for tail attacks.
    let mut chunk_head = prefix.to_vec();
    for _ in 0..24 {
        put_valid_uniform_section(&mut chunk_head);
    }
    for _ in 0..(6 * crate::world::chunk::HEIGHTMAP_WORDS) {
        chunk_head.put_u64(0);
    }

    // Huge post_processing count (OOM guard).
    let mut bad = chunk_head.clone();
    bad.put_u32(u32::MAX);
    cases.push(("huge post_processing count", bad));

    // Out-of-range LocalPos index in post_processing, with valid tail.
    let mut bad = chunk_head.clone();
    bad.put_u32(1);
    bad.put_u32((crate::world::chunk::HEIGHT as u32) << 8);
    if terrain {
        bad.put_u8(0);
    }
    bad.put_u8(0);
    put_trailing_chunks(&mut bad, trailing_chunks, needs_storage);
    cases.push(("out-of-range post_processing LocalPos", bad));

    if terrain {
        // Invalid noise_biomes presence flag, with valid tail.
        let mut bad = chunk_head.clone();
        bad.put_u32(0);
        bad.put_u8(2);
        bad.put_u8(0);
        cases.push(("invalid noise_biomes flag", bad));

        // Out-of-range noise_biomes cell id, with valid tail.
        let mut bad = chunk_head.clone();
        bad.put_u32(0);
        bad.put_u8(1);
        bad.put_u16(biome_count);
        for _ in 1..(24 * 64) {
            bad.put_u16(0);
        }
        bad.put_u8(0);
        cases.push(("out-of-range noise_biomes cell id", bad));
    }

    // Invalid extra flag (2), with valid tail.
    let mut bad = chunk_head.clone();
    bad.put_u32(0);
    if terrain {
        bad.put_u8(0);
    }
    bad.put_u8(2);
    put_trailing_chunks(&mut bad, trailing_chunks, needs_storage);
    cases.push(("invalid extra flag", bad));

    // Malformed NBT in chunk extra.
    let mut bad = chunk_head;
    bad.put_u32(0);
    if terrain {
        bad.put_u8(0);
    }
    bad.put_u8(1);
    bad.extend_from_slice(&[0x0A, 0x00, 0x00, 0xFF]);
    put_trailing_chunks(&mut bad, trailing_chunks, needs_storage);
    cases.push(("malformed NBT in chunk extra", bad));

    cases
}

#[test]
fn forged_reply_contents_fail_without_panicking_and_allow_honest_retry() {
    use crate::world::embedded::HEADER;
    use bytes::BufMut;

    let mut settings = flat();
    settings.generate_structures = true;
    let mut server = scheduled(settings);
    let mut worker = WorldgenWorker::new(Content(()));
    request_square(&mut server, 0);

    let mut tested = [false; 4]; // terrain, decorate, light, needs_storage
    while let Some(job) = server.take_worldgen_job() {
        let stage = job.stage();
        let kind = if stage == 1 && !tested[3] {
            worker.force_storage = true;
            3
        } else {
            worker.force_storage = false;
            usize::from(stage)
        };
        let honest = worker.run(job);
        if !tested[kind] {
            tested[kind] = true;
            let payload = reply_payload(&honest);
            let header = &payload[..HEADER];
            let mut attacks: Vec<(&'static str, Vec<u8>)> = vec![
                ("header only", header.to_vec()),
                ("header + 1 byte", payload[..HEADER + 1].to_vec()),
                (
                    "half truncated",
                    payload[..HEADER + (payload.len() - HEADER) / 2].to_vec(),
                ),
                ("truncated by 1 byte", payload[..payload.len() - 1].to_vec()),
                ("trailing byte", {
                    let mut trailing = payload.to_vec();
                    trailing.push(0);
                    trailing
                }),
                ("0xFF flood", {
                    let mut flood = header.to_vec();
                    flood.extend_from_slice(&[0xFF; 64]);
                    flood
                }),
            ];
            match kind {
                0 => attacks.extend(chunk_attack_payloads(header, true, 0, false)),
                1 => {
                    // Invalid written flag byte inside an otherwise honest reply.
                    let mut bad = payload.to_vec();
                    bad[HEADER] = 2;
                    attacks.push(("invalid written flag", bad));
                    // Huge room_starts count.
                    let mut bad = header.to_vec();
                    bad.extend_from_slice(&[0; 9]);
                    bad.put_u32(u32::MAX);
                    attacks.push(("huge room_starts count", bad));
                    // Huge cave_spawners count.
                    let mut bad = header.to_vec();
                    bad.extend_from_slice(&[0; 9]);
                    bad.put_u32(0);
                    bad.put_u32(u32::MAX);
                    attacks.push(("huge cave_spawners count", bad));
                    // Chunk attacks after a valid empty Decoration header with all 8 trailing chunks.
                    let mut prefix = header.to_vec();
                    prefix.extend_from_slice(&[0; 9]);
                    prefix.put_u32(0);
                    prefix.put_u32(0);
                    attacks.extend(chunk_attack_payloads(&prefix, false, 8, false));
                }
                2 => {
                    // Out-of-range mask bits inside an otherwise honest reply.
                    for (name, mask_index) in [
                        ("out-of-range non_empty mask bit", 0),
                        ("out-of-range stored mask bit", 1),
                        ("out-of-range written mask bit", 2),
                        ("out-of-range changed mask bit", 4),
                    ] {
                        let mut bad = payload.to_vec();
                        bad[HEADER + 37 * 8 + mask_index * 8] |= 0x80;
                        attacks.push((name, bad));
                    }
                    // Invalid light layer tag 18 (> 17), with valid tail of 51 layers.
                    let mut bad = header.to_vec();
                    bad.extend_from_slice(&[0u8; (37 + 6) * 8]);
                    bad.push(18);
                    bad.extend_from_slice(&[0u8; 51]);
                    attacks.push(("invalid light tag 18", bad));
                    // Implied (16) on a stored sky section, with valid tail.
                    let mut bad = header.to_vec();
                    bad.extend_from_slice(&[0u8; 37 * 8]); // tops
                    bad.put_u64(0); // non_empty
                    bad.put_u64(1); // stored bit 0
                    bad.extend_from_slice(&[0u8; 4 * 8]); // written, changed
                    bad.push(16); // sky section 0 implied while stored
                    bad.extend_from_slice(&[0u8; 51]);
                    attacks.push(("implied on stored sky section", bad));
                    // Implied (16) on a written sky section, with valid tail.
                    let mut bad = header.to_vec();
                    bad.extend_from_slice(&[0u8; 37 * 8]); // tops
                    bad.put_u64(0); // non_empty
                    bad.put_u64(0); // stored
                    bad.put_u64(1); // written[0] bit 0
                    bad.extend_from_slice(&[0u8; 3 * 8]);
                    bad.push(16); // sky section 0 implied while written
                    bad.extend_from_slice(&[0u8; 51]);
                    attacks.push(("implied on written sky section", bad));
                    // Implied (16) on a block light section, with valid tail.
                    let mut bad = header.to_vec();
                    bad.extend_from_slice(&[0u8; (37 + 6) * 8]);
                    bad.extend_from_slice(&[0u8; 26]); // 26 sky layers
                    bad.push(16); // block section 0 implied
                    bad.extend_from_slice(&[0u8; 25]); // 25 remaining block layers
                    attacks.push(("implied on block light section", bad));
                    // Truncated nibbles (tag 17 with fewer than 2048 bytes).
                    let mut bad = header.to_vec();
                    bad.extend_from_slice(&[0u8; (37 + 6) * 8]);
                    bad.push(17);
                    bad.extend_from_slice(&[0u8; 100]);
                    attacks.push(("truncated light nibbles", bad));
                }
                3 => {
                    // Invalid presence flag byte inside an otherwise honest reply.
                    let mut bad = payload.to_vec();
                    bad[HEADER] = 2;
                    attacks.push(("invalid presence flag", bad));
                    // Mismatched presence flag (0 where slot 0 is present), inside an otherwise honest reply.
                    let mut bad = payload.to_vec();
                    bad[HEADER] ^= 1;
                    attacks.push(("mismatched presence flag", bad));
                    // Chunk attacks after a valid presence flag for slot 0, with 8 trailing chunks.
                    let mut prefix = header.to_vec();
                    prefix.push(payload[HEADER]);
                    attacks.extend(chunk_attack_payloads(&prefix, false, 8, true));
                }
                _ => unreachable!(),
            }
            for (name, forged_payload) in attacks {
                let forged = forge_reply(forged_payload);
                assert!(
                    server.complete_worldgen_job(&forged).is_err(),
                    "forged reply of kind {kind} ({name}) was accepted"
                );
                assert!(
                    server.worldgen_in_flight(),
                    "forged reply of kind {kind} ({name}) released the loan"
                );
            }
        }
        server.complete_worldgen_job(&honest).unwrap();
    }
    assert_eq!(tested, [true; 4]);
    server.host.run(|| server.game.world.tick());
    assert!(server.game.world.loaded(ChunkPos { x: 0, z: 0 }).is_some());
    server.finish().unwrap();
}

#[test]
fn corrupted_replies_behind_valid_checksum_never_panic() {
    use crate::world::embedded::HEADER;
    let mut settings = flat();
    settings.generate_structures = true;
    let mut server = scheduled(settings);
    let mut worker = WorldgenWorker::new(Content(()));
    request_square(&mut server, 0);

    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next_u64 = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    let mut fuzzed = [false; 4];
    while let Some(job) = server.take_worldgen_job() {
        let stage = job.stage();
        let kind = if stage == 1 && !fuzzed[3] {
            worker.force_storage = true;
            3
        } else {
            worker.force_storage = false;
            usize::from(stage)
        };
        let honest = worker.run(job);
        if !fuzzed[kind] {
            fuzzed[kind] = true;
            let base = reply_payload(&honest);
            let body_len = base.len() - HEADER;
            // Every mutation is guaranteed invalid (truncated, extended, or
            // flipped with a trailing byte) so the loan stays outstanding for
            // the honest retry.
            for i in 0..64 {
                let mut mutated = base.to_vec();
                match i % 4 {
                    0 => {
                        let cut = HEADER + (next_u64() as usize % body_len.max(1));
                        mutated.truncate(cut);
                    }
                    1 => {
                        let extra = 1 + (next_u64() as usize % 16);
                        for _ in 0..extra {
                            mutated.push(next_u64() as u8);
                        }
                    }
                    2 => {
                        let idx = HEADER + (next_u64() as usize % body_len.max(1));
                        mutated[idx] ^= (1 + (next_u64() % 255)) as u8;
                        mutated.push(0xAA);
                    }
                    _ => {
                        let start = HEADER + (next_u64() as usize % body_len.max(1));
                        let end = (start + 1 + (next_u64() as usize % 32)).min(mutated.len());
                        mutated[start..end].fill(0xFF);
                        mutated.truncate(end);
                    }
                }
                let forged = forge_reply(mutated);
                assert!(server.complete_worldgen_job(&forged).is_err());
                assert!(server.worldgen_in_flight());
            }
        }
        server.complete_worldgen_job(&honest).unwrap();
    }
    assert_eq!(fuzzed, [true; 4]);
    server.finish().unwrap();
}

#[test]
fn partial_decoration_failure_matches_clean_run() {
    use crate::world::embedded::HEADER;
    use bytes::BufMut;

    let mut settings = flat();
    settings.generate_structures = true;
    let mut clean = scheduled(settings);
    let mut settings = flat();
    settings.generate_structures = true;
    let mut forged_server = scheduled(settings);
    let mut worker = WorldgenWorker::new(Content(()));
    let mut forged_count = 0;

    for (forge, server) in [(false, &mut clean), (true, &mut forged_server)] {
        request_square(server, 2);
        server.host.run(|| server.game.world.tick_at(1));
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while server.game.world.waiting_chunks() != 0 {
            assert!(std::time::Instant::now() < deadline);
            while let Some(job) = server.take_worldgen_job() {
                worker.force_storage = false;
                let stage = job.stage();
                let honest = worker.run(job);
                if forge && stage == 1 {
                    let p = reply_payload(&honest);
                    let mut off = HEADER + 9;
                    let rooms = u32::from_be_bytes(p[off..off + 4].try_into().unwrap()) as usize;
                    off += 4 + rooms * 8;
                    let spawners = u32::from_be_bytes(p[off..off + 4].try_into().unwrap()) as usize;
                    off += 4 + spawners * 12;
                    let mut bad = p[..off].to_vec();
                    // Valid first chunk with forged extra NBT (would allocate
                    // `chunk.retained` if committed before the rest of the reply).
                    for _ in 0..24 {
                        put_valid_uniform_section(&mut bad);
                    }
                    for _ in 0..(6 * crate::world::chunk::HEIGHTMAP_WORDS) {
                        bad.put_u64(0);
                    }
                    bad.put_u32(0);
                    bad.put_u8(1);
                    glowberry_nbt::write_disk_buf(
                        &mut bad,
                        "",
                        &glowberry_nbt::Tag::compound(
                            glowberry_nbt::Compound::new()
                                .with("forged", glowberry_nbt::Tag::Byte(1)),
                        ),
                    )
                    .unwrap();
                    if forged_count % 2 == 0 {
                        // Truncate partway through the second chunk.
                        bad.put_u16(0);
                    } else {
                        // Decode all eight remaining chunks cleanly, then fail on a trailing byte.
                        put_trailing_chunks(&mut bad, 8, false);
                        bad.push(0xAA);
                    }
                    assert!(server.complete_worldgen_job(&forge_reply(bad)).is_err());
                    assert!(server.worldgen_in_flight());
                    forged_count += 1;
                }
                server.complete_worldgen_job(&honest).unwrap();
            }
            server.host.run(|| server.game.world.tick_at(1));
        }
    }
    assert!(forged_count > 1);
    for z in -2..=2 {
        for x in -2..=2 {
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
            assert!(
                saved(&clean) == saved(&forged_server),
                "saved chunk {pos:?} differed after {forged_count} failed forged decorations"
            );
        }
    }
    clean.finish().unwrap();
    forged_server.finish().unwrap();
}

#[test]
fn servers_with_the_same_entropy_seed_reject_each_others_replies() {
    let mut settings_a = flat();
    settings_a.generate_structures = true;
    let mut settings_b = flat();
    settings_b.generate_structures = true;
    let mut server_a = scheduled(settings_a);
    let mut server_b = scheduled(settings_b);
    let mut worker = WorldgenWorker::new(Content(()));

    request_square(&mut server_a, 0);
    request_square(&mut server_b, 0);
    let job_a = server_a.take_worldgen_job().unwrap();
    let job_b = server_b.take_worldgen_job().unwrap();
    let reply_a = worker.run(job_a);

    // Even if an attacker rewrites the job id to match server B's loan,
    // the per-instance base still separates the two servers.
    let mut spoofed = reply_payload(&reply_a).to_vec();
    spoofed[8..16].copy_from_slice(&job_b.as_ref()[8..16]);
    let spoofed = forge_reply(spoofed);
    assert!(server_b.complete_worldgen_job(&reply_a).is_err());
    assert!(server_b.complete_worldgen_job(&spoofed).is_err());
    assert!(server_b.worldgen_in_flight());

    server_a.complete_worldgen_job(&reply_a).unwrap();
    let reply_b = worker.run(job_b);
    server_b.complete_worldgen_job(&reply_b).unwrap();
    server_a.finish().unwrap();
    server_b.finish().unwrap();
}
