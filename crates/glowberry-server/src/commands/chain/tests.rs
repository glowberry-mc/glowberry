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

#[test]
fn execute_outcomes_match_vanilla() {
    use crate::game::entity_chunks::tests::{join_probe, load, open_game};
    use glowberry_data::packets::play::clientbound;
    use glowberry_protocol::{
        Reader,
        nbt::{Limits, read_network_slice},
    };
    let Some(path) = std::env::var_os("GLOWBERRY_EXECUTE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut rx = join_probe(&mut game, [0.5, 140., 2.5]);
    join_probe(&mut game, [0.5, 140., 2.5]);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let mut rows = trace.lines().peekable();
    let mut effects = Vec::new();
    while let Some(line) = rows.next() {
        if let Some(effect) = line.strip_prefix("effect\t") {
            effects.push(effect);
            continue;
        }
        let Some(cmd) = line.strip_prefix("execute-command\t") else {
            continue;
        };
        let mut outcomes = Vec::new();
        let mut feedback = Vec::new();
        while rows
            .peek()
            .is_some_and(|r| !r.starts_with("execute-command\t") && !r.starts_with("effect\t"))
        {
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
        assert_eq!(actual, outcomes, "{cmd}");
        if cmd.starts_with("execute ") && !cmd.contains("run summon") {
            let mut messages = vec![];
            while let Ok(packet) = rx.try_recv() {
                let mut r = Reader::new(&packet);
                if r.varint().unwrap() == clientbound::SYSTEM_CHAT {
                    let mut body = r.bytes(r.remaining()).unwrap();
                    let text =
                        Text::from_nbt(read_network_slice(&mut body, Limits::network()).unwrap());
                    messages.push(names::plain(&text));
                }
            }
            assert_eq!(messages, feedback, "{cmd}");
        }
    }
    let mobs: Vec<_> = game
        .entities
        .mob_slots()
        .map(|s| game.entities.mob(s))
        .collect();
    assert_eq!(mobs.len(), effects.len());
    for (mob, effect) in mobs.into_iter().zip(effects) {
        let (name, pos) = effect.split_once('\t').unwrap();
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
            assert_eq!(mob.health, 4.);
        }
    }
    assert_eq!(
        game.world
            .command_storage("demo:values")
            .unwrap()
            .compound("tests")
            .unwrap()
            .int("cows"),
        Some(6)
    );
    game.save_and_flush();
    drop(game);
    let game = open_game(dir.path());
    assert_eq!(
        game.world
            .command_storage("demo:values")
            .unwrap()
            .compound("tests")
            .unwrap()
            .int("cows"),
        Some(6)
    );
}
