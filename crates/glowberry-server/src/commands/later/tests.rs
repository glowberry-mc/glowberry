use crate::world::wait::Wait;
use std::path::Path;

use super::*;
use crate::{
    entity::mob::MobRegistry,
    game::entity_chunks::tests::{load, open_game, open_game_on_threads, open_game_with_mobs},
    net::OutboundReceiver,
    world::chunk::ChunkPos,
};

fn join(game: &mut Game, conn: ConnId, name: &str) -> OutboundReceiver {
    let (out, packets) = crate::net::play_channel();
    let uuid = Uuid::from_u128(conn.into());
    game.join(
        crate::game::Joining {
            conn,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid,
            name: name.to_owned(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        Ok(None),
    );
    game.shared.admin.write().unwrap().op(uuid, name.to_owned());
    // Slimes and the world border leave them alone.
    game.players.last_mut().unwrap().game_mode = crate::game::GameMode::Creative;
    packets
}

/// Runs a command as the player on `conn`.
fn run(game: &mut Game, conn: ConnId, command: &str) {
    let player = game.locate(conn).unwrap();
    dispatch(game, Sender::Player(player), command, 4);
    game.enter(Dimension::Overworld);
}

fn console(game: &mut Game, command: &str) {
    dispatch(game, Sender::Console, command, 4);
    game.enter(Dimension::Overworld);
}

fn post(entity_id: Option<i32>) -> voice::Post {
    voice::Post {
        name: Text::plain("@"),
        track: true,
        pos: [0.; 3],
        rot: [0.; 2],
        entity_id,
    }
}

fn finish(game: &mut Game, mut check: impl FnMut(&Game)) {
    let mut wait = Wait::new("a command");
    while !game.later.is_empty() {
        wait.on_world(&game.world);
        game.tick();
        game.enter(Dimension::Overworld);
        check(game);
        // Nobody answers for the players, and a slow machine takes a while.
        for player in &mut game.players {
            player.keep_alive_pending = None;
        }
    }
}

fn chat(packets: &mut OutboundReceiver) -> Vec<String> {
    chain::tests::chat_messages(packets)
}

fn pigs(game: &mut Game, count: usize) {
    load(game, ChunkPos { x: 0, z: 0 });
    for _ in 0..count {
        console(game, "summon pig 8 -60 8 {NoAI:1b,Tags:[spread]}");
    }
}

fn pig(game: &Game) -> [f64; 3] {
    let slot = game.entities.mob_slots().next().unwrap();
    game.entities.mob(slot).pos
}

/// Every region file below `dir`, by its position.
fn regions(dir: &Path, found: &mut Vec<[i32; 2]>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            regions(&path, found);
        } else if path.extension().is_some_and(|kind| kind == "mca") {
            let name = path.file_name().unwrap().to_str().unwrap();
            let mut at = name.split('.').skip(1).map(|n| n.parse().unwrap());
            found.push([at.next().unwrap(), at.next().unwrap()]);
        }
    }
}

