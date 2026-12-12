use super::*;
use crate::world::chunk::{ChunkPacket, ChunkPos};

#[test]
fn seed_42_matches_disk_server_around_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let mut disk = World::open(&Config {
        world: dir.path().to_owned(),
        seed: Some(42),
        // Match the inline driver's single worker. Concurrent terrain
        // completions can change which overlapping feature places first.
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
