//! Compare direct replies separately from each tick of tracking.
use super::*;

#[derive(Default)]
pub(super) struct Trace {
    names: BTreeMap<i32, String>,
    packets: Vec<String>,
}

impl Trace {
    pub(super) fn observe(&mut self, who: &str, packet: &[u8]) {
        let mut r = Reader::new(packet);
        match r.varint().unwrap() {
            clientbound::PLAYER_POSITION => self.packets.push(format!("{who} correction")),
            clientbound::SET_PASSENGERS => {
                let vehicle = &self.names[&r.varint().unwrap()];
                let list = (0..r.varint().unwrap())
                    .map(|_| self.names[&r.varint().unwrap()].as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.packets
                    .push(format!("{who} riders {vehicle} [{list}]"));
            }
            kind @ (clientbound::SET_ENTITY_MOTION
            | clientbound::MOVE_ENTITY_POS
            | clientbound::MOVE_ENTITY_POS_ROT
            | clientbound::MOVE_ENTITY_ROT
            | clientbound::ENTITY_POSITION_SYNC) => {
                if let Some(name) = self
                    .names
                    .get(&r.varint().unwrap())
                    .filter(|n| n.starts_with('e'))
                {
                    let action = match kind {
                        clientbound::SET_ENTITY_MOTION => "motion",
                        clientbound::ENTITY_POSITION_SYNC => "sync",
                        _ => "move",
                    };
                    self.packets.push(format!("{who} {action} {name}"));
                }
            }
            clientbound::REMOVE_ENTITIES => {
                for _ in 0..r.varint().unwrap() {
                    if let Some(name) = self.names.get(&r.varint().unwrap()) {
                        self.packets.push(format!("{who} remove {name}"));
                    }
                }
            }
            _ => {}
        }
    }
}

fn setup() -> Replay {
    let mut replay = Replay::new();
    replay.join("Charlie");
    replay
}

fn plot(replay: &mut Replay) {
    replay.boarding = None;
    replay.step("plot");
    let mut trace = Trace::default();
    for player in &replay.game.players {
        trace
            .names
            .insert(player.entity_id, player.name.to_string());
    }
    replay.boarding = Some(trace);
}

fn step(replay: &mut Replay, line: &str) -> Vec<String> {
    match line {
        "freeze true" => replay.step("cmd tick freeze"),
        "freeze false" => replay.step("cmd tick unfreeze"),
        // Stand plots handle teleports by moving armour stands directly.
        line if line.starts_with("cmd tp ") => {
            console(&mut replay.game, &line[4..]);
            replay.listen();
        }
        "view 2" => {
            entity_chunks::tests::load(&mut replay.game, ChunkPos { x: 3, z: 0 });
            for player in &mut replay.game.players {
                player.view.radius = 2;
            }
        }
        _ => replay.step(line),
    }
    if line.starts_with("cmd summon ") {
        let id = replay.entity("last");
        let trace = replay.boarding.as_mut().unwrap();
        trace.names.insert(
            id,
            format!("e{}", trace.names.len() + 1 - replay.clients.len()),
        );
    }
    std::mem::take(&mut replay.boarding.as_mut().unwrap().packets)
}

#[test]
fn a_click_gets_a_private_reply_then_tracking_sends_the_final_list() {
    let mut replay = setup();
    plot(&mut replay);
    step(&mut replay, "cmd summon minecart 8.5 80 7.5");
    step(&mut replay, "tick 1");
    assert_eq!(
        step(&mut replay, "Alice tap last 0 0.2 0"),
        ["Alice 0 correction", "Alice 0 riders e1 [Alice]"]
    );
    assert_eq!(
        step(&mut replay, "tick 1"),
        [
            "Alice 1 riders e1 [Alice]",
            "Bob 1 riders e1 [Alice]",
            "Charlie 1 riders e1 [Alice]"
        ]
    );
    assert_eq!(
        step(&mut replay, "cmd ride Alice dismount"),
        ["Alice 0 riders e1 []", "Alice 0 correction"]
    );
    assert_eq!(
        step(
            &mut replay,
            "cmd ride Alice mount @e[type=minecart,limit=1]"
        ),
        ["Alice 0 correction", "Alice 0 riders e1 [Alice]"]
    );
    assert!(step(&mut replay, "tick 1").is_empty());
    replay.game.shutdown();
}

#[test]
fn sneaking_leaves_on_the_passenger_turn_but_removal_replies_at_once() {
    let mut replay = setup();
    plot(&mut replay);
    step(
        &mut replay,
        "cmd fill 5 80 8 12 80 8 rail[shape=east_west] strict",
    );
    step(&mut replay, "cmd summon minecart 8.5 80 8.5");
    step(&mut replay, "tick 1");
    step(&mut replay, "Alice tap last 0 0.2 0");
    step(&mut replay, "tick 2");
    assert!(step(&mut replay, "Alice input sneak").is_empty());
    assert_eq!(
        step(&mut replay, "tick 1"),
        [
            "Alice 1 riders e1 []",
            "Alice 1 correction",
            "Alice 1 riders e1 []",
            "Bob 1 riders e1 []",
            "Charlie 1 riders e1 []",
        ]
    );
    step(&mut replay, "Alice input release");
    step(
        &mut replay,
        "cmd ride Alice mount @e[type=minecart,limit=1]",
    );
    step(&mut replay, "tick 1");
    assert_eq!(
        step(&mut replay, "cmd kill @e[type=minecart]"),
        [
            "Alice 0 riders e1 []",
            "Alice 0 correction",
            "Alice 0 remove e1",
            "Bob 0 remove e1",
            "Charlie 0 remove e1",
        ]
    );
    replay.game.shutdown();
}

#[test]
fn a_rider_faces_the_horse_then_can_turn_it() {
    let mut replay = setup();
    plot(&mut replay);
    step(&mut replay, "Alice at 8.5 80 6 -70 20");
    step(
        &mut replay,
        r#"cmd summon horse 8.5 80 8.5 {NoAI:1b,Tame:1b,Rotation:[45f,12f],equipment:{saddle:{id:"minecraft:saddle"}}}"#,
    );
    step(&mut replay, "tick 1");
    step(&mut replay, "cmd ride Alice mount @e[type=horse,limit=1]");
    let slot = replay.game.entities.by_id(replay.entity("last")).unwrap();
    for (action, expected) in [
        ("tick 1", [45., 6.]),
        ("Alice at 8.5 81 8.5 100 30", [100., 15.]),
    ] {
        step(&mut replay, action);
        step(&mut replay, "tick 1");
        let mob = replay.game.entities.mob(slot);
        assert_eq!([mob.yaw, mob.pitch], expected);
    }
    replay.game.shutdown();
}

#[test]
fn a_camel_does_not_turn_to_watch_its_rider_leave() {
    let mut replay = setup();
    plot(&mut replay);
    step(
        &mut replay,
        r#"cmd summon camel 8.5 80 8.5 {NoGravity:1b,Rotation:[45f,0f],Motion:[0.16d,0d,0d],equipment:{saddle:{id:"minecraft:saddle"}}}"#,
    );
    step(&mut replay, "tick 1");
    step(&mut replay, "cmd ride Alice mount @e[type=camel,limit=1]");
    step(&mut replay, "tick 2");
    step(&mut replay, "cmd ride Alice dismount");
    let packets = step(&mut replay, "tick 1");
    for viewer in ["Alice", "Bob"] {
        assert!(packets.contains(&format!("{viewer} 1 motion e1")));
        assert!(!packets.contains(&format!("{viewer} 1 move e1")));
    }
    replay.game.shutdown();
}

#[test]
fn tracking_sees_the_mount_push_before_the_player_push() {
    let mut replay = setup();
    plot(&mut replay);
    step(&mut replay, "Alice at 8 80 8.5");
    step(&mut replay, "cmd summon horse 8.5 80 8.5 {NoAI:1b}");
    let slot = replay.game.entities.by_id(replay.entity("last")).unwrap();
    step(&mut replay, "tick 1");
    let mob = replay.game.entities.mob(slot);
    let push = 0.5 * (f64::from(0.05_f32) / 0.5_f64.sqrt());
    assert_eq!(mob.sync.velocity[0], push);
    assert_eq!(mob.vel[0], push * 2.);
    replay.game.shutdown();
}

#[test]
fn food_interrupts_an_idle_glance() {
    let mut replay = setup();
    replay.game.rng = crate::rng::Rng::seeded(42);
    for kind in ["horse", "donkey", "mule", "zombie_horse", "skeleton_horse"] {
        plot(&mut replay);
        step(
            &mut replay,
            &format!("cmd summon {kind} 8.5 80 8.5 {{Tame:1b}}"),
        );
        let slot = replay.game.entities.by_id(replay.entity("last")).unwrap();
        step(&mut replay, "tick 1");
        assert_eq!(replay.game.entities.mob(slot).pitch, 0., "{kind}");
        if kind == "horse" {
            crate::entity::mob::vanilla::feud::set_glance(replay.game.entities.mob_mut(slot), 20);
            step(
                &mut replay,
                "cmd item replace entity Alice weapon.mainhand with golden_carrot",
            );
            step(&mut replay, "tick 2");
            assert!(replay.game.entities.mob(slot).pitch < 0.);
            step(&mut replay, "cmd clear Alice");
            step(&mut replay, "tick 2");
            assert_eq!(replay.game.entities.mob(slot).pitch, 0.);
        }
    }
    replay.game.shutdown();
}

#[test]
fn a_pushed_cart_sends_motion_after_its_next_move() {
    let mut replay = setup();
    plot(&mut replay);
    step(&mut replay, "Alice at 4 80 8.5");
    step(&mut replay, "cmd summon minecart 8.5 80 8.5");
    step(&mut replay, "tick 4");
    step(&mut replay, "Alice at 8 80 8.5");
    let contact = step(&mut replay, "tick 1");
    let moved = step(&mut replay, "tick 1");
    for viewer in ["Alice", "Bob"] {
        let motion = format!("{viewer} 1 motion e1");
        assert!(!contact.contains(&motion), "{contact:?}");
        assert!(moved.contains(&motion), "{moved:?}");
    }
    replay.game.shutdown();
}

#[test]
fn boarding_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BOARDING_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let mut replay = setup();
    // A horse can glance at a bystander on the very tick its rider leaves.
    // Use the same random streams as the staged mob plots.
    replay.game.rng = crate::rng::Rng::seeded(42);
    replay.game.world.rng = crate::rng::Rng::seeded(43);
    let mut faults = Vec::new();
    let mut plots = 0;
    let mut scene = "";
    let lines: Vec<_> = text.lines().collect();
    for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let line = &block[0][2..];
        if let Some(name) = line.strip_prefix("plot ") {
            plot(&mut replay);
            plots += 1;
            scene = name;
            continue;
        }
        if scene.is_empty() {
            continue;
        }
        let mut actual = step(&mut replay, line);
        let trace = replay.boarding.as_ref().unwrap();
        let mut expected = Vec::new();
        let mut changes = Vec::new();
        for row in &block[1..] {
            let fields: Vec<_> = row.split_whitespace().collect();
            match fields[..] {
                [_, tick, "riders", id, ..] => {
                    changes.push((tick, id));
                    expected.push(row.to_string());
                }
                // Vanilla's mobs may glance at a bystander on any tick. Only
                // these two turn with their riders.
                [_, _, "move", .., "false", "true", "false"]
                    if !scene.starts_with("nautilus") && !scene.starts_with("happy_ghast") => {}
                [who, tick, action @ ("sync" | "motion" | "move"), id, ..]
                    if id.starts_with('e') =>
                {
                    expected.push(format!("{who} {tick} {action} {id}"));
                }
                [who, tick, "correction", ..] => expected.push(format!("{who} {tick} correction")),
                [_, _, "remove", id] if trace.names.values().any(|n| n == id) => {
                    expected.push(row.to_string())
                }
                _ => {}
            }
        }
        // Compare vehicle movement on the ticks its seats change. Other
        // movement belongs to the individual travel probes.
        for packets in [&mut actual, &mut expected] {
            packets.retain(|packet| {
                let fields: Vec<_> = packet.split_whitespace().collect();
                match fields[..] {
                    [_, tick, "motion" | "move" | "sync", id] => changes.contains(&(tick, id)),
                    _ => true,
                }
            });
        }
        // Changing only entity IDs reverses the tracking order of two mounts.
        // Direct replies during a transfer have a fixed order.
        if line.starts_with("tick ") {
            for packets in [&mut expected, &mut actual] {
                for group in packets.chunk_by_mut(|a, b| {
                    a.split_whitespace()
                        .take(3)
                        .eq(b.split_whitespace().take(3))
                }) {
                    if group[0].split_whitespace().nth(2) == Some("riders") {
                        group.sort();
                    }
                }
            }
        }
        if expected != actual {
            faults.push(format!("{scene}: {line}: {actual:?} expected {expected:?}"));
        }
    }
    replay.game.shutdown();
    assert_eq!(plots, 81);
    assert!(
        faults.is_empty(),
        "{} differences\n{}",
        faults.len(),
        faults.join("\n")
    );
}

