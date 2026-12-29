use super::*;
use crate::entity::{CLOUDS, CRYSTALS, EYES};
use glowberry_protocol::packets::block::UseItem;

#[test]
fn contacts_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_CONTACT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(std::path::Path::new(&dir).join("movement.txt")).unwrap();
    let mut replay = Replay::new();
    let mut plot = "";
    let mut target = None;
    let mut ticks = 0;
    let mut faults = 0;
    let mut messages = 0;
    let mut packet_faults = 0;
    let mut compared = 0;
    let mut audit = std::env::var_os("GLOWBERRY_CONTACT_PACKETS")
        .map(|path| std::fs::File::create(path).unwrap());
    let mut watch = false;
    let mut failed = false;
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
        if action == "edge" {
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
            watch = false;
            failed = false;
            // Uncontained sources must not inherit a scheduled fluid tick
            // from clearing a different column in the previous plot.
            if matches!(
                name.split_whitespace().next(),
                Some("lift" | "through" | "drift" | "hook")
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
                    _ => {}
                }
                for (i, v) in speed.split_whitespace().enumerate() {
                    replay
                        .game
                        .entities
                        .set_velocity(slot, i, v.parse().unwrap());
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
            game.sync_entities();
            for client in &mut replay.clients {
                while client.packets.try_recv().is_ok() {}
            }
            let mut placed = None;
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
                    let prefix = format!("{} {number} motion e1 ", client.name);
                    let want: Vec<_> = tick
                        .iter()
                        .filter_map(|line| line.strip_prefix(&prefix).map(vector))
                        .collect();
                    let mut got = Vec::new();
                    while let Ok(packet) = client.packets.try_recv() {
                        let mut reader = Reader::new(&packet);
                        if reader.varint().unwrap() == clientbound::SET_ENTITY_MOTION
                            && Some(reader.varint().unwrap()) == target
                        {
                            got.push(reader.packed_vector().unwrap());
                        }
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
                    if want.len() != got.len() {
                        packet_faults += 1;
                        if let Some(file) = &mut audit {
                            use std::io::Write;
                            writeln!(file, "{plot} | {prefix}{want:?} got {got:?}").unwrap();
                        }
                    }
                }
                let expected = tick.iter().find_map(|line| {
                    let mut fields = line.strip_prefix("D ")?.split_whitespace();
                    fields.next()?;
                    (fields.next()? == "e1").then_some(fields)
                });
                let live = target
                    .and_then(|id| game.entities.by_id(id))
                    .filter(|&s| !game.entities.removed(s));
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
        } else {
            replay.step(action);
        }
    }
    assert!(ticks > 0);
    assert!(compared > 0);
    eprintln!(
        "{ticks} ticks, {messages} motions, {compared} matched, {packet_faults} viewer ticks with different packet timing"
    );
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
