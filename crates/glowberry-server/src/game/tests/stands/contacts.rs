use super::*;
use crate::entity::{CLOUDS, CRYSTALS, EYES};
use glowberry_protocol::packets::block::UseItem;

#[test]
fn contacts_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_CONTACT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(std::path::Path::new(&dir).join("movement.txt")).unwrap();
    replay_contacts(&trace);
}

#[test]
fn flight_edge_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_FLIGHT_EDGE") else {
        return;
    };
    replay_contacts(&std::fs::read_to_string(path).unwrap());
}

fn replay_contacts(trace: &str) {
    let cart_steps = trace.lines().any(|line| line == "cart_steps");
    let mut replay = Replay::new();
    let mut plot = "";
    let mut target = None;
    let mut label = "e1";
    let mut ticks = 0;
    let mut faults = 0;
    let mut messages = 0;
    let mut packet_faults = 0;
    let mut compared = 0;
    let mut audit = std::env::var_os("GLOWBERRY_CONTACT_PACKETS")
        .map(|path| std::fs::File::create(path).unwrap());
    let mut watch = false;
    let mut failed = false;
    let mut limits = false;
    let lines: Vec<_> = trace.lines().collect();
    for step in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let action = &step[0][2..];
        if action == "affected" {
            continue;
        }
        if action.starts_with("watch ") {
            watch = true;
            continue;
        }
        if action == "limits" {
            limits = true;
            let game = &mut replay.game;
            // The probe supplies the delivered chunks. A second delivery would
            // invalidate a stationary viewer's range check mid-flight.
            for player in &mut game.players {
                player.chunks.pending.clear();
            }
            // The probe forces a square of radius two independently of its viewers.
            for line in &step[1..] {
                let Some(row) = line.strip_prefix("chunk ") else {
                    continue;
                };
                let mut fields = row.split_whitespace();
                let pos = ChunkPos {
                    x: fields.next().unwrap().parse().unwrap(),
                    z: 0,
                };
                let ticking = fields.next().unwrap() == "true";
                let loaded = fields.next().unwrap() == "true";
                let sent = fields.next().unwrap() == "true";
                if ticking {
                    game.world.forced.set(pos, true);
                }
                if loaded {
                    entity_chunks::tests::load(game, pos);
                }
                if sent {
                    for player in &mut game.players {
                        player.chunks.sent.insert(pos);
                    }
                }
            }
            game.shared.config.simulation_distance.set(2);
        } else if let Some(distance) = action.strip_prefix("simulation ") {
            replay
                .game
                .shared
                .config
                .simulation_distance
                .set(distance.parse().unwrap());
        } else if let Some(distance) = action.strip_prefix("view ") {
            for player in &mut replay.game.players {
                player.view.radius = distance.parse().unwrap();
            }
        } else if let Some(frozen) = action.strip_prefix("freeze ") {
            replay.game.set_frozen(frozen.parse().unwrap());
        } else if action == "improved" {
            replay.game.world.set_cart_experiment(true);
        } else if action == "reload e1" {
            let game = &mut replay.game;
            let id = target.unwrap();
            let slot = game.entities.by_id(id).unwrap();
            let nbt = game
                .entities
                .snapshot(slot)
                .unwrap()
                .into_disk_nbt()
                .unwrap();
            let entry = StoredEntity::read_counting(
                nbt,
                game.world.mob_registry(),
                &mut Default::default(),
            )
            .unwrap();
            game.entities.remove_where(|_, s| s == slot);
            game.restore_entity(entry, id);
            label = "e2";
        } else if action == "edge" {
            let all = &mut replay.game.entities;
            if let Some(slot) = target.and_then(|id| all.by_id(id)) {
                let bounds = all.volume(slot);
                let x = 8.97 + (bounds.max[0] - bounds.min[0]) / 2.;
                all.put(slot, [x, 85.7, 8.5]);
            }
        } else if action == "seedhook" {
            let all = &mut replay.game.entities;
            if let Some(slot) = target.and_then(|id| all.by_id(id)) {
                all.bobber_mut(slot).random = glowberry_features::random::CarverRandom::new(42);
            }
        } else if action == "Alice air" {
            replay.packet(
                0,
                play::Serverbound::UseItem(UseItem {
                    hand: Hand::Main,
                    sequence: 1,
                    yaw: 0.,
                    pitch: 0.,
                }),
            );
            target = replay.game.players[0].bobber.map(|v| v.get());
        } else if let Some(name) = action.strip_prefix("plot ") {
            plot = name;
            label = "e1";
            watch = false;
            failed = false;
            // Uncontained sources must not inherit a scheduled fluid tick
            // from clearing a different column in the previous plot.
            if matches!(
                name.split_whitespace().next(),
                Some("lift" | "through" | "drift" | "hook" | "launch")
            ) {
                replay = Replay::new();
            }
            replay.step("plot");
            for player in 0..2 {
                replay.game.set_game_mode(player, GameMode::Creative);
            }
            target = None;
        } else if let Some(spec) = action.strip_prefix("put ") {
            let (kind, coords) = spec.split_once(' ').unwrap();
            let (kind, tag) = kind.find('{').map_or((kind, ""), |at| kind.split_at(at));
            replay.step(&format!("cmd summon {kind} {coords} {tag}"));
            target = replay
                .game
                .entities
                .all_slots()
                .map(|s| replay.game.entities.identity(s).0)
                .max();
        } else if let Some(speed) = action
            .strip_prefix("speed ")
            .or_else(|| action.strip_prefix("Alice line "))
        {
            if let Some(slot) = target.and_then(|id| replay.game.entities.by_id(id)) {
                let value = vector(&speed.replace(' ', ","));
                let all = &mut replay.game.entities;
                match slot.pool() {
                    EYES => all.eye_mut(slot).velocity = value,
                    CRYSTALS => all.crystal_mut(slot).velocity = value,
                    CLOUDS => {
                        std::sync::Arc::make_mut(all.extra_mut(slot).get_or_insert_default())
                            .insert("Motion", value.map(Tag::Double).to_vec());
                    }
                    // Like the probe, set the vector without flagging an impulse.
                    _ => *all.velocity_mut(slot).unwrap() = value,
                }
            }
        } else if action.starts_with("travel ") {
            let game = &mut replay.game;
            if plot == "rider" {
                game.players[0].controls.reported = true;
            }
            if let Some(slot) = target.and_then(|id| game.entities.by_id(id))
                && slot.pool() == ITEMS
                && let Some(phase) = step.iter().find_map(|line| line.strip_prefix("phase e1 "))
            {
                let item = game.entities.item_mut(slot);
                if item.ticks == 0 {
                    item.ticks = phase.parse::<u32>().unwrap().wrapping_sub(item.id as u32) & 3;
                }
            }
            // Pairing is part of the summon. Only a world tick advances tracking.
            if let Some(slot) = target.and_then(|id| game.entities.by_id(id)) {
                game.pair_visible(
                    slot,
                    game.entities.identity(slot).0,
                    game.shared.config.entity_broadcast_range.get(),
                );
            }
            for client in &mut replay.clients {
                while client.packets.try_recv().is_ok() {}
            }
            let leap = plot.strip_prefix("leap ").map(|kind| {
                let slot = game.entities.by_id(target.unwrap()).unwrap();
                (kind, game.entities.identity(slot).1)
            });
            let mut placed = None;
            let mut tracking = true;
            for tick in step[1..].split_inclusive(|line| line.starts_with("end ")) {
                let Some(number) = tick.last().and_then(|line| line.strip_prefix("end ")) else {
                    continue;
                };
                ticks += 1;
                // Both fake clients stay connected across the whole script.
                for player in &mut game.players {
                    player.keep_alive_pending = None;
                }
                game.tick();
                if limits && plot == "floor rocket" {
                    tracking &= !tick.iter().any(|line| line.ends_with(" remove e1"));
                    for player in &game.players {
                        assert_eq!(
                            player.tracking.contains(&target.unwrap()),
                            tracking,
                            "rocket tracking at {number}"
                        );
                    }
                }
                if watch {
                    for line in tick {
                        if let Some(state) = line.strip_prefix(&format!("B {number} 8 86 8 ")) {
                            placed = Some(probe_block(state));
                        }
                    }
                    for y in 80..=86 {
                        let block = game.world.block(BlockPos::new(8, y, 8));
                        let want = match y {
                            85 => probe_block("powder_snow"),
                            86 => placed.unwrap_or_else(|| probe_block("air")),
                            _ => probe_block("air"),
                        };
                        assert_eq!(block, want, "{plot} tick {number} at {y}");
                    }
                }
                for client in &mut replay.clients {
                    let prefix = format!("{} {number} motion {label} ", client.name);
                    let want: Vec<_> = tick
                        .iter()
                        .filter_map(|line| line.strip_prefix(&prefix).map(vector))
                        .collect();
                    let viewer = format!("{} {number} ", client.name);
                    let expected_packets: Vec<_> = tick
                        .iter()
                        .filter_map(|line| {
                            let mut fields = line.strip_prefix(&viewer)?.split_whitespace();
                            let kind = fields.next()?;
                            if fields.next()? != label {
                                return None;
                            }
                            match kind {
                                "move" => {
                                    let mut tail = fields.rev().skip(1);
                                    let turns = tail.next().unwrap() == "true";
                                    let moves = tail.next().unwrap() == "true";
                                    Some(match (moves, turns) {
                                        (true, true) => "move_rot",
                                        (true, false) => "move",
                                        (false, true) => "rot",
                                        _ => panic!("empty movement {line}"),
                                    })
                                }
                                "sync" | "motion" | "steps" | "teleport" => Some(kind),
                                _ => None,
                            }
                        })
                        .collect();
                    let mut packets = Vec::new();
                    let mut got = Vec::new();
                    let mut particles = 0;
                    while let Ok(packet) = client.packets.try_recv() {
                        let mut reader = Reader::new(&packet);
                        let packet_id = reader.varint().unwrap();
                        particles += usize::from(packet_id == clientbound::LEVEL_PARTICLES);
                        let kind = match packet_id {
                            clientbound::SET_ENTITY_MOTION => "motion",
                            clientbound::MOVE_ENTITY_POS => "move",
                            clientbound::MOVE_ENTITY_POS_ROT => "move_rot",
                            clientbound::MOVE_ENTITY_ROT => "rot",
                            clientbound::ENTITY_POSITION_SYNC => "sync",
                            clientbound::TELEPORT_ENTITY => "teleport",
                            clientbound::MOVE_MINECART_ALONG_TRACK if cart_steps => "steps",
                            _ => continue,
                        };
                        if Some(reader.varint().unwrap()) == target {
                            packets.push(kind);
                            if kind == "motion" {
                                got.push(reader.packed_vector().unwrap());
                            }
                        }
                    }
                    if matches!(
                        plot,
                        "hook rise" | "hook sink" | "reload arrow" | "reload snowball"
                    ) {
                        let start = format!("{} {number} particles ", client.name);
                        let expected = tick.iter().filter(|line| line.starts_with(&start)).count();
                        assert_eq!(particles, expected, "{plot} {start}");
                    }
                    messages += want.len();
                    for (a, b) in want.iter().zip(&got) {
                        // Half a packed component plus half a printed decimal unit.
                        let scale = a.iter().copied().map(f64::abs).fold(1., f64::max).ceil();
                        assert!(
                            (0..3).all(|i| (a[i] - b[i]).abs() <= scale / 32766. + 0.0000051),
                            "{plot} {prefix}{a:?} got {b:?}"
                        );
                        compared += 1;
                    }
                    if expected_packets != packets {
                        packet_faults += 1;
                        if let Some(file) = &mut audit {
                            use std::io::Write;
                            writeln!(
                                file,
                                "{plot} | {viewer}{expected_packets:?} got {packets:?}"
                            )
                            .unwrap();
                        }
                    }
                }
                let expected = tick.iter().find_map(|line| {
                    let mut fields = line.strip_prefix("D ")?.split_whitespace();
                    fields.next()?;
                    (fields.next()? == label).then_some(fields)
                });
                let live = target.and_then(|id| game.entities.by_id(id)).filter(|&s| {
                    // The probe enumerates only entities in loaded chunks.
                    let [x, _, z] = game.entities.identity(s).2;
                    !game.entities.removed(s)
                        && (!limits || game.world.loaded(ChunkPos::containing(x, z)).is_some())
                });
                if failed {
                    continue;
                }
                if let (Some(mut fields), Some(slot)) = (expected.clone(), live) {
                    let pos = vector(fields.nth(3).unwrap());
                    let vel = vector(fields.next().unwrap());
                    let fall: f64 = fields.next().unwrap().parse().unwrap();
                    let ground: bool = fields.next().unwrap().parse().unwrap();
                    let actual = game.entities.identity(slot).2;
                    let speed = match slot.pool() {
                        EYES => game.entities.eye(slot).velocity,
                        CRYSTALS => game.entities.crystal(slot).velocity,
                        CLOUDS => game.entities.cloud(slot).saved.motion(),
                        _ => game.entities.velocity(slot),
                    };
                    let grounded = game.entities.on_ground(slot);
                    let mut distance = 0.;
                    game.entities.lift(slot, |_, f| distance = *f);
                    if (0..3).any(|i| {
                        (actual[i] - pos[i]).abs() > 1e-6 || (speed[i] - vel[i]).abs() > 1e-6
                    }) || (distance - fall).abs() > 0.000051
                        || grounded != ground
                    {
                        eprintln!(
                            "DIFF {plot} tick {number} {pos:?} {vel:?} {fall} {ground} got {actual:?} {speed:?} {distance} {grounded}"
                        );
                        failed = true;
                    }
                } else if expected.is_some() != live.is_some() {
                    eprintln!(
                        "DIFF {plot} tick {number} expected alive {}",
                        expected.is_some()
                    );
                    failed = true;
                }
                faults += usize::from(failed);
            }
            if let Some((kind, uuid)) = leap {
                // The probe cannot enumerate the shot until its destination loads.
                // These are the first positions on bringing chunk 12 back into view.
                let x = match kind {
                    "arrow" => 204.5,
                    "snowball" => 202.900002,
                    "fireball" => 196.594998,
                    _ => panic!("unknown leap {kind}"),
                };
                game.unload_chunks();
                entity_chunks::tests::load(game, ChunkPos { x: 12, z: 0 });
                let restored: Vec<_> = game
                    .entities
                    .all_slots()
                    .filter(|&s| !game.entities.removed(s) && game.entities.identity(s).1 == uuid)
                    .collect();
                assert_eq!(restored.len(), 1, "lost or duplicated {kind}");
                let slot = restored[0];
                assert!(
                    (game.entities.identity(slot).2[0] - x).abs() < 1e-6,
                    "{kind}"
                );
                game.unload_chunks();
            }
        } else {
            replay.step(action);
        }
    }
    assert!(ticks > 0);
    assert!(compared > 0);
    eprintln!(
        "{ticks} ticks, {messages} motions, {compared} matched, {packet_faults} viewer ticks with different packet timing"
    );
    assert_eq!(packet_faults, 0, "movement packet timing");
    assert_eq!(faults, 0, "{ticks} ticks");
}

