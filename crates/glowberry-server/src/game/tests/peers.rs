//! Compare the packets from the cached visibility pass with a fresh scan of
//! every directed pair. Only chunk delivery and player state are inputs.
use super::*;
use glowberry_data::packets::play::clientbound::{
    ADD_ENTITY, ENTITY_POSITION_SYNC, MOVE_ENTITY_POS, REMOVE_ENTITIES,
};
use glowberry_protocol::Reader;

#[derive(Clone, Copy, Debug)]
enum Action {
    Move(i32, i32),
    Deliver(usize),
    Radius(i32),
    Percentage(u16),
    Idle,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    player: usize,
    action: Action,
    busy: Option<usize>,
}

fn draw(rng: &mut crate::rng::Rng) -> Vec<Step> {
    // Bias towards chunk edges, the two-chunk radius and the 10% broadcast cap.
    let axis = |rng: &mut crate::rng::Rng| {
        let edge = [0, 16, 32, 51][rng.below(4) as usize];
        let sign = if rng.below(4) == 0 { -1 } else { 1 };
        sign * edge + rng.between(-1, 1) as i32
    };
    (0..64)
        .map(|_| Step {
            player: rng.below(3) as usize,
            action: match rng.below(10) {
                0..=3 => Action::Move(axis(rng), axis(rng)),
                4 | 5 => Action::Deliver(rng.below(3) as usize),
                6 => Action::Radius(rng.between(2, 4) as i32),
                7 => Action::Percentage(if rng.below(2) == 0 { 10 } else { 100 }),
                _ => Action::Idle,
            },
            busy: (rng.below(5) == 0).then(|| rng.below(3) as usize),
        })
        .collect()
}

fn visible(viewer: &Player, target: &Player, percentage: u16) -> bool {
    let [x, _, z] = target.position;
    let chunk = ChunkPos {
        x: (x / 16.).floor() as i32,
        z: (z / 16.).floor() as i32,
    };
    let radius = (16 * viewer.view.radius).min(512 * i32::from(percentage) / 100);
    viewer.chunks.sent.contains(&chunk)
        && (x - viewer.position[0]).hypot(z - viewer.position[2]) <= f64::from(radius)
}

impl Step {
    fn apply(self, game: &mut Game) {
        let Self { player, action, .. } = self;
        match action {
            Action::Move(x, z) => {
                game.players[player].position = [f64::from(x), 64., f64::from(z)];
                game.players[player].moved = true;
                game.update_view_centre(player);
            }
            Action::Deliver(target) => {
                let pos = game.players[target].view.center;
                let chunks = &mut game.players[player].chunks;
                if let Some(i) = chunks.pending.iter().position(|&p| p == pos) {
                    chunks.sent_chunk(i);
                }
            }
            Action::Radius(radius) => game.set_view(
                player,
                View {
                    radius,
                    ..game.players[player].view
                },
            ),
            Action::Percentage(value) => game.shared.config.entity_broadcast_range.set(value),
            Action::Idle => {}
        }
    }
}

fn packets(reader: &mut OutboundReceiver, players: &[Player]) -> Vec<(i32, i32)> {
    let mut actual = Vec::new();
    while let Ok(body) = reader.try_recv() {
        let mut r = Reader::new(&body);
        let kind = r.varint().unwrap();
        match kind {
            REMOVE_ENTITIES => assert_eq!(r.varint().unwrap(), 1),
            ADD_ENTITY | ENTITY_POSITION_SYNC | MOVE_ENTITY_POS => {}
            _ => continue,
        }
        let id = r.varint().unwrap();
        if kind == ENTITY_POSITION_SYNC {
            assert_eq!(r.varint().unwrap(), 1);
            assert_eq!(r.varint().unwrap(), 1);
            let position = std::array::from_fn(|_| r.f64().unwrap());
            assert_eq!(
                Some(position),
                players
                    .iter()
                    .find(|p| p.entity_id == id)
                    .map(|p| p.position)
            );
        }
        actual.push((kind, id));
    }

    actual
}

