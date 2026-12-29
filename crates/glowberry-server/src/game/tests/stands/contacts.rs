use super::*;
use glowberry_protocol::packets::block::UseItem;

fn vector(s: &str) -> [f64; 3] {
    let mut parts = s.split(',');
    std::array::from_fn(|_| parts.next().unwrap().parse().unwrap())
}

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
    let mut failed = false;
    let lines: Vec<_> = trace.lines().collect();
    for step in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let action = &step[0][2..];
        if action == "affected" {
            continue;
        }
        if action == "Alice air" {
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
            failed = false;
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
                for (i, v) in speed.split_whitespace().enumerate() {
                    replay
                        .game
                        .entities
                        .set_velocity(slot, i, v.parse().unwrap());
                }
            }
        } else if action.starts_with("travel ") {
            let game = &mut replay.game;
            game.sync_entities();
            for tick in step[1..].split_inclusive(|line| line.starts_with("end ")) {
                let Some(number) = tick.last().and_then(|line| line.strip_prefix("end ")) else {
                    continue;
                };
                ticks += 1;
                game.tick();
                for client in &mut replay.clients {
                    while client.packets.try_recv().is_ok() {}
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
                    let speed = game.entities.velocity(slot);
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
    assert_eq!(faults, 0, "{ticks} ticks");
}