#[test]
fn crossing_a_web_slows_the_next_move_even_after_reload() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd setblock 8 85 8 cobweb");
    replay.step("cmd summon item 6.5 85.5 8.5 {Item:{id:diamond,count:1},Motion:[3d,0d,0d]}");
    let game = &mut replay.game;
    game.tick();
    let slot = game.entities.at(0);
    assert_eq!(game.entities.item(slot).pos[0], 9.5);
    assert!(
        !game
            .entities
            .snapshot_data(slot)
            .unwrap()
            .contains("glowberry:snare")
    );
    let data = game
        .entities
        .snapshot(slot)
        .unwrap()
        .into_disk_nbt()
        .unwrap();
    let StoredEntity::Item(mut drop) =
        StoredEntity::read_counting(data, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!("lost the drop")
    };
    drop.id = game.entities.item(slot).id;
    *game.entities.item_mut(slot) = drop;
    game.tick();
    let drop = game.entities.item(slot);
    assert!((drop.pos[0] - 10.235).abs() < 1e-6);
    assert_eq!(drop.vel, [0.; 3]);
}

#[test]
fn a_column_pushes_a_pearl_before_launch_and_an_arrow_after_it() {
    let mut replay = Replay::new();
    for (kind, y, vy) in [("ender_pearl", 82.5297, 0.0897), ("arrow", 82.5, 0.0094)] {
        replay.step("plot");
        replay.step("cmd fill 8 80 8 8 92 8 bubble_column[drag=false] strict");
        replay.step(&format!("cmd summon {kind} 8.5 82.5 8.5"));
        let game = &mut replay.game;
        game.tick();
        let slot = game.entities.at(0);
        assert!(
            (game.entities.identity(slot).2[1] - y).abs() < 1e-6,
            "{kind}"
        );
        assert!(
            (game.entities.velocity(slot)[1] - vy).abs() < 1e-6,
            "{kind}"
        );
    }
}

