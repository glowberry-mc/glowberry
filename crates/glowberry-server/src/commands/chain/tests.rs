use super::*;
#[test]
fn execute_tree_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_EXECUTE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut commands = Dispatcher::new();
    register(&mut commands);
    for level in 0..=4 {
        let completions = format!("complete\t{level}\t");
        for row in trace.lines().filter_map(|l| l.strip_prefix(&completions)) {
            let (input, expected) = row.split_once('\t').unwrap();
            let (parent, start) = commands.parse(input, 0, level).completion;
            let mut actual: Vec<_> = commands.nodes[parent]
                .children
                .iter()
                .filter(|&&id| commands.allowed(id, level))
                .filter_map(|&id| match &commands.nodes[id].kind {
                    NodeKind::Literal(name) if name.starts_with(&input[start..]) => {
                        Some(name.as_ref())
                    }
                    _ => None,
                })
                .collect();
            actual.sort_unstable();
            assert_eq!(actual.join(","), expected, "{input} at {level}");
        }
        let nodes = commands.visible_nodes(level);
        let bytes = encode(&DeclareCommands {
            nodes: &nodes,
            root: 0,
        });
        let prefix = format!("execute-tree\t{level}\t");
        let expected = trace.lines().find_map(|l| l.strip_prefix(&prefix)).unwrap();
        let actual: String = bytes[1..].iter().map(|b| format!("{b:02x}")).collect();
        if actual != expected {
            let i = actual
                .bytes()
                .zip(expected.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            panic!(
                "level {level} offset {i}: {:.60} vs {:.60}",
                &actual[i..],
                &expected[i..]
            );
        }
    }
}

fn chat_messages(rx: &mut crate::net::OutboundReceiver) -> Vec<String> {
    use glowberry_data::packets::play::clientbound;
    use glowberry_protocol::{
        Reader,
        nbt::{Limits, read_network_slice},
    };
    let mut messages = vec![];
    while let Ok(packet) = rx.try_recv() {
        let mut r = Reader::new(&packet);
        if r.varint().unwrap() == clientbound::SYSTEM_CHAT {
            let mut body = r.bytes(r.remaining()).unwrap();
            let text = Text::from_nbt(read_network_slice(&mut body, Limits::network()).unwrap());
            messages.push(names::plain(&text));
        }
    }
    messages
}

