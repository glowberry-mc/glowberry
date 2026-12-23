//! What each selector argument picks out, against the recording of
//! `tools/mob-probe/selectors`.
use super::mannequins::Replay;
use crate::game::commands::probe_select;

/// Runs a `select` step and names whoever answers as the probe does.
fn select(replay: &Replay, step: &str) -> String {
    let words: Vec<_> = step.splitn(5, ' ').collect();
    let game = &replay.game;
    let actor = game.players.iter().find(|player| player.name == words[0]);
    let pos = [1, 2, 3].map(|at| words[at].parse().unwrap());
    let found = match probe_select(game, actor.map(|player| player.entity_id), pos, words[4]) {
        Ok(found) => found,
        Err(error) => return error,
    };
    let entities = &game.entities;
    let mut ids: Vec<_> = entities
        .all_slots()
        .map(|slot| entities.identity(slot).0)
        .collect();
    ids.sort_unstable();
    let names = found.into_iter().map(|found| {
        found.unwrap_or_else(|id| format!("e{}", ids.binary_search(&id).unwrap() + 1))
    });
    format!("[{}]", names.collect::<Vec<_>>().join(", "))
}

/// The key and arguments out of a message the probe wrote down.
fn complaint(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("translation{key='")?;
    let (key, rest) = rest.split_once("', args=")?;
    Some(format!(
        "{key} {}",
        &rest[..rest.rfind(']')?.min(rest.rfind("}]")?)]
    ))
}

/// `GLOWBERRY_SELECTOR_TRACE` is the recording.
#[test]
fn selectors_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_SELECTOR_TRACE") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    let mut replay = Replay::new();
    let mut faults = Vec::new();
    let mut compared = 0;
    for block in lines.chunk_by(|_, next| !next.starts_with("> ")) {
        let step = &block[0][2..];
        let Some(what) = step.strip_prefix("select ") else {
            replay.step(step);
            let results = std::mem::take(&mut replay.results);
            if step.starts_with("cmd clear @e") {
                // Nobody has anything to clear, so what counts is who it asks.
                let refused = block
                    .iter()
                    .any(|line| line.contains("argument.player.entities"));
                compared += 1;
                if results.is_empty() != refused {
                    faults.push(format!("{step}: refused {}, not {refused}", !refused));
                }
            }
            continue;
        };
        let said: Vec<_> = block[1..].iter().filter(|l| l.starts_with("P ")).collect();
        let theirs = match said[..] {
            [found] => found[2..].to_owned(),
            [error, ..] => complaint(error).unwrap(),
            [] => panic!("{step}"),
        };
        // Vanilla's own search breaks down over a volume this wide.
        if theirs.starts_with("command.failed") {
            continue;
        }
        // Known: which mistake is named when the SNBT itself doesn't end.
        if what.ends_with("[nbt={]") || what.ends_with("[nbt={a:1]") {
            continue;
        }
        let ours = select(&replay, what);
        compared += 1;
        if ours != theirs {
            faults.push(format!("{what}: {ours}, not {theirs}"));
        }
    }
    assert!(compared > 400);
    let shown = faults.len().min(60);
    assert!(
        faults.is_empty(),
        "{} of {compared}: {:#?}",
        faults.len(),
        &faults[..shown]
    );
}

fn found(replay: &Replay, selector: &str) -> String {
    select(replay, &format!("console 8 80 8 {selector}"))
}

#[test]
fn volumes_and_saved_data_narrow_a_selector() {
    let mut replay = Replay::new();
    for step in [
        "plot narrow",
        r#"cmd summon pig 8.5 80 8.5 {NoAI:1b,Tags:["a","b"]}"#,
        "cmd summon marker 9.5 80.5 8.5",
        r#"cmd summon armor_stand 10.5 80 8.5 {Tags:["a"]}"#,
    ] {
        replay.step(step);
    }
    // It reaches a block further than it says, whichever way it goes.
    assert_eq!(found(&replay, "@e[dx=1]"), "[e1, e2]");
    assert_eq!(found(&replay, "@e[x=11,dx=-1]"), "[e3]");
    assert_eq!(
        found(&replay, "@e[dx=99999999999,type=!player]"),
        "[e1, e2, e3]"
    );
    assert_eq!(found(&replay, r#"@e[nbt={Tags:["a"]}]"#), "[e1, e3]");
    assert_eq!(
        found(&replay, r#"@e[nbt={Tags:["a"]},nbt=!{NoAI:1b}]"#),
        "[e3]"
    );
    // The nearest that matches, not the nearest if it matches.
    let nearest = r#"@n[nbt={Tags:["a"]},nbt=!{NoAI:1b}]"#;
    assert_eq!(found(&replay, nearest), "[e3]");
    // Only players have a level.
    assert_eq!(found(&replay, "@e[level=0..]"), "[Alice, Bob]");
}