#[test]
fn powder_landing_depends_on_the_distance_already_fallen() {
    let mut replay = Replay::new();
    for (height, above) in [(87, "sand"), (94, "air")] {
        replay.step("plot");
        replay.step("cmd setblock 8 85 8 powder_snow");
        replay.step(&format!(
            r#"cmd summon falling_block 8.5 {height} 8.5 {{BlockState:"minecraft:sand",Time:1}}"#
        ));
        for _ in 0..30 {
            replay.game.tick();
        }
        for (y, state) in [(86, above), (85, "powder_snow"), (80, "air")] {
            assert_eq!(
                replay.game.world.block(BlockPos::new(8, y, 8)),
                probe_block(state),
                "from {height} at {y}"
            );
        }
    }
}

#[test]
fn edited_fall_distance_reaches_flying_bodies() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd summon arrow 8.5 85 8.5");
    replay.step("cmd item replace entity Alice weapon.mainhand with fishing_rod");
    replay.packet(
        0,
        play::Serverbound::UseItem(UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.,
            pitch: 0.,
        }),
    );
    let game = &mut replay.game;
    assert_eq!(game.entities.len(), 2);
    for i in 0..2 {
        let slot = game.entities.at(i);
        let mut data = game.entities.snapshot_data(slot).unwrap();
        data.insert("fall_distance", 3.5_f64);
        game.entities
            .rewrite(slot, data, game.world.mob_registry(), 0)
            .unwrap();
        game.entities.lift(slot, |_, fall| {
            assert_eq!(*fall, 3.5);
            *fall = 1.;
        });
        assert_eq!(
            game.entities
                .snapshot_data(slot)
                .unwrap()
                .double("fall_distance"),
            Some(1.)
        );
    }
}

