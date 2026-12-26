use super::super::replay::{Replay, component, plain};
use super::*;
use glowberry_data::packets::play::clientbound as id;
use glowberry_protocol::Reader;

fn across_dimensions() -> Replay {
    let mut replay = Replay::open(
        tempfile::tempdir().unwrap(),
        r#"{"level-type": "minecraft:flat"}"#,
    );
    replay.join("alice");
    replay.join("witness");
    let game = &mut replay.game;
    game.players[0].position = [0.5, 140., 2.5];
    game.change_dimension(1, Dimension::Nether, [0.5, 140., 2.5], None, false);
    game.enter(Dimension::Overworld);
    for command in [
        "scoreboard objectives add points dummy",
        "scoreboard players set alice points 11",
        "scoreboard players set witness points 22",
    ] {
        dispatch(game, Sender::Console, command, 4);
    }
    replay.receive();
    replay.seen = Some(Vec::new());
    replay
}

/// Returns the command result, what each client saw and the sender's reply.
fn send(replay: &mut Replay, sender: Sender, command: &str) -> (Option<i32>, Vec<String>, String) {
    let game = &mut replay.game;
    let parsed = game.commands.dispatcher.parse(command, 0, 4);
    assert_eq!(parsed.cursor, command.len(), "{command}");
    let mut result = None;
    run::line(
        game,
        sender,
        command,
        &parsed.context,
        parsed.execute.unwrap(),
        |n| result = Some(n),
    );
    replay.receive();
    let mut seen = Vec::new();
    let mut reply = String::new();
    for (name, packet) in replay.seen.as_mut().unwrap().drain(..) {
        let mut r = Reader::new(&packet);
        let kind = r.varint().unwrap();
        let (label, text) = match kind {
            id::SYSTEM_CHAT
            | id::SET_TITLE_TEXT
            | id::SET_SUBTITLE_TEXT
            | id::SET_ACTION_BAR_TEXT => {
                let text = plain(&component(r.bytes(r.remaining()).unwrap()).unwrap());
                let label = match kind {
                    id::SYSTEM_CHAT if command.starts_with("tellraw ") => "system_chat",
                    id::SYSTEM_CHAT => {
                        reply = text;
                        continue;
                    }
                    id::SET_TITLE_TEXT => "set_title_text",
                    id::SET_SUBTITLE_TEXT => "set_subtitle_text",
                    _ => "set_action_bar_text",
                };
                (label, text)
            }
            id::CLEAR_TITLES => ("clear_titles", r.bool().unwrap().to_string()),
            id::SET_TITLES_ANIMATION => ("set_titles_animation", String::new()),
            id::STOP_SOUND => ("stop_sound", String::new()),
            id::SOUND => ("sound", String::new()),
            id::LEVEL_PARTICLES => ("level_particles", String::new()),
            _ => continue,
        };
        seen.push(format!("{name}\t{label}\t{text}"));
    }
    (result.expect(command), seen, reply)
}

#[test]
fn titles_reach_each_reader_across_dimensions() {
    let mut replay = across_dimensions();
    let command = r#"title @a title [{"selector":"@s"},{"text":"/"},{"score":{"name":"*","objective":"points"}}]"#;
    let (count, seen, reply) = send(&mut replay, Sender::Player(0), command);
    assert_eq!(
        seen,
        [
            "alice\tset_title_text\talice/11",
            "witness\tset_title_text\talice/22"
        ]
    );
    assert_eq!(count, Some(2));
    assert_eq!(reply, "Showing new title for 2 players");
    let (count, seen, _) = send(&mut replay, Sender::Console, "title @a[distance=0..] clear");
    assert_eq!(seen, ["alice\tclear_titles\tfalse"]);
    assert_eq!(count, Some(1));
}

#[test]
fn command_audiences_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_AUDIENCE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut replay = across_dimensions();
    let mut cases = 0;
    for case in trace.split("\nsend\t").skip(1) {
        let (header, body) = case.split_once('\n').unwrap();
        let (who, command) = header.split_once('\t').unwrap();
        let sender = if who == "console" {
            Sender::Console
        } else {
            Sender::Player(0)
        };
        let (count, seen, reply) = send(&mut replay, sender, command);
        let rows = |prefix| {
            body.lines()
                .filter_map(move |line| line.strip_prefix(prefix))
        };
        let (ok, value) = rows("result\t").next().unwrap().split_once('\t').unwrap();
        assert_eq!(
            count,
            (ok == "true").then(|| value.parse().unwrap()),
            "{header}"
        );
        assert_eq!(seen, rows("saw\t").collect::<Vec<_>>(), "{header}");
        if who == "alice" && !command.starts_with("effect ") {
            let expected = rows("feedback\t")
                .next()
                .unwrap_or_default()
                .split('\t')
                .next()
                .unwrap();
            assert_eq!(reply, expected, "{header}");
        }
        cases += 1;
    }
    assert_eq!(cases, 34);
}
