use super::super::{
    entity_chunks::tests::{join_probe, load, open_game, open_game_on_threads},
    *,
};
use crate::entity::{arrow::Arrow, fireball::Fireball, item::DroppedItem, projectile::Thrown};
use glowberry_data::{ItemId, block, property::Direction};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos, Hand, UseItemOn},
};

#[test]
fn border_after_shrinking_past_player() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _rx = join_probe(&mut game, [2.5, 140., 5.5]);
    let player = &mut game.players[0];
    player.awaiting_teleport = None;
    player.game_mode = play::GameMode::Survival;
    player.last_tick_position = player.position;
    commands::console(&mut game, "worldborder set 6");
    game.move_player(
        0,
        play::MovePlayer {
            position: Some([3.5, 140., 5.5]),
            rotation: None,
            on_ground: false,
        },
    );
    assert_eq!(game.players[0].position[0], 3.5);
}

#[test]
fn border_edges_match_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_BORDER_EXTRA") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    for (x, z) in [(1, 0), (1, 1), (-1, 0), (0, 0)] {
        load(&mut game, ChunkPos { x, z });
    }
    let _rx = join_probe(&mut game, [28.5, 140., 0.5]);
    game.players[0].awaiting_teleport = None;
    game.players[0].game_mode = play::GameMode::Creative;
    let stone = ItemStack::new(ItemId::from_name("minecraft:stone").unwrap(), 64, None);
    game.players[0].inventory.set_slot(36, stone.clone());
    for x in -6..=31 {
        for z in 0..=16 {
            game.world.set_block(BlockPos::new(x, 139, z), block::STONE);
        }
    }
    let mut fractional = game.world.border();
    fractional.packet.center = [0.25; 2];
    fractional.packet.size = 5.;
    commands::console(&mut game, "worldborder set 60");
    let velocity = [1.5, 0., 0.];
    let mut arrow = Arrow::new(42, [26.5, 141.5, 8.5], velocity);
    arrow.no_gravity = true;
    let arrow = game.entities.add_arrow(arrow);
    let mut thrown = |uuid, z, kind| {
        let mut ball = Fireball::new(uuid, [26.5, 141.5, z], velocity);
        ball.thrown = Some(kind);
        ball.velocity = velocity;
        ball.no_gravity = true;
        ball.owner = game.players[0].uuid.as_u128();
        game.entities.add_fireball(ball)
    };
    let snow = thrown(43, 4.5, Thrown::Snow);
    let pearl = thrown(45, 18.5, Thrown::Pearl);
    let item = |game: &mut Game, x, z, vx, vz| {
        let drop = DroppedItem::new(
            44,
            44,
            [x, 140., z],
            [vx, 0., vz],
            stone.clone(),
            &mut game.rng,
        );
        game.entities.add_item(drop)
    };
    let inside = item(&mut game, 29., 6.5, 0.6, 0.);
    let outside = item(&mut game, 31.5, 14.5, -0.6, 0.);
    let mut sliding = None;
    let mut rows = 0;
    for row in trace.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        let num = |v: &str| v.parse::<f64>().unwrap();
        let check = |actual: f64, expected: &str| {
            assert!((actual - num(expected)).abs() < 1e-7, "{row}: {actual}");
        };
        match fields.as_slice() {
            ["within", x, expected] => assert_eq!(
                fractional.contains(BlockPos::new(x.parse().unwrap(), 64, 0)),
                *expected == "true"
            ),
            ["clampf", x, expected] => assert_eq!(
                fractional.clamp_column([num(x), 0.])[0],
                expected.parse::<i32>().unwrap()
            ),
            ["dist", x, expected] => assert_eq!(fractional.distance(num(x), 0.), num(expected)),
            ["place", x, z, face, expected] => {
                let pos = BlockPos::new(x.parse().unwrap(), 140, z.parse().unwrap());
                let (face, cursor) = match *face {
                    "east" => (Direction::East, [1., 0.5, 0.5]),
                    "west" => (Direction::West, [0., 0.5, 0.5]),
                    "up" => (Direction::Up, [0.5, 1., 0.5]),
                    _ => panic!("{row}"),
                };
                game.world.set_block(pos, block::STONE);
                game.use_item_on(
                    0,
                    UseItemOn {
                        hand: Hand::Main,
                        sequence: 1,
                        hit: BlockHit {
                            pos,
                            face,
                            cursor,
                            inside: false,
                            world_border: false,
                        },
                    },
                );
                assert_eq!(
                    game.world.block(crate::block::relative(pos, face)) == block::STONE,
                    *expected == "Block{minecraft:stone}",
                    "{row}"
                );
            }
            ["frac", x, z, t, px, pz] => {
                if *t == "0" {
                    game.world.set_border(fractional);
                    sliding = Some(item(
                        &mut game,
                        num(x),
                        num(z),
                        0.6 * num(x).signum(),
                        if *z == "4.5" { 0.6 } else { 0. },
                    ));
                }
                let slot = sliding.unwrap();
                game.entities
                    .move_item(slot, &game.world, &mut game.rng)
                    .unwrap();
                let pos = game.entities.item(slot).pos;
                check(pos[0], px);
                check(pos[2], pz);
            }
            ["owner", x, y, z] => {
                for (actual, expected) in game.players[0].position.into_iter().zip([x, y, z]) {
                    check(actual, expected);
                }
            }
            ["ent", kind, t, x, z, vx] => {
                if game.world.border().packet.size == 5. {
                    commands::console(&mut game, "worldborder center 0.0 0.0");
                    commands::console(&mut game, "worldborder set 60");
                }
                match *kind {
                    "minecraft:arrow" => {
                        game.tick_arrow(arrow);
                        let shot = game.entities.arrow(arrow);
                        check(shot.pos[0], x);
                        check(shot.velocity[0], vx);
                    }
                    "minecraft:snowball" | "minecraft:ender_pearl" => {
                        let slot = if *kind == "minecraft:snowball" {
                            snow
                        } else {
                            pearl
                        };
                        game.tick_fireball(slot);
                        let ball = game.entities.fireball(slot);
                        check(ball.pos[0], x);
                        check(ball.velocity[0], vx);
                        assert_eq!(ball.removed, *t == "2");
                    }
                    "minecraft:item" => {
                        let slot = if num(z) == 6.5 { inside } else { outside };
                        game.entities
                            .move_item(slot, &game.world, &mut game.rng)
                            .unwrap();
                        let drop = game.entities.item(slot);
                        if slot == inside || *t == "0" {
                            check(drop.pos[0], x);
                            check(drop.vel[0], vx);
                        } else if *t == "1" {
                            assert!((31.0..=31.2).contains(&drop.pos[0]));
                            assert!(drop.vel[0] > 0.);
                        }
                    }
                    "minecraft:pig" | "minecraft:falling_block" => {
                        let width = if *kind == "minecraft:pig" {
                            0.9_f32
                        } else {
                            0.98
                        };
                        let half = f64::from(width) / 2.;
                        let bbox = glowberry_data::Aabb {
                            min: [29.5 - half, 140., num(z) - half],
                            max: [29.5 + half, 141., num(z) + half],
                        };
                        let moved =
                            crate::entity::physics::collide(&game.world, &bbox, [0.8, 0., 0.]);
                        check(29.5 + moved.delta[0], x);
                    }
                    _ => panic!("{row}"),
                }
            }
            _ => continue,
        }
        rows += 1;
    }
    assert_eq!(rows, 9 + 6 + 4 + 4 + 18 + 45 + 1);
}

