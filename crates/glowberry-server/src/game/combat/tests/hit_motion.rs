use super::*;

fn motion_packets(rx: &mut OutboundReceiver, id: i32) -> Vec<bytes::Bytes> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|body| {
            let mut r = Reader::new(body);
            matches!(
                r.varint().unwrap(),
                ids::SET_ENTITY_MOTION | ids::ADD_ENTITY_MOTION
            ) && r.varint().unwrap() == id
        })
        .collect()
}

fn watch(game: &mut Game, clients: &mut [OutboundReceiver; 2]) {
    for p in &mut game.players {
        p.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    }
    game.sync_peers();
    for rx in clients {
        while rx.try_recv().is_ok() {}
    }
}

#[test]
fn direct_hit_sends_knockback_without_replacing_motion() {
    for weapon in ["diamond_sword", "iron_spear"] {
        let (_dir, mut game, mut clients) = arena();
        let spear = weapon == "iron_spear";
        game.players[0].inventory.set_slot(36, item(weapon));
        game.players[0].update_attack_item(0);
        let b = &mut game.players[1];
        let id = b.entity_id;
        if spear {
            b.position[2] = 7.;
        }
        b.nudge([0.25, -0.125, 0.]);
        b.on_ground = false;
        watch(&mut game, &mut clients);
        if spear {
            game.jab(0);
        } else {
            game.attack(0, id);
        }
        game.sync_peers();
        let expected = encode(&play::SetEntityMotion {
            entity_id: id,
            velocity: [0.125, -0.125, 0.4],
        });
        assert_eq!(
            game.players[1].motion.velocity(),
            [0.25, -0.125, 0.],
            "{weapon}"
        );
        assert_eq!(motion_packets(&mut clients[1], id), [expected], "{weapon}");
        assert!(motion_packets(&mut clients[0], id).is_empty(), "{weapon}");
        game.shutdown();
    }
}

#[test]
fn tracked_hit_keeps_momentum_and_sends_both_updates_to_observers() {
    let (_dir, mut game, mut clients) = arena();
    watch(&mut game, &mut clients);
    let id = game.players[1].entity_id;
    game.players[1].nudge([0.25, -0.0784, 0.]);
    let attacker = &game.players[0];
    game.hurt_from(
        1,
        DamageKind::PlayerAttack,
        6.,
        Some((attacker.entity_id, attacker.position)),
    );
    assert!(motion_packets(&mut clients[1], id).is_empty());
    game.sync_peers();
    let expected = encode(&play::SetEntityMotion {
        entity_id: id,
        velocity: [0.125, 0.3608, 0.4],
    });
    assert_eq!(
        motion_packets(&mut clients[1], id),
        std::slice::from_ref(&expected)
    );
    assert_eq!(
        motion_packets(&mut clients[0], id),
        [expected.clone(), expected]
    );
    game.shutdown();
}

fn move_before_hit(game: &mut Game, pose: &str) {
    for x in 6..=9 {
        game.world
            .set_block(BlockPos::new(x, 99, 6), glowberry_data::block::STONE);
    }
    let sprint = pose.starts_with("sprint");
    game.set_sprinting(1, sprint);
    let heights = [
        0., 0., 0.42, 0.7532, 1.00134, 1.16611, 1.24919, 1.2522, 1.17676, 1.02442,
    ];
    let end = match pose {
        "fall" => 9,
        "jump" | "sprintJump" => 2,
        _ => 1,
    };
    for (i, height) in heights[..=end].iter().enumerate() {
        game.players[1].last_tick_position = game.players[1].position;
        game.tick_movement(1);
        let x = 9. - (end - i) as f64 * if sprint { 0.28 } else { 0.21 };
        let pos = [x, 100. + height, 6.];
        game.move_player(
            1,
            play::MovePlayer {
                position: Some(pos),
                rotation: None,
                on_ground: i < 2,
            },
        );
        game.handle_packet(1, play::Serverbound::ClientTickEnd);
        assert_eq!(game.players[1].position, pos);
    }
}

#[test]
fn sprint_jump_adds_forward_motion_before_a_hit() {
    let (_dir, mut game, _clients) = arena();
    game.players[1].position[0] = 9.;
    move_before_hit(&mut game, "sprintJump");
    assert_eq!(game.players[1].motion.velocity, [0., 0.42, 0.2]);
    game.shutdown();
}

