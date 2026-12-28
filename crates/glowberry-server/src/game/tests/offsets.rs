//! Fixed sweeps and shots from tools/movement-probe/OffsetProbe.java.
use super::super::{entity_chunks::tests::open_game, *};
use crate::entity::{arrow::Arrow, physics};
use glowberry_data::{Aabb, BlockState, block};
use glowberry_protocol::packets::block::BlockPos;

#[test]
fn column_offsets_match_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_OFFSET_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    for x in -1..=0 {
        for z in -1..=0 {
            game.world.add_test_chunk(ChunkPos { x, z }, 0);
        }
    }
    let mut pos = BlockPos::new(0, 100, 0);
    let mut state = block::AIR;
    let mut counts = [0; 3];
    for line in trace.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        let number = |i: usize| row[i].parse::<f64>().unwrap();
        let base = [f64::from(pos.x), 100., f64::from(pos.z)];
        match row[0] {
            "block" => {
                game.world.set_block(pos, block::AIR);
                state = row[1].parse::<BlockState>().unwrap();
                pos = BlockPos::new(row[2].parse().unwrap(), 100, row[3].parse().unwrap());
                game.world.set_block(pos, state);
            }
            "box" => {
                let origin = state.data().shape_origin([pos.x, pos.y, pos.z]);
                let [b] = state.data().collision.boxes() else {
                    panic!("{line}")
                };
                for i in 0..3 {
                    assert_eq!(
                        origin[i] + b.min[i],
                        base[i] + number(1 + i),
                        "{pos:?} {line}"
                    );
                    assert_eq!(
                        origin[i] + b.max[i],
                        base[i] + number(4 + i),
                        "{pos:?} {line}"
                    );
                }
                counts[0] += 1;
            }
            "move" => {
                let half = number(1) / 2.;
                let [x, y, z] = std::array::from_fn(|i| base[i] + number(3 + i));
                let bounds = Aabb {
                    min: [x - half, y, z - half],
                    max: [x + half, y + number(2), z + half],
                };
                let by = if number(4) > 0. {
                    [0., -2., 0.]
                } else if number(3) < 0. {
                    [2., 0., 0.]
                } else {
                    [0., 0., 2.]
                };
                let moved = physics::collide(&game.world, &bounds, by);
                assert_eq!(
                    moved.collided[1],
                    row[9] == "true",
                    "{state:?} {pos:?} {line}"
                );
                for i in 0..3 {
                    assert_eq!(
                        [x, y, z][i] + moved.delta[i],
                        base[i] + number(6 + i),
                        "{state:?} {pos:?} {line}"
                    );
                }
                counts[1] += 1;
            }
            "point" => {
                let start = [base[0] + number(1), 100.3, base[2] + 0.5];
                let slot =
                    game.entities
                        .add_arrow(Arrow::new(100 + counts[2], start, [0., 0.01, 0.]));
                game.tick_arrow(slot);
                assert_eq!(
                    game.entities.arrow(slot).in_ground,
                    row[3] == "true",
                    "{state:?} {pos:?} {line}"
                );
                game.entities.discard(slot);
                counts[2] += 1;
            }
            "offset" | "path" => {}
            _ => panic!("{line}"),
        }
    }
    assert_eq!(counts, [20, 375, 125]);
    game.shutdown();
}

#[test]
fn column_offsets_for_items_arrows_boats_and_cushions() {
    use crate::entity::boat::{Boat, Kind, Pilot};
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    for x in -1..=1 {
        for z in -1..=0 {
            game.world.add_test_chunk(ChunkPos { x, z }, 0);
        }
    }
    // Drop the item and fire the arrow at the centre. The boat and cushion
    // straddle the east edge of the column at different distances.
    for (x, z, lands, embeds, grip, held) in [
        (0, 0, false, false, false, false),
        (7, 9, true, false, true, true),
        (-8, 3, true, false, true, true),
        (15, -2, true, true, false, true),
    ] {
        let pos = BlockPos::new(x, 100, z);
        let (x, z) = (f64::from(x), f64::from(z) + 0.5);
        game.world.set_block(pos, block::BAMBOO);
        let item = Aabb {
            min: [x + 0.375, 102., z - 0.125],
            max: [x + 0.625, 102.25, z + 0.125],
        };
        assert_eq!(
            physics::collide(&game.world, &item, [0., -2., 0.]).collided[1],
            lands,
            "{pos:?}"
        );
        let arrow = game
            .entities
            .add_arrow(Arrow::new(100, [x + 0.5, 100.3, z], [0., 0.01, 0.]));
        game.tick_arrow(arrow);
        assert_eq!(game.entities.arrow(arrow).in_ground, embeds, "{pos:?}");
        game.entities.discard(arrow);
        let mut boat = Boat::new(
            Kind::parse("minecraft:oak_boat").unwrap(),
            1,
            [x + 1.25, 101., z],
            [0.; 2],
        );
        boat.velocity[2] = 0.1;
        boat.advance(&game.world, Pilot::Free, &[]);
        assert_eq!(
            boat.velocity[2],
            0.1 * f64::from(if grip { 0.6_f32 } else { 0.9_f32 }),
            "{pos:?}"
        );
        for (state, height) in [
            (block::BAMBOO, 1.),
            (block::DANDELION, 0.625),
            (block::POINTED_DRIPSTONE, 0.6875),
            (block::SULFUR_SPIKE, 0.6875),
        ] {
            game.world.set_block(pos, state);
            let expected = held || matches!(state, block::POINTED_DRIPSTONE | block::SULFUR_SPIKE);
            assert_eq!(
                game.cushion_held([x + 1., 100. + height, z]),
                Some(expected),
                "{pos:?} {state:?}"
            );
        }
    }
    game.shutdown();
}