#[test]
fn border_save_leaves_static_and_unreadable_files_alone() {
    use std::{fs, time::SystemTime};
    let dir = tempfile::tempdir().unwrap();
    let file = |dim: Dimension| {
        dim.folder(dir.path())
            .join("data/minecraft/world_border.dat")
    };
    let nether = file(Dimension::Nether);
    let end = file(Dimension::End);
    fs::create_dir_all(end.parent().unwrap()).unwrap();
    fs::write(&end, b"broken").unwrap();
    let mut game = open_game_on_threads(dir.path());
    game.save_and_flush();
    fs::File::open(&nether)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    commands::console(&mut game, "worldborder set 80");
    game.world.tick();
    game.save_and_flush();
    assert_eq!(
        fs::metadata(nether).unwrap().modified().unwrap(),
        SystemTime::UNIX_EPOCH
    );
    assert_eq!(fs::read(end).unwrap(), b"broken");
}

#[test]
fn border_shots_match_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_BORDER_SHOTS") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    for x in -1..=2 {
        for z in -2..=2 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    for (label, x, z, speed, ticks) in [
        ("frac_arrow", 0.5, -1.5, 1.5, 4),
        ("frac_snow", 0.5, -0.5, 1.5, 2),
        ("frac_arrow_west", 0.5, 0.5, -1.5, 4),
        ("frac_snow_west", 0.5, 1.5, -1.5, 2),
        ("frac_arrow_north", 1.5, 0.5, -1.5, 4),
        ("out_arrow", 33.5, 26.5, -1.5, 6),
        ("out_snow", 33.5, 24.5, -1.5, 6),
    ] {
        let outside = label.starts_with("out");
        let mut border = game.world.border();
        border.packet.center = if outside { [0.5; 2] } else { [0.25; 2] };
        border.packet.size = if outside { 60. } else { 5. };
        game.world.set_border(border);
        let axis = if label.ends_with("north") { 2 } else { 0 };
        let mut velocity = [0.; 3];
        velocity[axis] = speed;
        let pos = [x, 141.5, z];
        let snow = label.contains("snow");
        let slot = if snow {
            let mut ball = Fireball::new(42, pos, velocity);
            ball.thrown = Some(Thrown::Snow);
            ball.velocity = velocity;
            ball.no_gravity = true;
            game.entities.add_fireball(ball)
        } else {
            let mut arrow = Arrow::new(42, pos, velocity);
            arrow.no_gravity = true;
            game.entities.add_arrow(arrow)
        };
        let mut count = 0;
        for row in trace
            .lines()
            .filter(|row| row.split('\t').nth(1) == Some(label))
        {
            let fields: Vec<_> = row.split('\t').collect();
            let (pos, velocity, removed) = if snow {
                game.tick_fireball(slot);
                let ball = game.entities.fireball(slot);
                (ball.pos, ball.velocity, ball.removed)
            } else {
                game.tick_arrow(slot);
                let arrow = game.entities.arrow(slot);
                (arrow.pos, arrow.velocity, arrow.removed)
            };
            for (actual, expected) in [pos[0], pos[2], velocity[axis]]
                .into_iter()
                .zip(&fields[3..6])
            {
                assert!(
                    (actual - expected.parse::<f64>().unwrap()).abs() < 1e-7,
                    "{row}: {actual}"
                );
            }
            assert_eq!(removed, fields[6].parse::<bool>().unwrap(), "{row}");
            count += 1;
        }
        assert_eq!(count, ticks, "{label}");
    }
}