fn expected_motion(events: &str, id: i32, kinds: &[&str]) -> Vec<bytes::Bytes> {
    events
        .split('/')
        .filter_map(|event| {
            let (kind, raw) = event.split_once(':')?;
            if !kinds.contains(&kind) {
                return None;
            }
            Some(if kind == "push" {
                encode(&play::AddEntityMotion {
                    entity_id: id,
                    impulse: vector(raw),
                })
            } else {
                encode(&play::SetEntityMotion {
                    entity_id: id,
                    velocity: vector(raw),
                })
            })
        })
        .collect()
}

fn advance(game: &mut Game, index: usize) {
    let p = &game.players[index];
    let y = p.position[1] + p.motion.velocity()[1];
    game.tick_movement(index);
    game.players[index].position[1] = y.max(100.);
    game.players[index].vitals.tick();
}

fn strike(game: &mut Game, hit: &str) {
    let id = game.players[1].entity_id;
    match hit {
        "sweep" => {
            let slot = game
                .summon("minecraft:pig", [8., 100., 6.], Compound::new())
                .unwrap();
            let pig = game.entities.mob(slot).id;
            game.players[0].tracking.insert(pig);
            game.attack(0, pig);
        }
        hit if hit.starts_with("blast") => game.explode(Explosion {
            centre: [9., 101., 4.],
            power: 2.,
            fire: false,
            interaction: Interaction::Keep,
            source: (hit == "blastShield").then_some(crate::game::explosion::Source {
                entity_id: 999,
                cause_id: None,
                silent: false,
            }),
        }),
        "arrowFirst" | "swordFirst" | "teleport" | "dimension" => {
            if hit == "swordFirst" {
                game.attack(0, id);
            }
            strike(game, "arrow");
            match hit {
                "arrowFirst" => game.attack(0, id),
                "teleport" => game.teleport_player(1, [11., 100., 6.], [0.; 2], [false; 5]),
                "dimension" => {
                    game.change_dimension(
                        1,
                        crate::world::Dimension::Nether,
                        [11., 100., 6.],
                        [0.; 2],
                        false,
                    );
                    load(game, ChunkPos { x: 0, z: 0 });
                }
                _ => {}
            }
        }
        "arrow" => {
            let a = &game.players[0];
            game.hurt_with_source(
                1,
                DamageKind::Arrow,
                6.,
                HitSource {
                    cause: Some((a.entity_id, a.position)),
                    direct: Some(999),
                    direction: Some([0., 1.]),
                    ..Default::default()
                },
            );
        }
        "trident" => {
            use crate::entity::arrow::{Arrow, Kind};
            let mut arrow = Arrow::new(Uuid::new_v4().as_u128(), [9., 101., 5.], [0., 0., 1.]);
            arrow.id = game.next_entity_id;
            game.next_entity_id += 1;
            arrow.owner_id = game.players[0].entity_id;
            arrow.owner = game.players[0].uuid.as_u128();
            arrow.kind = Kind::trident(&item("trident"), false);
            let slot = game.entities.add_arrow(arrow);
            game.tick_arrow(slot);
        }
        "wind" | "snowball" => {
            game.players[0]
                .inventory
                .set_slot(36, item(if hit == "wind" { "wind_charge" } else { hit }));
            let next = game.entities.len();
            use_hand(game, 0, Hand::Main);
            let slot = game.entities.at(next);
            let ball = game.entities.fireball_mut(slot);
            ball.pos = [9., 101., 5.];
            ball.velocity = [0., 0., 1.];
            game.tick_fireball(slot);
        }
        "zombie" | "ravager" => {
            let slot = game
                .summon(&format!("minecraft:{hit}"), [8., 100., 4.], Compound::new())
                .unwrap();
            game.entities.mob_mut(slot).yaw = 0.;
            let damage = game
                .entities
                .mob(slot)
                .registered_attribute("minecraft:attack_damage")
                .unwrap();
            game.strike_living(slot, Living::Player(1), damage as f32);
        }
        "jab" => game.jab(0),
        "charge" => {
            use_hand(game, 0, Hand::Main);
            game.players[0].known_movement = [0., 0., 0.6];
            for _ in 0..20 {
                game.ticks += 1;
                game.tick_spear(0);
                if game.players[1].vitals.health < 100. {
                    break;
                }
            }
        }
        _ => game.attack(0, id),
    }
}