#[test]
fn spreads_stay_in_the_world() {
    const HUGE: &str = "100000000000000000000";
    let dir = tempfile::tempdir().unwrap();
    // A village can put a roof or a log above the flat ground at a random destination.
    let mut game = open_game_with_mobs(dir.path(), MobRegistry::vanilla(), false);
    let mut packets = join(&mut game, 1, "Alice");
    game.tick();
    // A mob stays inside, in a chunk that is loaded.
    pigs(&mut game, 1);
    console(
        &mut game,
        "spreadplayers 30000100 0 0 5 false @e[tag=spread]",
    );
    finish(&mut game, |_| {});
    let [x, y, z] = pig(&game);
    assert_eq!([x, y], [29_999_999.5, -60.]);
    assert!(z.abs() <= 6., "{z}");
    for (place, edge) in [
        ("30000100 0 0 5", Some([3.0e7, 0.])),
        ("-30000100 0 0 5", Some([-3.0e7, 0.])),
        ("0 30000100 0 5", Some([0., 3.0e7])),
        ("0 0 0 100000000", None),
    ] {
        chat(&mut packets);
        run(&mut game, 1, &format!("spreadplayers {place} false Alice"));
        finish(&mut game, |_| {});
        let said = chat(&mut packets).concat();
        assert!(said.contains("Spread 1"), "{place}: {said}");
        let [x, y, z] = game.players[0].position;
        assert_eq!(y, -60., "{place}");
        assert!(x.abs() <= 3.0e7 && z.abs() <= 3.0e7, "{place}: {x} {z}");
        if let Some([ex, ez]) = edge {
            assert!((x - ex).abs() <= 6. && (z - ez).abs() <= 6., "{x} {z}");
        }
    }
    chat(&mut packets);
    let before = game.players[0].position;
    for place in [
        format!("{HUGE} 0 0 5"),
        format!("0 -{HUGE} 0 5"),
        format!("0 0 0 {HUGE}"),
        "2147483647 0 0 5".to_owned(),
    ] {
        run(&mut game, 1, &format!("spreadplayers {place} false Alice"));
        finish(&mut game, |_| {});
        assert_eq!(game.players[0].position, before, "{place}");
        let said = chat(&mut packets).concat();
        assert!(said.contains("Could not spread"), "{place}: {said}");
    }
    // Vanilla refuses a range or a distance that doesn't fit a float.
    let endless = "1".repeat(40);
    for place in [format!("0 0 0 {endless}"), format!("0 0 {endless} 5")] {
        run(&mut game, 1, &format!("spreadplayers {place} false Alice"));
        assert!(game.later.is_empty());
        assert_eq!(game.players[0].position, before, "{place}");
        let said = chat(&mut packets).concat();
        assert!(
            said.contains("Float must not be more than"),
            "{place}: {said}"
        );
    }
    // A centre can be infinite, which leaves nowhere to go.
    let endless = "1".repeat(400);
    run(
        &mut game,
        1,
        &format!("spreadplayers {endless} 0 0 5 false Alice"),
    );
    finish(&mut game, |_| {});
    assert_eq!(game.players[0].position, before);
    game.shutdown();
    let mut files = Vec::new();
    regions(dir.path(), &mut files);
    // A player's view from the edge reaches one region past it, as in vanilla.
    let edge = 3.0e7 as i32 / 512 + 1;
    for at in files {
        assert!(at.iter().all(|n| (-edge - 1..=edge).contains(n)), "{at:?}");
    }
}

#[test]
fn forks_and_carts_cannot_pile_up_searches() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game_on_threads(dir.path());
    let mut packets = join(&mut game, 1, "Alice");
    pigs(&mut game, 40);
    chat(&mut packets);
    let search = "locate poi minecraft:lodestone";
    run(
        &mut game,
        1,
        &format!("execute as @e[tag=spread] run {search}"),
    );
    assert_eq!(game.later.len(), WAITING);
    assert_eq!(chat(&mut packets), [FULL], "said once for the fork");
    for _ in 0..100 {
        let post = post(None);
        let voice = voice::perform(&mut game, post, search);
        assert!(!voice.is_waiting() && voice.successes() == 0);
    }
    run(&mut game, 1, search);
    assert_eq!(chat(&mut packets), [FULL]);
    let reading = |game: &Game| -> usize { game.later.iter().map(|c| c.held.job.reading()).sum() };
    assert_eq!(reading(&game), READS);
    // Their client reads as they go: a busy machine takes long enough to fill
    // its queue and get it dropped.
    let mut said = Vec::new();
    finish(&mut game, |game| {
        assert!(reading(game) <= READS);
        said.extend(chat(&mut packets));
    });
    // They all got their turn, and there is room again.
    assert!(said.is_empty(), "a fork's failures are quiet: {said:?}");
    run(&mut game, 1, search);
    finish(&mut game, |_| said.extend(chat(&mut packets)));
    assert_eq!(said.len(), 1, "{said:?}");
    game.shutdown();
}