#[test]
fn failed_border_write_retries_on_next_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game_on_threads(dir.path());
    let path = Dimension::Overworld
        .folder(dir.path())
        .join("data/minecraft/world_border.dat");
    std::fs::create_dir_all(&path).unwrap();
    commands::console(&mut game, "worldborder set 80");
    game.save_and_flush();
    std::fs::remove_dir(&path).unwrap();
    game.save_and_flush();
    drop(game);
    assert_eq!(
        open_game_on_threads(dir.path()).world.border().packet.size,
        80.
    );
}

#[test]
fn border_restarts_from_last_completed_save() {
    let dir = tempfile::tempdir().unwrap();
    let state = |game: &Game| {
        let p = game.world.border().packet;
        (game.world.game_time(), p.size, p.target, p.ticks, p.center)
    };
    let mut game = open_game_on_threads(dir.path());
    commands::console(&mut game, "worldborder set 60");
    commands::console(&mut game, "worldborder set 10 5s");
    let t0 = game.world.game_time();
    game.world.tick_at(t0 + 20);
    game.save_and_flush();
    let saved = state(&game);
    game.world.tick_at(t0 + 27);
    drop(game);
    let mut game = open_game_on_threads(dir.path());
    assert_eq!(state(&game), saved, "first restart");
    assert_eq!(saved.3, 80);
    // No command since load: the moving border must still be rewritten.
    let t1 = game.world.game_time();
    game.world.tick_at(t1 + 30);
    game.save_and_flush();
    let saved = state(&game);
    game.world.tick_at(t1 + 35);
    drop(game);
    let mut game = open_game_on_threads(dir.path());
    assert_eq!(state(&game), saved, "second restart");
    assert_eq!(saved.3, 50);
    // Finish the lerp, save, restart.
    let t2 = game.world.game_time();
    game.world.tick_at(t2 + 60);
    game.save_and_flush();
    drop(game);
    let mut game = open_game_on_threads(dir.path());
    let s = state(&game);
    assert_eq!((s.1, s.3), (10., 0), "third restart");
    // A plain save after a static change, then a crash.
    commands::console(&mut game, "worldborder center 5.0 -5.0");
    let t3 = game.world.game_time();
    game.world.tick_at(t3 + 1);
    game.save_and_flush();
    commands::console(&mut game, "worldborder damage amount 3");
    game.save_and_flush();
    drop(game);
    let game = open_game_on_threads(dir.path());
    assert_eq!(state(&game).4, [5., -5.], "fourth restart");
    assert_eq!(game.world.border().damage, 3.);
}