fn replay(sample: &[&str]) {
    let fields = sample[0].split_whitespace().collect::<Vec<_>>();
    let [hit, pose, "-1", hp, before, _, ..] = fields[..] else {
        panic!("{}", sample[0])
    };
    let tracking = fields.len() == 7;
    let (_dir, mut game, mut clients) = arena();
    for x in 7..=12 {
        for z in 3..=10 {
            game.world
                .set_block(BlockPos::new(x, 99, z), glowberry_data::block::STONE);
        }
    }
    let victim = usize::from(hit != "thorns");
    for i in 0..2 {
        game.change_attribute(
            Living::Player(i),
            "minecraft:max_health",
            attributes::Change::Base(100.),
        );
        game.players[i].vitals.health = 100.;
    }
    let weapon = match hit {
        "smash" => item("mace"),
        "axe" => item("diamond_axe"),
        "jab" | "charge" => item("iron_spear"),
        "enchanted" => crate::game::bows::tests::enchanted("diamond_sword", "knockback", 2),
        _ => item("diamond_sword"),
    };
    let a = &mut game.players[0];
    a.inventory.set_slot(36, weapon);
    a.update_attack_item(0);
    if hit == "smash" {
        a.on_ground = false;
        a.vitals.fall_distance = 5.;
    }
    a.sprinting = matches!(hit, "sprint" | "arrowFirst" | "swordFirst");
    let b = &mut game.players[1];
    b.position = if matches!(hit, "jab" | "charge") {
        [8., 100., 7.]
    } else {
        [9., 100., 6.]
    };
    match hit {
        "thorns" => b.inventory.set_slot(
            6,
            crate::game::bows::tests::enchanted("iron_chestplate", "thorns", 10),
        ),
        "partial" => {
            b.inventory.set_slot(8, item("netherite_boots"));
            b.sent_equipment[2] = b.inventory.slot(8).clone();
        }
        "blastCreative" => b.game_mode = GameMode::Creative,
        "blastWall" => {
            for x in 8..=9 {
                for y in 100..=102 {
                    game.world
                        .set_block(BlockPos::new(x, y, 5), glowberry_data::block::STONE);
                }
            }
        }
        "blastResistance" => {
            use crate::effects::{Effect, EffectId};
            game.add_effect(
                Living::Player(1),
                Effect::new(
                    EffectId::named("minecraft:resistance").unwrap(),
                    200,
                    4,
                    true,
                ),
            );
        }
        "axe" | "blastShield" => {
            b.inventory.set_slot(45, item("shield"));
            b.yaw = 180.;
            use_hand(&mut game, 1, Hand::Off);
            game.ticks += 10;
        }
        "ride" => {
            let id = b.entity_id;
            let pig = game
                .summon("minecraft:pig", [9., 100., 6.], Compound::new())
                .unwrap();
            assert!(game.ride(id, game.entities.mob(pig).id));
        }
        _ => {}
    }
    if hit == "immune" || pose == "resistant" {
        game.change_attribute(
            Living::Player(victim),
            "minecraft:knockback_resistance",
            attributes::Change::Base(1.),
        );
    }
    let p = &mut game.players[victim];
    let id = p.entity_id;
    p.on_ground = pose != "air";
    if !p.on_ground {
        p.position[1] += 0.5;
    }
    p.sprinting = pose == "running";
    if hit == "move" {
        move_before_hit(&mut game, pose);
    } else {
        p.nudge(match pose {
            "running" | "watched" | "alone" | "resistant" => [0.28, 0., 0.],
            "air" => [0.1, -0.2, 0.],
            "still" => [0.; 3],
            "tiny" => [0.001, 0., 0.],
            "diagonal" => [0.0025, 0., 0.0025],
            "mixed" => [0.001, 0., 0.004],
            "edge" => [0.003, 0., 0.],
            "below" => [0.00299, 0., 0.],
            _ => panic!("{pose}"),
        });
    }
    if hit == "drift" {
        game.tick_movement(1);
    }
    if pose != "alone" {
        watch(&mut game, &mut clients);
    }
    if matches!(hit, "weaker" | "stronger" | "again") {
        let a = &game.players[0];
        game.hurt_from(
            1,
            DamageKind::PlayerAttack,
            if hit == "stronger" { 2. } else { 9. },
            Some((a.entity_id, a.position)),
        );
        game.sync_peers();
        for _ in 0..if hit == "again" { 11 } else { 1 } {
            advance(&mut game, 1);
        }
        for rx in &mut clients {
            while rx.try_recv().is_ok() {}
        }
    }
    let check = |game: &Game, index: usize, raw: &str, row: &str| {
        let v = game.players[index].motion.velocity();
        if tracking {
            for (actual, expected) in v.into_iter().zip(vector(raw)) {
                assert!((actual - expected).abs() < 1e-6, "{row}: {v:?}");
            }
        } else {
            let [x, y, z] = v;
            assert_eq!(format!("{x:.5},{y:.5},{z:.5}"), raw, "{row}");
        }
    };
    assert_eq!(
        game.players[victim].vitals.health,
        hp.parse::<f32>().unwrap(),
        "{}",
        sample[0]
    );
    check(&game, victim, before, sample[0]);
    strike(&mut game, hit);
    let row = sample[1];
    let after = row.split_whitespace().collect::<Vec<_>>();
    let index = game.players.iter().position(|p| p.entity_id == id).unwrap();
    let health = game.players[index].vitals.health;
    if hit == "thorns" {
        assert!(health < 100., "{row}");
    } else {
        assert_eq!(health, after[3].parse::<f32>().unwrap(), "{row}");
    }
    assert_eq!(
        motion_packets(&mut clients[victim], id),
        expected_motion(after[5], id, &["motion", "push"]),
        "{row}"
    );
    check(&game, index, after[4], row);
    if tracking {
        game.sync_peers();
        assert_eq!(
            motion_packets(&mut clients[victim], id),
            expected_motion(after[6], id, &["both"]),
            "{row}"
        );
        assert_eq!(
            motion_packets(&mut clients[1 - victim], id),
            if hit == "dimension" || pose == "alone" {
                Vec::new()
            } else {
                expected_motion(after[6], id, &["peer", "both"])
            },
            "{row}"
        );
        let spawn = after[6]
            .split('/')
            .find_map(|s| s.strip_prefix("spawn:"))
            .unwrap();
        if hit == "dimension" {
            // Alice follows Bob after the old tracking relationship ended.
            let destination = game.dimension();
            game.enter(crate::world::Dimension::Overworld);
            game.change_dimension(0, destination, [6., 100., 6.], [0.; 2], false);
            check_pairing(&mut game, index, vector(spawn), &mut clients[0]);
        } else {
            check_spawn(&mut game, index, vector(spawn));
        }
    }
    for row in &sample[2..] {
        advance(&mut game, victim);
        check(&game, index, row.split_whitespace().nth(4).unwrap(), row);
    }
    game.shutdown();
}