#[test]
fn passenger_contact_is_private_to_disk_saves() {
    use crate::entity::{physics::Snare, saved::EntityTree};
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd summon oak_boat 8.5 85 8.5");
    replay.step("cmd summon armor_stand 8.5 85 8.5");
    let all = &mut replay.game.entities;
    let root = all.at(0);
    let passenger = all.at(1);
    all.boat_mut(root).snare = Snare::Web;
    let tree = || {
        StoredEntity::Tree(Box::new(EntityTree {
            entity: all.snapshot_single(root).unwrap(),
            passengers: vec![all.snapshot_tree(passenger).unwrap()],
        }))
    };
    assert!(!tree().into_nbt().unwrap().contains("glowberry:snare"));
    assert_eq!(
        tree().into_disk_nbt().unwrap().byte("glowberry:snare"),
        Some(1)
    );
}

#[test]
fn powder_at_head_height_does_not_cancel_a_web_at_the_feet() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd setblock 8 85 8 cobweb strict");
    replay.step("cmd setblock 8 86 8 powder_snow strict");
    replay.step("cmd summon armor_stand 8.5 85.25 8.5");
    replay.game.tick();
    replay.game.tick();
    let all = &replay.game.entities;
    assert!((all.identity(all.at(0)).2[1] - 85.24608).abs() < 1e-6);
}