#[test]
fn peer_packets_match_a_full_visibility_scan() {
    let (_dir, mut game, alice) = joined_game();
    let mut readers = [
        alice,
        join_reader(&mut game, 2, "bob"),
        join_reader(&mut game, 3, "carol"),
    ];
    // Reuse one buffer to put a viewer over the bulk threshold for one tick.
    let backlog = Bytes::from(vec![0; 1024 * 1024]);
    crate::checks::compare(
        0..32,
        draw,
        |step| {
            step.busy
                .map(|_| Step {
                    busy: None,
                    ..*step
                })
                .into_iter()
                .collect()
        },
        |steps| {
            let mut known = [[false; 3]; 3];
            game.shared.config.entity_broadcast_range.set(100);
            for player in &mut game.players {
                player.position = [0., 64., 0.];
                player.view = View {
                    center: ChunkPos { x: 0, z: 0 },
                    radius: 2,
                };
                player.peers.clear();
                player.chunks = ChunkSender::new(player.view);
                let centre = player.chunks.pending.len() - 1;
                player.chunks.sent_chunk(centre);
                player.moved = false;
                player.stream = None;
                player.age = 0;
            }
            for (tick, &step) in steps.iter().enumerate() {
                let before = known;
                let from = game.players[step.player].position;
                step.apply(&mut game);
                let percentage = game.shared.config.entity_broadcast_range.get();
                for reader in &mut readers {
                    while reader.try_recv().is_ok() {}
                }
                if let Some(i) = step.busy {
                    game.players[i].out.send(backlog.clone());
                    assert!(!game.players[i].out.can_send_bulk());
                }
                game.sync_peers();
                for (i, reader) in readers.iter_mut().enumerate() {
                    let viewer = &game.players[i];
                    let actual = packets(reader, &game.players);
                    let mut expected = Vec::new();
                    for (j, target) in game.players.iter().enumerate() {
                        let was = known[i][j];
                        let now = i != j
                            && visible(viewer, target, percentage)
                            && (was || step.busy != Some(i));
                        known[i][j] = now;
                        if now != was {
                            expected.push((
                                if now { ADD_ENTITY } else { REMOVE_ENTITIES },
                                target.entity_id,
                            ));
                        }
                        if now
                            && j == step.player
                            && from != target.position
                            && before.iter().any(|row| row[j])
                        {
                            let fits = from
                                .iter()
                                .zip(target.position)
                                .all(|(a, b)| (-8.0..8.0).contains(&(b - a)));
                            expected.push((
                                if fits {
                                    MOVE_ENTITY_POS
                                } else {
                                    ENTITY_POSITION_SYNC
                                },
                                target.entity_id,
                            ));
                        }
                    }
                    if actual != expected {
                        return Err(format!(
                            "tick {tick}, viewer {i}: got {actual:?}, expected {expected:?}"
                        ));
                    }
                }
            }
            Ok(())
        },
    );
    game.shutdown();
}

/// The client retains the precise coordinate on axes with a zero delta.
fn follow(reader: &mut OutboundReceiver, actor: i32, position: &mut [f64; 3]) -> Vec<i32> {
    let mut events = Vec::new();
    while let Ok(body) = reader.try_recv() {
        let mut r = Reader::new(&body);
        let kind = r.varint().unwrap();
        if !matches!(kind, ADD_ENTITY | MOVE_ENTITY_POS | ENTITY_POSITION_SYNC)
            || r.varint().unwrap() != actor
        {
            continue;
        }
        events.push(kind);
        match kind {
            ADD_ENTITY => {
                r.uuid().unwrap();
                r.varint().unwrap();
                *position = std::array::from_fn(|_| r.f64().unwrap());
            }
            ENTITY_POSITION_SYNC => {
                assert_eq!(r.varint().unwrap(), 1);
                assert_eq!(r.varint().unwrap(), 1);
                *position = std::array::from_fn(|_| r.f64().unwrap());
                assert_eq!(r.varint().unwrap(), 2);
                assert!(!r.bool().unwrap());
            }
            MOVE_ENTITY_POS => {
                assert_eq!(r.varint().unwrap(), 3);
                assert!(!r.bool().unwrap());
                assert_eq!(r.varint().unwrap(), 2);
                for x in position.iter_mut() {
                    let offset = r.u16().unwrap() as i16;
                    if offset != 0 {
                        *x = ((*x * 4096. + 0.5).floor() + f64::from(offset)) / 4096.;
                    }
                }
            }
            _ => unreachable!(),
        }
    }
    events
}