#[test]
fn a_crowd_loads_its_chunks_a_few_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    pigs(&mut game, 40);
    game.world.wait_for_chunks();
    let mut most = 0;
    console(
        &mut game,
        "spreadplayers 9000 9000 50 2000 false @e[tag=spread]",
    );
    finish(&mut game, |game| {
        most = most.max(game.world.waiting_chunks());
    });
    assert!((1..=READS).contains(&most), "{most} chunks at once");
    game.shutdown();
}

#[test]
fn a_waiting_spread_leaves_the_dead_where_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut alice = join(&mut game, 1, "Alice");
    let _bob = join(&mut game, 2, "Bob");
    load(&mut game, ChunkPos { x: 0, z: 0 });
    game.acknowledge_spawn(1);
    let away = "execute in minecraft:the_nether run spreadplayers 0 0 0 20 under 100 false Bob";
    for command in [away, "spreadplayers 9000 9000 0 20 false Bob"] {
        run(&mut game, 1, command);
        assert_eq!(game.later.len(), 1);
        console(&mut game, "kill Bob");
        let bob = game.locate(2).unwrap();
        assert!(game.players[bob].vitals.is_dead());
        let before = game.players[bob].position;
        chat(&mut alice);
        finish(&mut game, |_| {});
        let bob = game.locate(2).unwrap();
        assert_eq!(game.dimension(), Dimension::Overworld, "{command}");
        assert_eq!(game.players[bob].position, before, "{command}");
        // Counted all the same.
        let said = chat(&mut alice).concat();
        assert!(said.contains("Spread 1"), "{said}");
    }
    game.shutdown();
}

const FAR: &str = "spreadplayers 9000 9000 0 20 false @e[tag=spread]";

#[test]
fn a_waiting_command_answers_over_rcon() {
    use tokio::sync::oneshot::error::TryRecvError;
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    pigs(&mut game, 2);
    let (sender, mut requests) = tokio::sync::mpsc::channel(4);
    let mut send = |game: &mut Game, line: &str| {
        let (reply, output) = tokio::sync::oneshot::channel();
        let line = line.to_owned();
        let request = crate::remote::Request::Command { line, reply };
        assert!(sender.try_send(request).is_ok());
        remote::poll(game, &mut requests);
        output
    };
    let mut found = send(&mut game, "locate poi minecraft:lodestone");
    let mut spread = send(&mut game, &format!("execute as @e run {FAR}"));
    assert_eq!(found.try_recv(), Err(TryRecvError::Empty));
    // Another command isn't held up, and gets only its own reply.
    let mut seed = send(&mut game, "seed");
    assert!(seed.try_recv().unwrap().starts_with("Seed: "));
    assert_eq!(spread.try_recv(), Err(TryRecvError::Empty));
    finish(&mut game, |_| {});
    let found = found.try_recv().unwrap();
    assert!(found.starts_with("Could not find"), "{found}");
    // Both branches of the fork are in the one reply.
    let spread = spread.try_recv().unwrap();
    assert_eq!(spread.matches("Spread 2").count(), 2, "{spread}");
    game.shutdown();
}