#[test]
fn a_grounded_drop_straddling_two_blocks_uses_the_higher_x_contact() {
    let mut replay = Replay::new();
    for (left, right, x) in [
        ("cobweb", "powder_snow", 9.07646),
        ("powder_snow", "cobweb", 9.05735),
    ] {
        replay.step("plot");
        replay.step(&format!("cmd setblock 8 80 8 {left} strict"));
        replay.step(&format!("cmd setblock 9 80 8 {right} strict"));
        replay.step("cmd summon item 9.0 80 8.5 {Item:{id:diamond,count:1},Motion:[0.05d,0d,0d]}");
        replay.game.tick();
        replay.game.tick();
        let all = &replay.game.entities;
        assert!((all.item(all.at(0)).pos[0] - x).abs() < 1e-6, "{right}");
    }
}

/// Return both movement and velocity in the order the viewer received them.
fn updates(client: &mut Client, id: i32) -> Vec<i32> {
    std::iter::from_fn(|| client.packets.try_recv().ok())
        .filter_map(|packet| {
            let mut r = Reader::new(&packet);
            let kind = r.varint().unwrap();
            (matches!(
                kind,
                clientbound::SET_ENTITY_MOTION
                    | clientbound::MOVE_ENTITY_POS
                    | clientbound::MOVE_ENTITY_POS_ROT
                    | clientbound::MOVE_ENTITY_ROT
                    | clientbound::ENTITY_POSITION_SYNC
                    | clientbound::TELEPORT_ENTITY
            ) && r.varint().unwrap() == id)
                .then_some(kind)
        })
        .collect()
}

#[test]
fn flight_updates_start_at_insertion_and_keep_their_phase_through_powder() {
    use clientbound::{
        ENTITY_POSITION_SYNC as SYNC, MOVE_ENTITY_POS_ROT as BOTH, SET_ENTITY_MOTION as SPEED,
    };
    let mut replay = Replay::new();
    for delay in [0, 7, 19] {
        replay.step("plot");
        for _ in 0..delay {
            replay.game.tick();
        }
        replay.step("cmd summon arrow 8.5 150 8.5");
        let id = replay.entity("last");
        for tick in 1..=21 {
            replay.game.tick();
            let expected: &[i32] = match tick {
                1 => &[SPEED, BOTH],
                21 => &[SPEED, SYNC],
                _ => &[],
            };
            for client in &mut replay.clients {
                assert_eq!(updates(client, id), expected, "delay {delay} tick {tick}");
            }
        }
    }
    replay.step("plot");
    replay.step("cmd setblock 8 85 8 powder_snow");
    replay.step("cmd summon snowball 8.5 86 8.5");
    let id = replay.entity("last");
    for tick in 1..=11 {
        replay.game.tick();
        let expected: &[i32] = if tick == 10 { &[] } else { &[SPEED, BOTH] };
        assert_eq!(updates(&mut replay.clients[0], id), expected, "tick {tick}");
    }
}

#[test]
fn a_new_viewer_gets_the_base_of_the_next_relative_move() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.game.players[1].position[0] = 200.;
    replay.step("cmd summon snowball 8.5 110 8.5");
    let id = replay.entity("last");
    replay.game.tick();
    let slot = replay.game.entities.by_id(id).unwrap();
    let first = replay.game.entities.identity(slot).2;
    for _ in 2..=6 {
        replay.game.tick();
    }
    replay.game.players[1].position[0] = 8.5;
    replay.game.tick();
    let mut paired = false;
    while let Ok(body) = replay.clients[1].packets.try_recv() {
        let mut r = Reader::new(&body);
        if r.varint().unwrap() == clientbound::ADD_ENTITY && r.varint().unwrap() == id {
            r.uuid().unwrap();
            r.varint().unwrap();
            assert_eq!(std::array::from_fn(|_| r.f64().unwrap()), first);
            paired = true;
        }
    }
    assert!(paired);
    updates(&mut replay.clients[0], id);
    for tick in 8..=11 {
        replay.game.tick();
        let expected: &[i32] = if tick == 11 {
            &[
                clientbound::SET_ENTITY_MOTION,
                clientbound::MOVE_ENTITY_POS_ROT,
            ]
        } else {
            &[]
        };
        for client in &mut replay.clients {
            assert_eq!(updates(client, id), expected);
        }
    }
}

