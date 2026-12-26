use super::*;
use crate::game::entity_chunks::tests::{join_probe, open_game};
use glowberry_data::packets::play::clientbound as id;
use glowberry_protocol::{
    Reader,
    nbt::{Limits, read_network_slice},
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn border_matches_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_BORDER_TRACE") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    let trace = std::fs::read_to_string(dir.join("vanilla.tsv")).unwrap();
    let mut commands = Dispatcher::new();
    register(&mut commands);
    assert_eq!(commands.visible_nodes(1).len(), 1);
    let nodes = commands.visible_nodes(2);
    let tree = encode(&DeclareCommands {
        nodes: &nodes,
        root: 0,
    });
    assert_eq!(
        hex(&tree[1..]),
        trace
            .lines()
            .find_map(|l| l.strip_prefix("tree\t"))
            .unwrap()
    );

    let tmp = tempfile::tempdir().unwrap();
    let mut game = open_game(tmp.path());
    crate::game::entity_chunks::tests::load(
        &mut game,
        crate::world::chunk::ChunkPos { x: 1, z: 0 },
    );
    let mut rx = join_probe(&mut game, [0.5, 140., 2.5]);
    game.players[0].game_mode = play::GameMode::Survival;
    game.players[0].spawn_protection = 0;
    let mut packets = Vec::new();
    let mut drain = |packets: &mut Vec<(i32, String)>| {
        let mut messages = Vec::new();
        while let Ok(bytes) = rx.try_recv() {
            let mut r = Reader::new(&bytes);
            let kind = r.varint().unwrap();
            let mut body = r.bytes(r.remaining()).unwrap();
            match kind {
                id::SYSTEM_CHAT => {
                    let text =
                        Text::from_nbt(read_network_slice(&mut body, Limits::network()).unwrap());
                    messages.push(names::plain(&text));
                }
                id::INITIALIZE_BORDER
                | id::SET_BORDER_CENTER
                | id::SET_BORDER_SIZE
                | id::SET_BORDER_LERP_SIZE
                | id::SET_BORDER_WARNING_DELAY
                | id::SET_BORDER_WARNING_DISTANCE => packets.push((kind, hex(body))),
                _ => {}
            }
        }
        messages
    };
    drain(&mut packets);
    let (commands, plots) = trace.split_once("plot\n").unwrap();
    for section in commands.split("command\t").skip(1) {
        let (cmd, rows) = section.split_once('\n').unwrap();
        let parsed = game.commands.dispatcher.parse(cmd, 0, 4);
        let mut actual = Vec::new();
        if let Some(run) = parsed.execute.filter(|_| parsed.cursor == cmd.len()) {
            run::line(
                &mut game,
                Sender::Player(0),
                cmd,
                &parsed.context,
                run,
                |n| actual.push(n),
            );
        } else {
            dispatch(&mut game, Sender::Player(0), cmd, 4);
        }
        let outcomes: Vec<_> = rows
            .lines()
            .filter_map(|l| l.strip_prefix("outcome\t"))
            .map(|row| {
                let (ok, n) = row.split_once('\t').unwrap();
                (ok == "true").then(|| n.parse::<i32>().unwrap())
            })
            .collect();
        assert_eq!(actual, outcomes, "{cmd}");
        let feedback: Vec<_> = rows
            .lines()
            .filter_map(|l| l.strip_prefix("feedback\t"))
            .map(|l| l.split('\t').next().unwrap())
            .collect();
        assert_eq!(drain(&mut packets), feedback, "{cmd}");
    }
    for row in plots.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        match fields.as_slice() {
            ["limit", _, limit, distance] => {
                let mut border = game.world.border();
                border.packet.limit = limit.parse().unwrap();
                assert_eq!(border.distance(0., 0.), distance.parse::<f64>().unwrap());
            }
            ["clamp", x, expected] => {
                let [column, _] = game.world.border().clamp_column([x.parse().unwrap(), 0.]);
                assert_eq!(column, expected.parse::<i32>().unwrap(), "{row}");
            }
            ["dig", x, removed] => {
                use glowberry_data::{block, property::Direction};
                use glowberry_protocol::packets::block::{
                    BlockPos, PlayerAction, PlayerActionKind,
                };
                let pos = BlockPos::new(x.parse().unwrap(), 140, 1);
                game.world.set_block(pos, block::STONE);
                game.players[0].game_mode = play::GameMode::Creative;
                game.players[0].position = [29.5, 140., 0.5];
                game.dig(
                    0,
                    PlayerAction {
                        action: PlayerActionKind::StartDestroyBlock,
                        pos,
                        direction: Direction::Up,
                        sequence: 1,
                    },
                );
                assert_eq!(
                    game.world.block(pos) == block::AIR,
                    *removed == "true",
                    "{row}"
                );
                game.players[0].game_mode = play::GameMode::Survival;
            }
            ["health", x, t, h] => {
                if *t == "0" {
                    game.players[0].position = [x.parse().unwrap(), 140., 0.];
                    game.players[0].vitals.health = 20.;
                }
                game.tick_player_suffocation(0);
                assert_eq!(
                    game.players[0].vitals.health,
                    h.parse::<f32>().unwrap(),
                    "{row}"
                );
            }
            ["move", x, end] => {
                let travel = crate::entity::physics::collide(
                    &game.world,
                    &game.players[0].hitbox(),
                    [0.9, 0., 0.],
                );
                assert!(
                    (x.parse::<f64>().unwrap() + travel.delta[0] - end.parse::<f64>().unwrap())
                        .abs()
                        < 1e-6,
                    "{row}"
                );
            }
            ["elapsed", ticks] => game
                .world
                .tick_at(game.world.game_time() + ticks.parse::<i64>().unwrap()),
            ["extra", cmd] => {
                dispatch(&mut game, Sender::Player(0), cmd, 4);
                drain(&mut packets);
            }
            _ => {}
        }
    }
    let expected: Vec<_> = trace
        .lines()
        .filter_map(|l| l.strip_prefix("alice\tclientbound/minecraft:"))
        .filter_map(|l| {
            let (kind, data) = l.split_once('\t')?;
            let id = match kind {
                "initialize_border" => id::INITIALIZE_BORDER,
                "set_border_center" => id::SET_BORDER_CENTER,
                "set_border_size" => id::SET_BORDER_SIZE,
                "set_border_lerp_size" => id::SET_BORDER_LERP_SIZE,
                "set_border_warning_delay" => id::SET_BORDER_WARNING_DELAY,
                "set_border_warning_distance" => id::SET_BORDER_WARNING_DISTANCE,
                _ => return None,
            };
            Some((id, data.to_owned()))
        })
        .collect();
    assert_eq!(packets, expected);
    game.save_and_flush();
    game.shutdown();
    for dim in [Dimension::Overworld, Dimension::Nether] {
        let read = |root: &std::path::Path| {
            glowberry_anvil::world_state::read_saved_data(
                &dim.folder(root).join("data/minecraft/world_border.dat"),
            )
            .unwrap()
            .unwrap()
            .0
        };
        let data = read(tmp.path());
        let vanilla = read(&dir.join("worlds/scoreboard"));
        for (key, value) in vanilla.iter() {
            assert_eq!(data.get(key), Some(value), "{dim:?} {key}");
        }
    }
    let game = open_game(tmp.path());
    let p = game.world.border().packet;
    assert_eq!((p.size, p.target, p.ticks), (48.75, 15., 75));
    assert_eq!(game.world.border_in(Dimension::Nether).packet.size, 42.);
}