#[test]
fn sneak_is_sampled_once_even_when_the_mount_cannot_tick() {
    let mut replay = setup();
    for mode in ["normal", "frozen", "waiting"] {
        plot(&mut replay);
        step(&mut replay, "cmd summon minecart 8.5 80 8.5");
        step(&mut replay, "tick 1");
        step(
            &mut replay,
            "cmd ride Alice mount @e[type=minecart,limit=1]",
        );
        step(&mut replay, "tick 1");
        let id = replay.entity("last");
        step(&mut replay, "Alice input sneak");
        step(&mut replay, "Alice input release");
        step(&mut replay, "tick 1");
        assert_eq!(replay.game.players[0].controls.vehicle, id);
        if mode == "frozen" {
            step(&mut replay, "cmd tick freeze");
        }
        step(&mut replay, "Alice input sneak");
        if mode == "waiting" {
            replay.game.world.forced.set(ChunkPos { x: 1, z: 0 }, true);
            let area = replay.game.player_area();
            replay.game.world.forced.refresh_players(area, [], &[]);
            assert!(
                replay
                    .game
                    .world
                    .forced
                    .entities_wait(ChunkPos { x: 0, z: 0 })
            );
            replay.game.tick_dimension();
        } else {
            step(&mut replay, "tick 1");
        }
        assert_eq!(replay.game.players[0].controls.vehicle, 0, "{mode}");
        step(&mut replay, "Alice input release");
        if mode == "frozen" {
            step(&mut replay, "cmd tick unfreeze");
        }
    }
    replay.game.shutdown();
}