#[test]
fn stationary_bodies_refresh_position_without_repeating_launch_speed() {
    use clientbound::{MOVE_ENTITY_POS as POS, MOVE_ENTITY_POS_ROT as BOTH};
    let mut replay = Replay::new();
    for (kind, ticks, packet) in [
        ("snowball", &[1, 61][..], POS),
        ("arrow", &[1, 21, 41, 61], BOTH),
        ("end_crystal", &[1], POS),
        ("area_effect_cloud", &[1], POS),
    ] {
        replay.step("plot");
        let speed = if matches!(kind, "end_crystal" | "area_effect_cloud") {
            0.1
        } else {
            0.
        };
        replay.step(&format!(
            "cmd summon {kind} 8.5 110 8.5 {{NoGravity:1b,Motion:[{speed}d,0d,0d]}}"
        ));
        let id = replay.entity("last");
        for tick in 1..=61 {
            replay.game.tick();
            let expected = ticks.contains(&tick).then_some(packet);
            assert_eq!(
                updates(&mut replay.clients[0], id),
                expected.as_slice(),
                "{kind} tick {tick}"
            );
        }
    }
}

#[test]
fn powder_keeps_sending_positions_after_the_vehicle_stops_accelerating() {
    use clientbound::{MOVE_ENTITY_POS as POS, SET_ENTITY_MOTION as SPEED};
    let mut replay = Replay::new();
    for kind in ["minecart", "oak_boat", "item", "experience_orb"] {
        replay.step("plot");
        replay.step("cmd setblock 8 85 8 powder_snow");
        replay.step(&format!(
            "cmd summon {kind} 8.5 85.5 8.5 {{Item:{{id:diamond,count:1}},Motion:[0d,0d,0d]}}"
        ));
        let all = &mut replay.game.entities;
        let slot = all.at(0);
        let id = all.identity(slot).0;
        *all.velocity_mut(slot).unwrap() = [0.1, 0., 0.];
        for tick in 1..=5 {
            replay.game.tick();
            let expected: &[i32] = if tick <= 2 { &[SPEED, POS] } else { &[POS] };
            assert_eq!(
                updates(&mut replay.clients[0], id),
                expected,
                "{kind} tick {tick}"
            );
        }
    }
}

#[test]
fn a_rocket_leaves_both_viewers_after_its_last_section_change() {
    let mut replay = Replay::new();
    replay.step("plot");
    let game = &mut replay.game;
    game.shared.config.simulation_distance.set(2);
    game.world.forced.set(ChunkPos { x: 2, z: 0 }, true);
    for x in 2..=3 {
        let pos = ChunkPos { x, z: 0 };
        entity_chunks::tests::load(game, pos);
        for player in &mut game.players {
            player.chunks.sent.insert(pos);
        }
    }
    replay.step("cmd summon firework_rocket 6.5 80 8.5 {LifeTime:200,Motion:[0.3d,-0.2d,0d]}");
    let id = replay.entity("last");
    for tick in 1..=25 {
        replay.game.tick();
        for (player, client) in replay.game.players.iter().zip(&mut replay.clients) {
            let packets = updates(client, id);
            if tick == 21 {
                assert_eq!(
                    packets,
                    [
                        clientbound::SET_ENTITY_MOTION,
                        clientbound::ENTITY_POSITION_SYNC
                    ]
                );
            }
            assert_eq!(player.tracking.contains(&id), tick < 23, "tick {tick}");
        }
    }
    let entities = &replay.game.entities;
    let slot = entities.by_id(id).unwrap();
    assert!((entities.identity(slot).2[0] - 53.982915).abs() < 1e-6);
}

#[test]
fn a_rocket_against_a_wall_reports_each_push_without_gaining_horizontal_speed() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd fill 10 80 8 10 89 8 stone");
    replay.step("cmd summon firework_rocket 9.1 83 8.5 {LifeTime:200,Motion:[1d,0d,0d]}");
    let id = replay.entity("last");
    for tick in 1..=4 {
        replay.game.tick();
        let slot = replay.game.entities.by_id(id).unwrap();
        assert_eq!(
            replay.game.entities.velocity(slot),
            [1.15, 0.04 * f64::from(tick), 0.]
        );
        assert_eq!(
            updates(&mut replay.clients[0], id),
            [
                clientbound::SET_ENTITY_MOTION,
                clientbound::MOVE_ENTITY_POS_ROT
            ]
        );
    }
}

#[test]
fn shot_types_keep_their_own_movement_and_velocity_intervals() {
    use clientbound::{
        MOVE_ENTITY_POS as POS, MOVE_ENTITY_POS_ROT as BOTH, SET_ENTITY_MOTION as SPEED,
    };
    let mut replay = Replay::new();
    for (kind, moves, speeds, movement) in [
        ("llama_spit", &[1, 11][..], &[1][..], BOTH),
        ("eye_of_ender", &[1, 5, 9], &[1], POS),
        ("fireball", &[1, 2, 11], &[1, 2, 11], BOTH),
        ("shulker_bullet", &[1, 4, 7, 10], &[1, 4, 7, 10], BOTH),
    ] {
        replay.step("plot");
        replay.step(&format!("cmd summon {kind} 8.5 150 8.5"));
        let id = replay.entity("last");
        let all = &mut replay.game.entities;
        let slot = all.by_id(id).unwrap();
        let velocity = if slot.pool() == EYES {
            &mut all.eye_mut(slot).velocity
        } else {
            all.velocity_mut(slot).unwrap()
        };
        *velocity = [0.05, 0., 0.];
        for tick in 1..=11 {
            replay.game.tick();
            let expected = speeds
                .contains(&tick)
                .then_some(SPEED)
                .into_iter()
                .chain(moves.contains(&tick).then_some(movement));
            assert_eq!(
                updates(&mut replay.clients[0], id),
                expected.collect::<Vec<_>>(),
                "{kind} tick {tick}"
            );
        }
    }
}

