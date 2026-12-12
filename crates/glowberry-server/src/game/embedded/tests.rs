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
            expected == actual,
            "chunk {pos:?} differs at byte {:?}",
            expected.iter().zip(&actual).position(|(a, b)| a != b)
        );
    }
    disk.shutdown();
    local.finish().unwrap();
}