#[test]
fn hit_motion_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_HIT_MOTION") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let rows = trace.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 18 * 6);
    for sample in rows.as_chunks::<6>().0 {
        replay(sample);
    }
}

#[test]
fn hit_tracking_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_HIT_TRACKING") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let rows = trace.lines().collect::<Vec<_>>();
    assert_eq!(rows.len(), 90 * 2);
    for sample in rows.as_chunks::<2>().0 {
        replay(sample);
    }
}

#[test]
fn diagonal_drift_survives_until_the_next_hit() {
    let (_dir, mut game, _clients) = arena();
    game.world
        .set_block(BlockPos::new(8, 99, 6), glowberry_data::block::STONE);
    game.players[1].nudge([0.0025, 0., 0.0025]);
    game.tick_movement(1);
    let [x, _, z] = game.players[1].motion.velocity();
    assert!(x > 0. && x == z);
    game.shutdown();
}

fn check_spawn(game: &mut Game, index: usize, velocity: [f64; 3]) {
    let mut late = join_probe(game, [6., 100., 6.]);
    check_pairing(game, index, velocity, &mut late);
}

fn check_pairing(game: &mut Game, index: usize, velocity: [f64; 3], late: &mut OutboundReceiver) {
    let p = &game.players[index];
    let mut spawn = p.add_entity(game.player_entity_type);
    if let Some(stream) = &p.stream {
        spawn.position = stream.spawn_position(p.position);
    }
    spawn.velocity = velocity;
    game.players
        .last_mut()
        .unwrap()
        .chunks
        .sent
        .insert(ChunkPos { x: 0, z: 0 });
    game.sync_peers();
    let p = &game.players[index];
    let expected = encode(&spawn);
    let spawned = std::iter::from_fn(|| late.try_recv().ok()).find(|body| {
        let mut r = Reader::new(body);
        r.varint().unwrap() == ids::ADD_ENTITY && r.varint().unwrap() == p.entity_id
    });
    assert_eq!(spawned, Some(expected));
}