#[test]
fn pickup_replaces_the_driver_in_one_update() {
    let mut replay = setup();
    for (kind, x) in [("oak_boat", 8.5), ("minecart", 9.5)] {
        plot(&mut replay);
        let cart = kind == "minecart";
        if cart {
            step(
                &mut replay,
                "cmd fill 5 80 8 12 80 8 rail[shape=east_west] strict",
            );
        }
        let motion = if cart { "{Motion:[0.3d,0d,0d]}" } else { "{}" };
        step(
            &mut replay,
            &format!("cmd summon {kind} 8.5 80 8.5 {motion}"),
        );
        step(&mut replay, "tick 1");
        step(
            &mut replay,
            &format!("cmd ride Alice mount @e[type={kind},limit=1]"),
        );
        step(&mut replay, "tick 1");
        step(
            &mut replay,
            &format!("cmd summon pig {x} 80 8.5 {{NoAI:1b}}"),
        );
        assert_eq!(
            step(&mut replay, "cmd ride Alice dismount"),
            ["Alice 0 riders e1 []", "Alice 0 correction"]
        );
        let packets = step(&mut replay, "tick 1");
        let seats: Vec<_> = packets.iter().filter(|p| p.contains(" riders ")).collect();
        assert_eq!(
            seats,
            [
                "Alice 1 riders e1 [e2]",
                "Bob 1 riders e1 [e2]",
                "Charlie 1 riders e1 [e2]"
            ],
            "{kind}"
        );
    }
    replay.game.shutdown();
}