#[test]
fn border_sizes_match_each_tick() {
    let Some(file) = std::env::var_os("GLOWBERRY_BORDER_EXTRA") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let mut game = open_game(tmp.path());
    let run = |game: &mut Game, cmd: &str| {
        let parsed = game.commands.dispatcher.parse(cmd, 0, 4);
        let mut result = None;
        run::line(
            game,
            Sender::Console,
            cmd,
            &parsed.context,
            parsed.execute.unwrap(),
            |n| result = n,
        );
        result.unwrap()
    };
    run(&mut game, "worldborder set 60");
    run(
        &mut game,
        "execute in minecraft:the_nether run worldborder set 60",
    );
    // Start the resize between the overworld and Nether ticks.
    game.world.tick();
    let start = game.world.game_time();
    run(&mut game, "worldborder set 15 5s");
    run(
        &mut game,
        "execute in minecraft:the_nether run worldborder set 15 5s",
    );
    let mut rows = trace.lines();
    let during = rows
        .find_map(|row| row.strip_prefix("during\t"))
        .expect("record border-extra again with the command blocks starting the shrink");
    let (overworld, nether) = during.split_once('\t').unwrap();
    for (dimension, expected) in [
        (Dimension::Overworld, overworld),
        (Dimension::Nether, nether),
    ] {
        assert_eq!(
            game.world.border_in(dimension).packet.size,
            expected.parse::<f64>().unwrap(),
            "{dimension:?} before the Nether tick"
        );
    }
    let mut count = 0;
    while let Some(row) = rows.next() {
        let Some(size) = row.strip_prefix("size\t") else {
            continue;
        };
        let mut fields = size.split('\t');
        let tick = fields.next().unwrap().parse::<i64>().unwrap();
        let (dimension, cmd) = match fields.next().unwrap() {
            "overworld" => {
                if tick > 0 {
                    game.world.tick_at(start + tick);
                }
                (Dimension::Overworld, "worldborder get")
            }
            "nether" => {
                game.world.tick_border(Dimension::Nether, start + tick);
                (
                    Dimension::Nether,
                    "execute in minecraft:the_nether run worldborder get",
                )
            }
            _ => panic!("{row}"),
        };
        let expected = fields.next().unwrap().parse::<f64>().unwrap();
        let actual = game.world.border_in(dimension).packet.size;
        assert!((actual - expected).abs() < 1e-10, "{row}, got {actual}");
        let result = rows.next().unwrap().strip_prefix("result\ttrue\t").unwrap();
        assert_eq!(run(&mut game, cmd), result.parse::<i32>().unwrap(), "{row}");
        count += 1;
    }
    assert_eq!(count, 204);
}