#[test]
fn punching_mid_flight_updates_both_the_existing_and_next_viewer() {
    let mut replay = Replay::new();
    for kind in ["fireball", "wind_charge"] {
        replay.step("plot");
        replay.game.players[1].position[0] = 200.;
        replay.step(&format!(
            "cmd summon {kind} 8.5 81.5 7.5 {{acceleration_power:0d,Motion:[0.05d,0d,0d]}}"
        ));
        let id = replay.entity("last");
        for _ in 0..6 {
            replay.game.tick();
        }
        updates(&mut replay.clients[0], id);
        assert!(replay.game.deflect_fireball(0, id));
        assert!(updates(&mut replay.clients[0], id).is_empty());
        replay.game.tick();
        assert_eq!(
            updates(&mut replay.clients[0], id),
            [
                clientbound::SET_ENTITY_MOTION,
                clientbound::MOVE_ENTITY_POS_ROT
            ]
        );
        let slot = replay.game.entities.by_id(id).unwrap();
        let ball = replay.game.entities.fireball(slot);
        let (pos, velocity, rotation) =
            (ball.pos, ball.velocity, ball.rotation.map(play::pack_angle));
        replay.game.players[1].position[0] = 8.5;
        replay.game.tick();
        let mut paired = false;
        while let Ok(body) = replay.clients[1].packets.try_recv() {
            let mut r = Reader::new(&body);
            if r.varint().unwrap() == clientbound::ADD_ENTITY && r.varint().unwrap() == id {
                r.uuid().unwrap();
                r.varint().unwrap();
                assert_eq!(std::array::from_fn(|_| r.f64().unwrap()), pos);
                let speed = r.packed_vector().unwrap();
                assert!((0..3).all(|i| (velocity[i] - speed[i]).abs() < 0.0001));
                assert_eq!(
                    [r.u8().unwrap(), r.u8().unwrap()],
                    [rotation[1], rotation[0]]
                );
                paired = true;
            }
        }
        assert!(paired);
    }
}

#[test]
fn frozen_stands_do_not_repeat_the_first_move_and_fire_needs_physics() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd summon armor_stand 8.5 95 8.5");
    let stand = replay.entity("last");
    replay.game.tick();
    updates(&mut replay.clients[0], stand);
    replay.game.set_frozen(true);
    replay.step("cmd summon fireball 10 95 8");
    let ball = replay.entity("last");
    let slot = replay.game.entities.by_id(ball).unwrap();
    for _ in 0..6 {
        replay.game.tick();
        assert!(updates(&mut replay.clients[0], stand).is_empty());
        assert!(!replay.game.entities.tracking(slot).burning);
    }
    replay.game.set_frozen(false);
    replay.game.tick();
    assert!(!replay.game.entities.tracking(slot).burning);
    replay.game.tick();
    assert!(replay.game.entities.tracking(slot).burning);
}

#[test]
fn a_hook_leaving_powder_for_a_stand_waits_for_its_next_regular_move() {
    let mut replay = Replay::new();
    replay.step("plot");
    replay.step("cmd item replace entity Alice weapon.mainhand with fishing_rod");
    replay.step("cmd setblock 8 81 7 powder_snow");
    replay.step("cmd summon armor_stand 8.5 80 8.4");
    let stand = replay.entity("last");
    replay.packet(
        0,
        play::Serverbound::UseItem(UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.,
            pitch: 0.,
        }),
    );
    let id = replay.game.players[0].bobber.unwrap().get();
    let slot = replay.game.entities.by_id(id).unwrap();
    replay.game.entities.bobber_mut(slot).velocity = [0., 0., 0.9];
    for _ in 0..3 {
        replay.game.tick();
    }
    assert_eq!(replay.game.entities.bobber(slot).target(), Some(stand));
    updates(&mut replay.clients[0], id);
    for tick in 4..=6 {
        replay.game.tick();
        let expected = (tick == 6).then_some(clientbound::MOVE_ENTITY_POS);
        assert_eq!(
            updates(&mut replay.clients[0], id),
            expected.as_slice(),
            "tick {tick}"
        );
    }
}

#[test]
fn late_fireball_flags_follow_water_and_preserve_glow() {
    let mut replay = Replay::new();
    for (extra, flags) in [
        ("", 0),
        ("Glowing:1b", 64),
        ("Glowing:1b,HasVisualFire:1b", 65),
    ] {
        replay.step("plot");
        replay.game.players[1].position[0] = 200.;
        replay.step("cmd fill 7 84 7 9 86 9 water strict");
        replay.step(&format!("cmd summon fireball 8.5 85 8.5 {{{extra}}}"));
        let id = replay.entity("last");
        for _ in 0..3 {
            replay.game.tick();
        }
        replay.game.players[1].position[0] = 8.5;
        replay.game.tick();
        let mut seen = None;
        while let Ok(body) = replay.clients[1].packets.try_recv() {
            let mut r = Reader::new(&body);
            if r.varint().unwrap() == clientbound::SET_ENTITY_DATA && r.varint().unwrap() == id {
                let first = r.u8().unwrap();
                if first == play::ENTITY_SHARED_FLAGS {
                    assert_eq!(r.varint().unwrap(), 0);
                    seen = Some(r.u8().unwrap());
                } else {
                    seen.get_or_insert(0);
                }
            }
        }
        assert_eq!(seen, Some(flags), "{extra}");
    }
}