#[test]
fn pairing_precedes_tracking_and_a_departing_viewer_gets_no_list() {
    let mut replay = setup();
    plot(&mut replay);
    step(&mut replay, "cmd summon oak_boat 8.5 80 8.5");
    step(&mut replay, "tick 1");
    step(&mut replay, "cmd summon pig 8.5 80 8.5 {NoAI:1b}");
    let pig = replay.entity("last");
    replay.game.players[1].tracking.remove(&pig);
    step(
        &mut replay,
        "cmd ride @e[type=pig,limit=1] mount @e[type=oak_boat,limit=1]",
    );
    step(&mut replay, "Charlie at 600 80 8");
    let packets = step(&mut replay, "tick 1");
    let seats: Vec<_> = packets
        .iter()
        .filter(|p| p.contains(" riders ") && !p.starts_with("Alice"))
        .collect();
    assert_eq!(
        seats,
        ["Bob 1 riders e1 [e2]", "Bob 1 riders e1 [e2]"],
        "{packets:?}"
    );
    assert!(packets.contains(&"Charlie 1 remove e1".to_string()));
    replay.game.shutdown();
}

#[test]
fn moving_cart_reports_seats_before_velocity_and_position() {
    let mut replay = setup();
    plot(&mut replay);
    step(
        &mut replay,
        "cmd fill 5 80 8 12 80 8 rail[shape=east_west] strict",
    );
    step(
        &mut replay,
        "cmd summon minecart 8.5 80 8.5 {Motion:[0.3d,0d,0d]}",
    );
    step(&mut replay, "tick 3");
    step(
        &mut replay,
        "cmd ride Alice mount @e[type=minecart,limit=1]",
    );
    let packets = step(&mut replay, "tick 1");
    for who in ["Alice", "Bob"] {
        let actions: Vec<_> = packets
            .iter()
            .filter(|p| p.starts_with(who))
            .map(|p| p.split_whitespace().nth(2).unwrap())
            .collect();
        assert_eq!(actions, ["riders", "motion", "move"]);
    }
    replay.game.shutdown();
}

