mod common;

use common::{World, state};
use glowberry_light::{BorderFaces, Channel, ChunkLight};

#[test]
fn uniform_border_faces_match_the_full_scan() {
    let mut world = World::new(-16, 32);
    world.chunk(0, 0);
    world.set_raw(0, -16, 0, state("oak_slab[type=bottom]"));
    let height = world.height;
    let chunk = world.chunks.0.get_mut(&(0, 0)).unwrap();

    let mut snapshot = |sky, block, mixed: Option<Channel>| {
        let layers = |channel, level: u8| {
            let mut bytes = Box::new([level * 0x11; 2048]);
            if mixed == Some(channel) {
                // Change local (2, 0, 1) to force a scan without touching any face.
                bytes[9] ^= 1;
            }
            vec![Some(bytes); height.light_sections()]
        };
        chunk.light = ChunkLight::from_saved(
            height,
            true,
            layers(Channel::Sky, sky),
            layers(Channel::Block, block),
        );
        let mut bytes = Vec::new();
        BorderFaces::extract(chunk, height).write(&mut bytes);
        BorderFaces::saved(chunk, height, -2..=1).write(&mut bytes);
        BorderFaces::saved(chunk, height, -1..=0).write(&mut bytes);
        bytes
    };

    for sky in [0, 1, 2, 15] {
        for block in [0, 1, 2, 15] {
            let scanned = snapshot(sky, block, Some(Channel::Sky));
            for mixed in [None, Some(Channel::Block)] {
                assert_eq!(
                    snapshot(sky, block, mixed),
                    scanned,
                    "sky {sky}, block {block}, mixed {mixed:?}"
                );
            }
        }
    }
}