#[test]
fn observers_reconstruct_a_random_walk_across_corrections() {
    let (_dir, mut game, _alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    let mut carol = join_reader(&mut game, 3, "carol");
    let actor = game.players[0].entity_id;
    let start = [-0.5 / 4096., 64., 0.12345];
    crate::checks::compare(
        0..8,
        |rng| {
            (0..1800)
                .map(|_| [rng.between(-2000, 2000), rng.between(-2000, 2000)])
                .collect()
        },
        |_| vec![],
        |steps| {
            for player in &mut game.players {
                player.peers.clear();
                player.stream = None;
                player.position = start;
                player.on_ground = true;
                player.age = 0;
                player.chunks.peer_view = None;
                player.chunks.sent.clear();
                for x in -2..=2 {
                    for z in -2..=2 {
                        player.chunks.sent.insert(ChunkPos { x, z });
                    }
                }
            }
            game.players[2].position[0] = 1000.;
            game.sync_peers();
            let mut first = [0.; 3];
            let mut late = [0.; 3];
            assert_eq!(follow(&mut bob, actor, &mut first), [ADD_ENTITY]);
            assert_eq!(first, start);
            assert!(follow(&mut carol, actor, &mut late).is_empty());
            let mut base = start;
            let mut expected = start;
            let mut expected_late = start;
            let mut samples = 0;
            for (i, &[dx, dz]) in steps.iter().enumerate() {
                let tick = i + 1;
                // Join on a sample tick, so spawn and step share one queue.
                if tick == 374 {
                    game.players[2].position = start;
                    expected_late = base;
                }
                let p = &mut game.players[0];
                p.age = tick as u32;
                p.position[0] += dx as f64 / 10000.;
                p.position[2] += dz as f64 / 10000.;
                p.moved = true;
                let pos = p.position;
                let mut updates = Vec::new();
                if tick.is_multiple_of(2) {
                    samples += 1;
                    if samples > 400 {
                        expected = pos;
                        expected_late = pos;
                        base = pos;
                        samples = 0;
                        updates.push(ENTITY_POSITION_SYNC);
                    } else if tick.is_multiple_of(60)
                        || (pos[0] - base[0]).hypot(pos[2] - base[2]) >= 7.629_394_5e-6_f64.sqrt()
                    {
                        for axis in [0, 2] {
                            let units = |x: f64| (x * 4096. + 0.5).floor();
                            if units(pos[axis]) != units(base[axis]) {
                                expected[axis] = units(pos[axis]) / 4096.;
                                expected_late[axis] = expected[axis];
                            }
                        }
                        base = pos;
                        updates.push(MOVE_ENTITY_POS);
                    }
                }
                game.sync_peers();
                assert_eq!(follow(&mut bob, actor, &mut first), updates);
                assert_eq!(first, expected);
                if tick == 374 {
                    updates.insert(0, ADD_ENTITY);
                }
                let seen = follow(&mut carol, actor, &mut late);
                if tick >= 374 {
                    assert_eq!(seen, updates);
                    assert_eq!(late, expected_late);
                } else {
                    assert!(seen.is_empty());
                }
            }
            Ok(())
        },
    );
    game.shutdown();
}

#[test]
fn a_frozen_rider_disappears_on_confirmation_with_a_distant_third_player() {
    let (_dir, mut game, _alice) = joined_game();
    let _bob = join_reader(&mut game, 2, "bob");
    let _carol = join_reader(&mut game, 3, "carol");
    let chunk = ChunkPos { x: 0, z: 0 };
    super::super::entity_chunks::tests::load(&mut game, chunk);
    for player in &mut game.players[..2] {
        player.chunks.sent.insert(chunk);
    }
    game.players[0].position = [0.5, -60., 0.5];
    game.players[1].position = [2.5, -60., 9.5];
    game.players[2].position = [160.5, -60., 8.5];
    game.set_frozen(true);
    commands::console(&mut game, "summon cow 7.5 -60 4.5 {NoAI:1b,NoGravity:1b}");
    commands::console(&mut game, "ride bob mount @e[type=cow,limit=1]");
    assert_ne!(game.players[1].controls.vehicle, 0);
    let bob = game.players[1].entity_id;
    let check = |game: &mut Game, visible| {
        game.advance_pace();
        game.sync_peers();
        assert_eq!(game.players[0].peers.contains(&bob), visible);
        assert!(!game.players[2].peers.contains(&bob));
    };
    game.step_ticks(1);
    check(&mut game, true);
    game.set_game_mode(1, GameMode::Spectator);
    assert_eq!(game.players[1].controls.vehicle, 0);
    check(&mut game, true);
    game.step_ticks(1);
    check(&mut game, true);
    let exit = game.players[1].awaiting_teleport.unwrap();
    game.apply_packet(1, play::Serverbound::AcceptTeleportation(exit));
    check(&mut game, false);
    game.step_ticks(1);
    check(&mut game, false);
    game.shutdown();
}

#[test]
fn spectator_camera_changes_refresh_existing_pairings() {
    let (_dir, mut game, _alice) = joined_game();
    let _bob = join_reader(&mut game, 2, "bob");
    for player in &mut game.players {
        player.position = [0., 64., 0.];
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    }
    let alice = game.players[0].entity_id;
    let bob = game.players[1].entity_id;
    game.set_game_mode(1, GameMode::Spectator);
    game.sync_peers();
    assert!(!game.players[0].peers.contains(&bob));
    assert!(game.players[1].peers.contains(&alice));

    game.set_game_mode(0, GameMode::Spectator);
    game.players[1].chunks.peer_view = None;
    game.sync_peers();
    assert!(game.players[0].peers.contains(&bob));
    assert!(game.attach_camera(1, alice));
    game.sync_peers();
    assert!(!game.players[0].peers.contains(&bob));
    game.release_camera(1);
    game.sync_peers();
    assert!(game.players[0].peers.contains(&bob));
    game.set_game_mode(0, GameMode::Creative);
    game.players[0].chunks.peer_view = None;
    game.sync_peers();
    assert!(!game.players[0].peers.contains(&bob));
    game.set_game_mode(1, GameMode::Survival);
    game.sync_peers();
    assert!(!game.players[0].peers.contains(&bob));
    game.teleport_player(1, [0., 65., 0.], [0.; 2], [false; 5]);
    game.sync_peers();
    assert!(game.players[0].peers.contains(&bob));
    game.shutdown();
}

#[test]
fn peer_steps_respect_precision_and_mount_boundaries() {
    let (_dir, mut game, _alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    let actor = game.players[0].entity_id;
    let start = [0., 64., 0.];
    for player in &mut game.players {
        player.position = start;
        player.on_ground = true;
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    }
    let mut seen = [0.; 3];
    let mut step = |game: &mut Game, age, x, expected: &[i32]| {
        let p = &mut game.players[0];
        p.age = age;
        p.position[0] = x;
        p.moved = true;
        game.sync_peers();
        assert_eq!(follow(&mut bob, actor, &mut seen), expected);
        seen[0]
    };
    step(&mut game, 0, 0., &[ADD_ENTITY]);
    step(&mut game, 2, 0.00276, &[]);
    assert_eq!(step(&mut game, 4, 0.00277, &[MOVE_ENTITY_POS]), 11. / 4096.);
    step(&mut game, 58, 0.003, &[]);
    assert_eq!(step(&mut game, 60, 0.003, &[MOVE_ENTITY_POS]), 12. / 4096.);
    step(&mut game, 62, 0., &[MOVE_ENTITY_POS]);
    step(&mut game, 64, 8., &[ENTITY_POSITION_SYNC]);
    step(&mut game, 66, 0., &[MOVE_ENTITY_POS]);
    game.players[0].controls.vehicle = 123;
    step(&mut game, 68, 0.5, &[]);
    game.players[0].controls.vehicle = 0;
    assert_eq!(step(&mut game, 70, 0.75, &[ENTITY_POSITION_SYNC]), 0.75);
    game.shutdown();
}

#[test]
fn a_new_observer_never_sees_where_a_teleport_began() {
    let (_dir, mut game, _alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    let mut carol = join_reader(&mut game, 3, "carol");
    let actor = game.players[0].entity_id;
    let (start, end) = ([0., 64., 0.], [1000., 64., 0.]);
    for (player, x) in game.players.iter_mut().zip([0., 0., 1000.]) {
        player.position = [x, 64., 0.];
        player.on_ground = true;
        player.age = 0;
        player.chunks.sent.clear();
        player.chunks.sent.insert(ChunkPos::containing(x, 0.));
    }
    game.sync_peers();
    let mut seen = [0.; 3];
    assert_eq!(follow(&mut bob, actor, &mut seen), [ADD_ENTITY]);
    assert_eq!(seen, start);

    let alice = &mut game.players[0];
    alice.age = 1;
    alice.position = end;
    alice.send_teleport(end, [0.; 2], 0);
    game.sync_peers();
    assert_eq!(follow(&mut carol, actor, &mut seen), [ADD_ENTITY]);
    assert_eq!(seen, end);
    // Mounting drops the correction that would have followed.
    game.players[0].age = 2;
    game.players[0].controls.vehicle = 123;
    game.sync_peers();
    assert!(follow(&mut carol, actor, &mut seen).is_empty());
    game.players[0].controls.vehicle = 0;
    game.shutdown();
}

fn updates(rx: &mut OutboundReceiver, id: i32) -> Vec<(i32, i32)> {
    use glowberry_data::packets::play::clientbound::UPDATE_ATTRIBUTES;
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|body| {
            let mut r = Reader::new(&body);
            if r.varint().unwrap() != UPDATE_ATTRIBUTES || r.varint().unwrap() != id {
                return None;
            }
            assert_eq!(r.varint().unwrap(), 1);
            let attribute = r.varint().unwrap();
            let _base = r.f64().unwrap();
            let count = r.varint().unwrap();
            Some((attribute, count))
        })
        .collect::<Vec<_>>()
}

#[test]
fn equipment_attributes_reach_the_wearer_and_observer_once() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    for player in &mut game.players {
        player.position = [0., 64., 0.];
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    }
    game.sync_peers();
    let id = game.players[1].entity_id;
    let read = |rx: &mut OutboundReceiver| updates(rx, id);
    read(&mut alice);
    read(&mut bob);
    // Protocol ids and modifier counts observed in the attribute_wear plot.
    for (what, expected) in [
        ("weapon.mainhand with iron_sword", vec![(5, 1)]),
        ("weapon.mainhand with diamond_sword", vec![(5, 1)]),
        ("weapon.mainhand with air", vec![(5, 0)]),
        ("armor.feet with diamond_boots", vec![(1, 1), (2, 1)]),
        ("armor.feet with air", vec![(1, 0), (2, 0)]),
    ] {
        commands::console(&mut game, &format!("item replace entity bob {what}"));
        game.tick_player_use(1);
        game.tick_player_use(1);
        assert_eq!(read(&mut alice), expected, "observer of {what}");
        assert_eq!(read(&mut bob), expected, "wearer of {what}");
    }
    game.unpair_player(1);
    game.sync_peers();
    let paired = read(&mut alice);
    for entry in [(5, 0), (1, 0), (2, 0)] {
        assert_eq!(paired.iter().filter(|&&item| item == entry).count(), 1);
    }
    game.shutdown();
}

#[test]
fn swapping_a_weapon_restores_its_removed_modifier() {
    check_replacement(&["item replace entity bob weapon.mainhand with diamond_sword"]);
}

#[test]
fn clearing_and_returning_the_same_weapon_restores_its_modifier() {
    check_replacement(&["clear bob", "give bob iron_sword"]);
}

fn check_replacement(commands: &[&str]) {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    for player in &mut game.players {
        player.position = [0., 64., 0.];
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    }
    game.sync_peers();
    let id = game.players[1].entity_id;
    commands::console(
        &mut game,
        "item replace entity bob weapon.mainhand with iron_sword",
    );
    game.tick_player_use(1);
    for rx in [&mut alice, &mut bob] {
        updates(rx, id);
    }
    commands::console(
        &mut game,
        "attribute bob minecraft:attack_speed modifier remove minecraft:base_attack_speed",
    );
    for rx in [&mut alice, &mut bob] {
        assert_eq!(updates(rx, id), [(5, 0)]);
    }
    for cmd in commands {
        commands::console(&mut game, cmd);
    }
    game.tick_player_use(1);
    game.tick_player_use(1);
    for rx in [&mut alice, &mut bob] {
        assert_eq!(updates(rx, id), [(5, 1)]);
    }
    game.shutdown();
}

#[test]
fn respawn_restores_the_wearers_attributes_and_the_next_pairing() {
    for (nether, keep) in [(false, true), (false, false), (true, true), (true, false)] {
        let (_dir, mut game, mut alice) = joined_game();
        let mut bob = join_reader(&mut game, 2, "bob");
        let spawn = [0., 64., 0.];
        let id = game.players[1].entity_id;
        game.players[0].position = spawn;
        commands::console(&mut game, &format!("gamerule keep_inventory {keep}"));
        commands::console(
            &mut game,
            "item replace entity bob weapon.mainhand with iron_sword",
        );
        commands::console(
            &mut game,
            "item replace entity bob armor.feet with diamond_boots[enchantments={depth_strider:2}]",
        );
        game.tick_player_use(1);
        if nether {
            game.change_dimension(1, Dimension::Nether, spawn, [0.; 2], false);
        }
        let i = game.locate(2).unwrap();
        game.acknowledge_spawn(i);
        commands::console(&mut game, "kill bob");
        let i = game.locate(2).unwrap();
        assert!(game.players[i].vitals.is_dead());
        game.tick_player_use(i);
        updates(&mut bob, id);
        game.finish_respawn(i, Dimension::Overworld, spawn, [0.; 2]);
        for player in &mut game.players {
            player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
        }
        game.tick_player_use(1);
        updates(&mut alice, id);
        game.sync_peers();
        for rx in [&mut bob, &mut alice] {
            let packets = updates(rx, id);
            for key in [1, 2, 5, 37] {
                assert_eq!(
                    packets.iter().rev().find(|p| p.0 == key),
                    Some(&(key, i32::from(keep))),
                    "nether {nether}, keep {keep}, {packets:?}"
                );
            }
        }
        game.shutdown();
    }
}

#[test]
fn a_teleport_changes_soul_speed_once_on_reaching_new_footing() {
    let (_dir, mut game, _alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    game.world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
    let id = game.players[1].entity_id;
    for command in [
        "fill 2 63 9 3 63 9 soul_sand",
        "setblock 5 63 9 stone",
        "tp bob 5.5 64 9.5",
        "item replace entity bob armor.feet with diamond_boots[unbreakable={},enchantments={soul_speed:2}]",
    ] {
        commands::console(&mut game, command);
    }
    game.tick_player_use(1);
    updates(&mut bob, id);
    // Unbreakable, as random wear would send the equipment again.
    // At integer Y the sand is an eighth of a block below the soles.
    // The first hop still finds support in the previous stone column.
    for (x, count) in [(2, None), (3, Some(1)), (2, None), (5, Some(0))] {
        commands::console(&mut game, &format!("tp bob {x}.5 64 9.5"));
        game.tick_player_use(1);
        game.tick_player_use(1);
        let mut actual = updates(&mut bob, id);
        actual.sort_unstable();
        let expected = count.map_or_else(Vec::new, |n| vec![(25, n), (26, n)]);
        assert_eq!(actual, expected, "at x={x}");
    }
    game.shutdown();
}