#[test]
fn disconnect_updates_the_remaining_seat_on_the_next_tick() {
    let mut replay = setup();
    plot(&mut replay);
    step(&mut replay, "cmd summon oak_boat 8.5 80 8.5");
    step(&mut replay, "tick 1");
    for who in ["Charlie", "Alice"] {
        step(
            &mut replay,
            &format!("cmd ride {who} mount @e[type=oak_boat,limit=1]"),
        );
    }
    step(&mut replay, "tick 1");
    let departure = step(&mut replay, "leave Charlie");
    assert!(
        !departure.iter().any(|p| p.contains(" riders ")),
        "{departure:?}"
    );
    let packets = step(&mut replay, "tick 1");
    let seats: Vec<_> = packets.iter().filter(|p| p.contains(" riders ")).collect();
    assert_eq!(
        seats,
        ["Alice 1 riders e1 [Alice]", "Bob 1 riders e1 [Alice]"]
    );
    replay.game.shutdown();
}

#[test]
fn boarding_edges_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BOARDING_EDGES_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let mut replay = setup();
    let mut plots = 0;
    let lines: Vec<_> = text.lines().collect();
    for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let line = &block[0][2..];
        if line.starts_with("plot ") {
            plot(&mut replay);
            plots += 1;
        } else if plots > 0 {
            let actual = step(&mut replay, line);
            let lists = |line: &&str| line.split_whitespace().nth(2) == Some("riders");
            assert_eq!(
                actual
                    .iter()
                    .map(String::as_str)
                    .filter(lists)
                    .collect::<Vec<_>>(),
                block[1..].iter().copied().filter(lists).collect::<Vec<_>>(),
                "plot {plots}, {line}"
            );
        }
    }
    replay.game.shutdown();
    assert_eq!(plots, 7);
}