#[test]
fn late_observer_gets_the_last_tracked_velocity() {
    let (_dir, mut game, mut clients) = arena();
    watch(&mut game, &mut clients);
    let a = &game.players[0];
    game.hurt_from(
        1,
        DamageKind::PlayerAttack,
        6.,
        Some((a.entity_id, a.position)),
    );
    game.sync_peers();
    game.tick_movement(1);
    check_spawn(&mut game, 1, [0., 0.4, 0.4]);
    game.shutdown();
}

#[test]
fn unwatched_hit_sends_motion_before_drag() {
    let (_dir, mut game, mut clients) = arena();
    let id = game.players[1].entity_id;
    strike(&mut game, "arrow");
    game.tick_movement(1);
    assert_eq!(
        motion_packets(&mut clients[1], id),
        [encode(&play::SetEntityMotion {
            entity_id: id,
            velocity: [0., 0.4, 0.4],
        })]
    );
    game.shutdown();
}

#[test]
fn sprint_hit_slows_only_horizontal_motion() {
    let (_dir, mut game, _clients) = arena();
    let a = &mut game.players[0];
    a.sprinting = true;
    a.nudge([0.25, -0.125, -0.5]);
    strike(&mut game, "sprint");
    assert_eq!(game.players[0].motion.velocity, [0.15, -0.125, -0.3]);
    game.shutdown();
}

#[test]
fn sprint_hit_supersedes_a_pending_arrow_update() {
    let (_dir, mut game, mut clients) = arena();
    watch(&mut game, &mut clients);
    let id = game.players[1].entity_id;
    let a = &mut game.players[0];
    a.inventory.set_slot(36, item("diamond_sword"));
    a.update_attack_item(0);
    a.sprinting = true;
    strike(&mut game, "arrow");
    game.attack(0, id);
    game.sync_peers();
    assert_eq!(
        motion_packets(&mut clients[1], id),
        [encode(&play::SetEntityMotion {
            entity_id: id,
            velocity: [0., 0.4, 0.7],
        })]
    );
    game.shutdown();
}

#[test]
fn fully_resisted_arrow_echoes_unchanged_velocity() {
    let (_dir, mut game, mut clients) = arena();
    game.change_attribute(
        Living::Player(1),
        "minecraft:knockback_resistance",
        attributes::Change::Base(1.),
    );
    game.players[1].nudge([0.25, 0., 0.]);
    watch(&mut game, &mut clients);
    let id = game.players[1].entity_id;
    strike(&mut game, "arrow");
    game.sync_peers();
    for rx in &mut clients {
        assert_eq!(
            motion_packets(rx, id),
            [encode(&play::SetEntityMotion {
                entity_id: id,
                velocity: [0.25, 0., 0.],
            })]
        );
    }
    game.shutdown();
}

#[test]
fn creative_blast_sends_only_the_additive_push_to_the_victim() {
    let (_dir, mut game, mut clients) = arena();
    game.players[1].game_mode = GameMode::Creative;
    watch(&mut game, &mut clients);
    let id = game.players[1].entity_id;
    strike(&mut game, "blast");
    game.sync_peers();
    let packets = motion_packets(&mut clients[1], id);
    assert_eq!(packets.len(), 1);
    assert_eq!(
        Reader::new(&packets[0]).varint().unwrap(),
        ids::ADD_ENTITY_MOTION
    );
    game.shutdown();
}

#[test]
fn teleport_replaces_pending_arrow_speed_for_all_viewers() {
    let (_dir, mut game, mut clients) = arena();
    game.players[1].nudge([0.25, 0., 0.]);
    watch(&mut game, &mut clients);
    let id = game.players[1].entity_id;
    strike(&mut game, "arrow");
    game.teleport_player(1, [11., 100., 6.], [0.; 2], [false; 5]);
    game.sync_peers();
    let reset = encode(&play::SetEntityMotion {
        entity_id: id,
        velocity: [0.; 3],
    });
    assert_eq!(
        motion_packets(&mut clients[1], id),
        std::slice::from_ref(&reset)
    );
    assert_eq!(motion_packets(&mut clients[0], id), [reset.clone(), reset]);
    check_spawn(&mut game, 1, [0.; 3]);
    game.shutdown();
}