#[test]
fn execute_reports_pack_functions_once_per_fork() {
    use crate::game::entity_chunks::tests::{join_probe, open_game};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("datapacks/probe");
    let functions = root.join("data/demo/function");
    std::fs::create_dir_all(&functions).unwrap();
    let major = glowberry_data::DATA_PACK_VERSION.0;
    std::fs::write(
        root.join("pack.mcmeta"),
        format!(
            r#"{{"pack":{{"description":"probe","min_format":{major},"max_format":{major}}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(functions.join("check.mcfunction"), "return 1").unwrap();
    let mut game = open_game(dir.path());
    let mut rx = join_probe(&mut game, [0.5, 140., 2.5]);
    join_probe(&mut game, [0.5, 140., 2.5]);
    chat_messages(&mut rx);
    for test in ["if", "unless"] {
        let cmd = format!("execute as @a {test} function demo:check run say invalid");
        dispatch(&mut game, Sender::Player(0), &cmd, 4, None);
        assert_eq!(
            chat_messages(&mut rx),
            ["Function execution is unsupported: demo:check"]
        );
    }
}

#[test]
fn execute_outcomes_match_vanilla() {
    use crate::game::entity_chunks::tests::{join_probe, load, open_game};
    let Some(path) = std::env::var_os("GLOWBERRY_EXECUTE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let mut rx = join_probe(&mut game, [0.5, 140., 2.5]);
    join_probe(&mut game, [0.5, 140., 2.5]);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let mut rows = trace.lines().peekable();
    let mut effects = Vec::new();
    while let Some(line) = rows.next() {
        if line == "cast" {
            use glowberry_protocol::packets::block::{Hand, UseItem};
            game.players[0].awaiting_teleport = None;
            game.players[0].inventory.set_slot(
                crate::inventory::HOTBAR.start,
                probe_item("minecraft:fishing_rod"),
            );
            game.use_equipped_item(
                0,
                UseItem {
                    hand: Hand::Main,
                    yaw: 0.,
                    pitch: 0.,
                    sequence: 1,
                },
            );
            continue;
        }
        if let Some(tag) = line.strip_prefix("hit\t") {
            let slot = game
                .entities
                .mob_slots()
                .find(|&slot| {
                    game.entities
                        .saved_fields(slot)
                        .1
                        .and_then(|n| n.list("Tags"))
                        .is_some_and(|tags| tags.iter().any(|t| t.as_str() == Some(tag)))
                })
                .unwrap();
            let attacker = (game.players[0].entity_id, game.players[0].position);
            assert!(game.damage_mob(
                slot,
                1.,
                "minecraft:player_attack",
                Some(attacker),
                0,
                false
            ));
            continue;
        }
        if let Some(effect) = line.strip_prefix("effect\t") {
            // Neither mob is registered yet. Keep their vanilla outcomes explicit below.
            if !effect.starts_with("entity.minecraft.fox\t")
                && !effect.starts_with("entity.minecraft.allay\t")
            {
                effects.push(effect);
            }
            continue;
        }
        let Some(cmd) = line.strip_prefix("execute-command\t") else {
            continue;
        };
        let mut outcomes = Vec::new();
        let mut feedback = Vec::new();
        while rows.peek().is_some_and(|r| {
            !r.starts_with("execute-command\t")
                && !r.starts_with("effect\t")
                && !r.starts_with("hit\t")
                && *r != "cast"
        }) {
            let line = rows.next().unwrap();
            if let Some(outcome) = line.strip_prefix("outcome\t") {
                let (ok, n) = outcome.split_once('\t').unwrap();
                outcomes.push((ok == "true").then(|| n.parse::<i32>().unwrap()));
            }
            if let Some(message) = line.strip_prefix("feedback\t") {
                feedback.push(message.split('\t').next().unwrap());
            }
        }
        while rx.try_recv().is_ok() {}
        // Read the same snapshot as if data. Glowberry has no data get command yet.
        if let Some(query) = cmd.strip_prefix("data get entity @e[tag=") {
            let (tag, field) = query.split_once(",limit=1] ").unwrap();
            let slot = game
                .entities
                .all_slots()
                .find(|&slot| {
                    game.entities
                        .saved_fields(slot)
                        .1
                        .and_then(|n| n.list("Tags"))
                        .is_some_and(|tags| tags.iter().any(|t| t.as_str() == Some(tag)))
                })
                .unwrap();
            let data = game
                .entities
                .snapshot_single(slot)
                .unwrap()
                .into_nbt()
                .unwrap();
            let result = match field {
                "block_pos" => data.int_array(field).map(|a| a.len() as i32),
                "Facing" | "IsBaby" => data.byte(field).map(i32::from),
                "Age" => data.int(field),
                _ => panic!("{cmd}"),
            };
            assert_eq!([result].as_slice(), outcomes, "{cmd}");
            continue;
        }
        let parsed = game.commands.dispatcher.parse(cmd, 0, 4);
        let mut actual = Vec::new();
        if let Some(run_cmd) = parsed.execute.filter(|_| parsed.cursor == cmd.len()) {
            run(
                &mut game,
                Sender::Player(0),
                cmd,
                &parsed.context,
                run_cmd,
                |n| actual.push(n),
            );
        } else {
            dispatch(&mut game, Sender::Player(0), cmd, 4, None);
        }
        if cmd.starts_with("summon allay ")
            || cmd.starts_with("summon fox ")
            || cmd == "execute if items entity @e[type=fox] weapon.mainhand diamond"
        {
            assert_eq!(outcomes, [Some(1)], "{cmd}");
            assert_eq!(actual, [None], "{cmd}");
            continue;
        }
        let unsupported = ["Fuse", "Invulnerable"]
            .into_iter()
            .find(|key| cmd.contains(&format!(" {key} ")));
        if unsupported.is_some() {
            assert_eq!(outcomes, [Some(1)], "{cmd}");
            assert!(actual.is_empty(), "{cmd}");
        } else {
            assert_eq!(actual, outcomes, "{cmd}");
        }
        if cmd.starts_with("execute ") {
            let messages = chat_messages(&mut rx);
            if let Some(key) = unsupported {
                assert_eq!(messages, [format!("{}: {key}", nbt::UNSUPPORTED)], "{cmd}");
            } else {
                assert_eq!(messages, feedback, "{cmd}");
            }
        }
    }
    let mobs: Vec<_> = game
        .entities
        .mob_slots()
        .map(|s| game.entities.mob(s))
        .collect();
    assert_eq!(mobs.len(), effects.len());
    for (mob, effect) in mobs.into_iter().zip(effects) {
        let [name, pos, health, yaw, vertical]: [&str; 5] =
            effect.split('\t').collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(
            mob.type_id.name().replace(':', "."),
            name.strip_prefix("entity.").unwrap()
        );
        for (v, expected) in mob
            .pos
            .into_iter()
            .zip(pos.trim_matches(['(', ')']).split(", "))
        {
            assert!(
                (v - expected.parse::<f64>().unwrap()).abs() < 1e-6,
                "{effect} vs {:?}",
                mob.pos
            );
        }
        if name.ends_with(".cow") {
            assert_eq!(mob.health, health.parse::<f32>().unwrap());
            assert_eq!(mob.yaw, yaw.parse::<f32>().unwrap());
            assert_eq!(mob.vel[1], vertical.parse::<f64>().unwrap());
        }
    }
    let row = |prefix: &str| {
        trace
            .lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let storage = saved_compound(row("storage\t")).unwrap();
    assert_eq!(game.world.command_storage("demo:values"), Some(&storage));
    let pos = BlockPos::new(4, 140, 2);
    let furnace = game
        .world
        .block_entity(pos)
        .unwrap()
        .data
        .save_nbt(pos, game.world.game_time());
    assert_eq!(
        furnace.short("lit_time_remaining"),
        Some(row("furnace\t").parse().unwrap())
    );
    assert_eq!(
        format!(
            "Block{{{}}}",
            game.world.block(BlockPos::new(1, 140, 3)).block().name()
        ),
        row("block\t")
    );
    game.enter(Dimension::Nether);
    game.unload_entities();
    game.enter(Dimension::Overworld);
    game.save_and_flush();
    drop(game);
    let mut game = open_game(dir.path());
    assert_eq!(game.world.command_storage("demo:values"), Some(&storage));
    game.enter(Dimension::Nether);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    assert!(
        game.entities
            .mob_slots()
            .any(|s| game.entities.mob(s).type_id.name() == "minecraft:chicken")
    );
}