#[test]
fn a_waiting_shot_stays_put_when_the_last_player_leaves() {
    let mut replay = Replay::new();
    let game = &mut replay.game;
    let edge = ChunkPos { x: 3, z: 0 };
    game.shared.config.simulation_distance.set(2);
    entity_chunks::tests::load(game, edge);
    let slot = game
        .summon_command("minecraft:arrow", [51.5, 100., 8.5], None)
        .unwrap();
    game.entities.set_velocity(slot, 0, 1.);
    game.tick_entities();
    game.remove_player(1, false);
    game.remove_player(0, false);
    for _ in 0..10 {
        game.tick_entities();
    }
    assert_eq!(game.entities.arrow(slot).pos[0], 51.5);
    game.world.forced.set(edge, true);
    game.tick_entities();
    assert_eq!(game.entities.arrow(slot).pos[0], 52.5);
}

#[test]
fn a_waiting_bullet_neither_turns_nor_ticks_its_portal_cooldown() {
    let mut replay = Replay::new();
    let game = &mut replay.game;
    game.shared.config.simulation_distance.set(2);
    entity_chunks::tests::load(game, ChunkPos { x: 3, z: 0 });
    let slot = game
        .summon_command(
            "minecraft:shulker_bullet",
            [50.5, 100., 8.5],
            Some(Compound::new().with("PortalCooldown", 40)),
        )
        .unwrap();
    for _ in 0..6 {
        game.tick_entities();
    }
    let shot = game.entities.fireball(slot);
    assert_eq!(shot.portal_cooldown, 40);
    assert_eq!(shot.rotation, [0.; 2]);
}

#[test]
fn a_paused_snowball_sends_edits_without_flying() {
    let mut replay = Replay::new();
    replay.game.shared.config.simulation_distance.set(2);
    for x in 2..=3 {
        let pos = ChunkPos { x, z: 0 };
        entity_chunks::tests::load(&mut replay.game, pos);
        for player in &mut replay.game.players {
            player.chunks.sent.insert(pos);
            player.view.radius = 6;
        }
    }
    replay.step("cmd summon snowball 44.5 100 8.5 {Motion:[7d,0d,0d]}");
    let id = replay.entity("last");
    for _ in 0..5 {
        replay.game.tick();
    }
    let client = &mut replay.clients[0];
    assert!(updates(client, id).contains(&clientbound::SET_ENTITY_MOTION));
    console(
        &mut replay.game,
        "data merge entity @e[type=snowball,limit=1] {Motion:[1d,0d,0d]}",
    );
    replay.game.tick();
    assert_eq!(updates(client, id), [clientbound::SET_ENTITY_MOTION]);
    console(
        &mut replay.game,
        "data merge entity @e[type=snowball,limit=1] {Pos:[52d,100d,8d]}",
    );
    replay.game.tick();
    assert_eq!(updates(client, id), [clientbound::MOVE_ENTITY_POS]);
    console(&mut replay.game, "tp @e[type=snowball] 53 101 8");
    assert_eq!(updates(client, id), [clientbound::TELEPORT_ENTITY]);
    replay.game.tick();
    assert!(updates(client, id).is_empty());
}

#[test]
fn an_arrow_leaves_range_at_the_section_entry_seen_by_each_viewer() {
    for (start, speed, viewer, removal) in [(54.5, 2., 0.5, 15), (8.5, 3., 2.5, 29)] {
        let mut replay = Replay::new();
        replay.step("plot");
        for x in 0..=6 {
            let pos = ChunkPos { x, z: 0 };
            entity_chunks::tests::load(&mut replay.game, pos);
            replay.game.world.forced.set(pos, true);
            for player in &mut replay.game.players {
                player.chunks.pending.clear();
                player.view.radius = 8;
                player.chunks.sent.insert(pos);
            }
        }
        replay.game.players[0].position = [viewer, 80., 8.5];
        replay.game.players[1].position = [8.5, 80., 8.5];
        replay.step(&format!(
            "cmd summon arrow {start} 100 8.5 {{NoGravity:1b,Motion:[{speed}d,0d,0d]}}"
        ));
        let id = replay.entity("last");
        for tick in 1..=removal {
            replay.game.tick();
            for player in &replay.game.players {
                assert_eq!(
                    player.tracking.contains(&id),
                    tick < removal,
                    "speed {speed}, tick {tick}, viewer {:?}",
                    player.position
                );
            }
        }
    }
}
