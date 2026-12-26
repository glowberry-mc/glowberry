//! What each selector argument picks out, against the recording of
//! `tools/mob-probe/selectors`.
mod random;

use super::mannequins::Replay;
use crate::{game::commands::probe_select, rng::Rng};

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

/// Vanilla only looks through the sections near a box, so it misses some of the
/// entities large enough to reach into it from further off. Which ones can't
/// depend on whether there is enough else about to look sections up by key.
#[test]
fn a_box_finds_the_same_whatever_else_is_about() {
    let mut replay = Replay::new();
    replay.step("plot crowd");
    replay.step("cmd summon interaction 24.5 80 24.5 {width:96f,height:64f}");
    replay.step("cmd summon interaction -8.5 72 -8.5 {width:96f,height:64f}");
    // Out of the recording: two blocks to each side, four down and none up.
    let recorded = [
        ("x=12.99,y=90,z=24", ""),
        ("x=13,y=90,z=24", "e1"),
        ("x=33.99,y=90,z=24", "e1"),
        ("x=34,y=90,z=24", ""),
        ("x=-19.01,y=78,z=-8", ""),
        ("x=-19,y=78,z=-8", "e2"),
        ("x=24,y=99.99,z=24", "e1"),
        ("x=24,y=100,z=24", ""),
    ];
    let mut rng = Rng::seeded(65);
    let mut roll = |from: f64, to: f64| from + rng.next_f64() * (to - from);
    // Corners on and around the edges of either one's section.
    let boxes: Vec<_> = (0..300)
        .map(|i| {
            let [x, y, z] = [[16.0, 80.0, 16.0], [-16.0, 64.0, -16.0]][i % 2];
            let corner = [
                x + roll(-22.0, 38.0),
                y + roll(-10.0, 40.0),
                z + roll(-22.0, 38.0),
            ];
            (corner, [(); 3].map(|()| roll(-20.0, 20.0)))
        })
        .collect();
    let expected = |corner: [f64; 3], reach: [f64; 3]| {
        let min: [_; 3] = std::array::from_fn(|i| corner[i] + reach[i].min(0.0));
        let max: [_; 3] = std::array::from_fn(|i| corner[i] + reach[i].max(0.0) + 1.0);
        let meets = |name, [x, y, z]: [f64; 3]| {
            let section = [x, y, z].map(|n| (n / 16.0).floor() * 16.0);
            let touches = min[0] < x + 48.0
                && max[0] > x - 48.0
                && min[1] < y + 64.0
                && max[1] > y
                && min[2] < z + 48.0
                && max[2] > z - 48.0;
            let near = (0..3).all(|i| {
                let [below, above] = if i == 1 { [4.0, 0.0] } else { [2.0; 2] };
                min[i] - below < section[i] + 16.0 && max[i] + above >= section[i]
            });
            (touches && near).then_some(name)
        };
        // The western section comes first.
        let found = [
            meets("e2", [-8.5, 72.0, -8.5]),
            meets("e1", [24.5, 80.0, 24.5]),
        ];
        format!(
            "[{}]",
            found.into_iter().flatten().collect::<Vec<_>>().join(", ")
        )
    };
    // The boxes cover up to 27 sections, so this passes from going through all
    // there are to looking each up.
    let mut others = (0..18).map(|i| [i % 3 * 16 - 12, i / 9 * 16 + 70, i / 3 % 3 * 16 - 12]);
    let mut hits = 0;
    loop {
        for (corner, want) in recorded {
            let query = format!("@e[type=interaction,{corner},dx=0]");
            assert_eq!(found(&replay, &query), format!("[{want}]"), "{query}");
        }
        for &(corner @ [x, y, z], reach @ [dx, dy, dz]) in &boxes {
            let query = format!("@e[type=interaction,x={x},y={y},z={z},dx={dx},dy={dy},dz={dz}]");
            let want = expected(corner, reach);
            assert_eq!(found(&replay, &query), want, "{query}");
            hits += usize::from(want != "[]");
        }
        let Some([x, y, z]) = others.next() else {
            break;
        };
        replay.step(&format!("cmd summon marker {x} {y} {z}"));
    }
    assert!(hits > 500);
}

/// Within a section it goes by who arrived first, not by who is oldest.
#[test]
fn a_section_answers_in_order_of_arrival() {
    let mut replay = Replay::new();
    for step in [
        "plot arrivals",
        r#"cmd summon marker 24.5 80.5 8.5 {Tags:["far"]}"#,
        "cmd summon marker 8.5 80.5 8.5",
        "cmd summon marker 9.5 80.5 8.5",
        "cmd tp @e[tag=far] 10.5 80.5 8.5",
    ] {
        replay.step(step);
    }
    let check = |replay: &Replay| {
        assert_eq!(found(replay, "@e[type=marker,dx=5]"), "[e2, e3, e1]");
        assert_eq!(found(replay, "@e[type=marker,dx=5,limit=2]"), "[e2, e3]");
        let nearest = "@e[type=marker,x=9.5,distance=..5,sort=nearest]";
        assert_eq!(found(replay, nearest), "[e3, e2, e1]");
    };
    check(&replay);
    for i in 0..18 {
        let [x, z] = [i % 6 * 8 - 15, i / 6 * 16 - 8];
        replay.step(&format!("cmd summon armor_stand {x} 120 {z}"));
    }
    check(&replay);
}