#[test]
fn feedback_names_a_sender_who_has_gone() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _alice = join(&mut game, 1, "Alice");
    let mut bob = join(&mut game, 2, "Bob");
    pigs(&mut game, 1);
    run(&mut game, 1, FAR);
    assert_eq!(game.later.len(), 1);
    game.leave(1, None);
    chat(&mut bob);
    finish(&mut game, |_| {});
    let said = chat(&mut bob).concat();
    assert!(said.contains("Alice") && !said.contains("Server"), "{said}");
    assert!(pig(&game)[0] > 8900.);

    console(
        &mut game,
        "summon command_block_minecart 8 -60 4 {Tags:[cart],CustomName:\"Postie\"}",
    );
    console(&mut game, "execute as @e[tag=cart] run tag @s add found");
    let sets = game.entity_sets();
    let cart = sets
        .flat_map(|(.., pool)| pool.all_slots().map(|slot| (slot, pool.identity(slot).0)))
        .find(|(slot, _)| slot.pool() == crate::entity::CARTS)
        .unwrap()
        .1;
    let back = "spreadplayers 5000 5000 0 20 false @e[tag=spread]";
    let voice = voice::perform(&mut game, post(Some(cart)), back);
    assert!(voice.is_waiting());
    assert_eq!(game.later.len(), 1);
    console(&mut game, "kill @e[tag=cart]");
    chat(&mut bob);
    finish(&mut game, |_| {});
    let said = chat(&mut bob).concat();
    assert!(said.contains("Postie"), "{said}");
    game.shutdown();
}

#[test]
fn a_waiting_command_needs_its_permission_to_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut alice = join(&mut game, 1, "Alice");
    let uuid = game.players[0].uuid;
    pigs(&mut game, 1);
    let before = pig(&game);
    run(&mut game, 1, FAR);
    run(&mut game, 1, "locate poi minecraft:lodestone");
    assert_eq!(game.later.len(), 2);
    game.shared.admin.write().unwrap().deop(uuid);
    chat(&mut alice);
    finish(&mut game, |_| {});
    assert_eq!(pig(&game), before);
    assert_eq!(chat(&mut alice), [""; 0]);

    // A sign's command never relied on the player's level.
    let sign = glowberry_protocol::packets::block::BlockPos { x: 0, y: 64, z: 0 };
    sign_command(&mut game, 0, sign, FAR);
    assert_eq!(game.later.len(), 1);
    finish(&mut game, |_| {});
    assert!(pig(&game)[0] > 8900.);
    game.shutdown();
}

#[test]
fn a_second_map_keeps_its_command_place() {
    use super::super::replay::Replay;
    let mut r = Replay::open(
        tempfile::tempdir().unwrap(),
        r#"{"level-type":"minecraft:flat"}"#,
    );
    r.join("Alice");
    r.arrive();
    r.say(
        0,
        r##"loot give @s loot {pools:[{rolls:2,entries:[{type:item,name:map,modifier:{type:exploration_map,destination:"#minecraft:village",skip_existing_chunks:false}}]}]}"##,
        4,
    );
    let mut admitted = r.game.later.pop().unwrap();
    for _ in 0..WAITING {
        r.say(0, "locate structure #minecraft:village", 4);
    }
    assert_eq!(r.game.later.len(), WAITING);
    let mut wait = Wait::new("both maps");
    let result = loop {
        let sender = admitted.held.source.enter(&mut r.game);
        if let Poll::Ready(outcome) = admitted.held.job.poll(&mut r.game, sender, &mut 0) {
            break outcome;
        }
        wait.on_world(&r.game.world);
        r.game.tick();
        for _ in r.game.later.len()..WAITING {
            r.say(0, "locate structure #minecraft:village", 4);
        }
    };
    assert_eq!(result.ok(), Some(2));
    r.game.shutdown();
}

#[test]
fn failed_store_stops_waiting_forks() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut alice = join(&mut game, 1, "Alice");
    let _bob = join(&mut game, 2, "Bob");
    console(&mut game, "scoreboard objectives add hp health");
    chat(&mut alice);
    run(
        &mut game,
        1,
        "execute as @a store result score @s hp run locate poi minecraft:lodestone",
    );
    assert_eq!(game.later.len(), 1);
    let store = Rc::downgrade(game.later[0].held.stores.as_ref().unwrap());
    finish(&mut game, |_| {});
    assert!(store.upgrade().is_none());
    assert_eq!(chat(&mut alice).len(), 1);
    let board = game.world.board();
    assert_eq!(
        ["Alice", "Bob"]
            .iter()
            .filter(|name| board.score(name, 0).is_some())
            .count(),
        1
    );
    game.shutdown();
}
