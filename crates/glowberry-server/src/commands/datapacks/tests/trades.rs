//! Compare whole merchant packets, including the saved offers and the
//! order the world's named sequence put the new ones in.

use super::{
    super::super::{functions::tests::copy, replay::hex},
    *,
};
use crate::{config::Config, game::tables::watch, world::World};
use glowberry_protocol::packets::{block::Hand, play::Serverbound};

fn join(replay: &mut Replay) {
    replay.join("Alice");
    replay.arrive();
    run(replay, "tp @s 0.5 -60 0.5");
    replay.arrive();
}

fn menu(replay: &mut Replay, label: &str) -> Vec<u8> {
    let tag = match label {
        "saved" | "existing" => "first",
        _ => {
            let kind = if label == "wandering" {
                "wandering_trader"
            } else {
                "villager"
            };
            run(
                replay,
                &format!(
                    r#"summon {kind} 1 -60 0.5 {{NoAI:1b,Tags:[{label}],VillagerData:{{profession:"minecraft:farmer",level:1,type:"minecraft:plains"}}}}"#
                ),
            );
            label
        }
    };
    let entity_id = replay.game.entities.mob(replay.tagged(tag)).id;
    replay.seen = Some(Vec::new());
    replay.act(Serverbound::Interact {
        entity_id,
        hand: Hand::Main,
        location: [0.; 3],
        secondary: false,
    });
    let mut wait = Wait::new("the merchant's map");
    while !replay.game.trade_draws.is_empty() {
        wait.on_world(&replay.game.world);
        replay.tick();
    }
    replay.receive();
    for (_, packet) in replay.seen.take().unwrap() {
        let mut reader = Reader::new(&packet);
        if reader.varint().unwrap() == id::MERCHANT_OFFERS {
            let body = reader.bytes(reader.remaining()).unwrap();
            replay.act(Serverbound::ContainerClose(i32::from(body[0])));
            return body.to_vec();
        }
    }
    Vec::new()
}

#[test]
fn pack_trades_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_PACK_TRADES") else {
        return;
    };
    if !alone() {
        return;
    }
    let root = Path::new(&path);
    let trace = std::fs::read_to_string(root.join("trades.tsv")).unwrap();
    let packs = root.join("packs");
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("datapacks");
    copy(&packs.join("first"), &target);
    let mut replay = Replay::open(dir, CONFIG);
    join(&mut replay);
    let mut restart = false;
    let mut compared = 0;
    for row in trace.lines() {
        let parts = row.split('\t').collect::<Vec<_>>();
        match parts.as_slice() {
            ["files", stage] if *stage != "first" => {
                std::fs::remove_dir_all(&target).unwrap();
                copy(&packs.join(stage), &target);
            }
            ["watch", "reload"] => {
                let replies = run(&mut replay, "reload");
                assert!(!replies.iter().any(|s| s.contains("failed")), "{replies:?}");
            }
            ["restart", _] => restart = true,
            ["offers", label, body] => {
                compared += 1;
                if restart {
                    replay = replay.reopen(CONFIG);
                    join(&mut replay);
                    restart = false;
                }
                assert_eq!(menu(&mut replay, label), hex(body), "{label}");
            }
            ["refused", stage] => {
                compared += 1;
                let other = tempfile::tempdir().unwrap();
                copy(&packs.join(stage), &other.path().join("datapacks"));
                let before = kept_bytes();
                let config = Config {
                    world: other.path().to_owned(),
                    ..Default::default()
                };
                let error = World::open(&config).err().expect(stage);
                assert!(error.contains(".json"), "{error}");
                assert_eq!(kept_bytes(), before);
            }
            _ => {}
        }
    }
    if compared == 0 {
        crate::checks::incomplete_recording("no trade comparisons in trades.tsv");
    }
    replay.game.shutdown();
}

#[test]
fn trade_rolls_retry_and_bad_tags_leave_the_whole_generation_alone() {
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut files = vec![
        (
            "data/t/villager_trade/a.json".to_owned(),
            r#"{"wants":{"id":"stick"},"gives":{"id":"apple"}}"#.to_owned(),
        ),
        (
            "data/minecraft/tags/villager_trade/farmer/level_1.json".into(),
            r##"{"replace":true,"values":["t:a"]}"##.into(),
        ),
    ];
    put(dir.path(), "p", &files);
    let mut replay = Replay::open(dir, CONFIG);
    join(&mut replay);
    let first = menu(&mut replay, "one");
    assert_eq!(first[1], 1);
    let before = (glowberry_data::swaps(), kept_bytes());
    files[1].1 = r##"{"values":["#farmer/level_1"]}"##.into();
    files.push((
        "data/t/tags/item/unseen.json".into(),
        r#"{"values":["apple"]}"#.into(),
    ));
    put(&world(&replay), "p", &files);
    let replies = run(&mut replay, "reload");
    assert!(
        replies.iter().any(|s| s.contains("farmer/level_1.json")),
        "{replies:?}"
    );
    assert_eq!((glowberry_data::swaps(), kept_bytes()), before);
    assert!(!has("t:unseen", "minecraft:apple"));
    run(
        &mut replay,
        r#"summon villager 1 -60 0.5 {NoAI:1b,Tags:[first],VillagerData:{profession:"minecraft:farmer",level:1,type:"minecraft:plains"}}"#,
    );
    watch::leave(0);
    assert!(menu(&mut replay, "existing").is_empty());
    crate::game::tables::refill();
    assert_eq!(menu(&mut replay, "existing")[1..], first[1..]);
    replay.game.shutdown();
}

/// Loads, but the stacks together are past what an offer can hold, so
/// drawing it always stops.
fn too_big() -> String {
    let text = "x".repeat(5_000);
    let stack =
        |id: &str| format!(r#"{{"id":"{id}","components":{{"custom_data":{{"text":"{text}"}}}}}}"#);
    format!(
        r#"{{"wants":{},"gives":{}}}"#,
        stack("stick"),
        stack("apple")
    )
}

/// A set that draws `amount` of `trades` from the sequence `t:<sequence>`.
fn set(amount: usize, trades: &str, sequence: &str) -> String {
    format!(r#"{{"trades":[{trades}],"amount":{amount},"random_sequence":"t:{sequence}"}}"#)
}

fn world_with(files: &[(&str, String)], config: &str) -> Replay {
    let dir = tempfile::tempdir().unwrap();
    let mut files: Vec<_> = files
        .iter()
        .map(|(path, text)| (format!("data/{path}.json"), text.clone()))
        .collect();
    files.push(("data/t/villager_trade/big.json".into(), too_big()));
    put(dir.path(), "p", &files);
    let mut replay = Replay::open(dir, config);
    join(&mut replay);
    replay
}

#[test]
fn a_wandering_trader_stopped_at_its_last_set_leaves_the_others_undrawn() {
    if !alone() {
        return;
    }
    let part = |name, trades| {
        let path = format!("minecraft/trade_set/wandering_trader/{name}");
        (path, set(1, trades, name))
    };
    let sets = [
        part("buying", r#""farmer/1/wheat_emerald""#),
        part("uncommon", r#""farmer/1/wheat_emerald""#),
        part("common", r#""t:big""#),
    ];
    let files = sets
        .each_ref()
        .map(|(path, set)| (path.as_str(), set.clone()));
    let mut replay = world_with(&files, CONFIG);
    let state = |replay: &Replay| {
        ["t:buying", "t:uncommon", "t:common"].map(|id| replay.game.world.sequence(id).state())
    };
    let before = state(&replay);
    assert!(menu(&mut replay, "wandering").is_empty());
    assert_eq!(
        lines(&replay.chat()),
        ["These trades exceeded the server's limits."]
    );
    assert_eq!(state(&replay), before);
    replay.game.shutdown();
}

#[test]
fn a_jobless_villager_has_no_trade_draw_to_exhaust() {
    if !alone() {
        return;
    }
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), CONFIG);
    join(&mut replay);
    run(
        &mut replay,
        r#"summon villager 1 -60 0.5 {NoAI:1b,Tags:[first],Xp:10,"glowberry:pending_level":1b,Offers:{Recipes:[]},VillagerData:{profession:"minecraft:none",level:1,type:"minecraft:plains"}}"#,
    );
    replay.chat();
    assert!(menu(&mut replay, "saved").is_empty());
    assert!(lines(&replay.chat()).is_empty());
    replay.game.shutdown();
}

#[test]
fn a_level_that_stops_is_rewarded_once() {
    if !alone() {
        return;
    }
    let files = [(
        "minecraft/trade_set/farmer/level_2",
        set(1, r#""t:big""#, "level"),
    )];
    let mut replay = world_with(&files, CONFIG);
    assert!(!menu(&mut replay, "farmer").is_empty());
    let slot = replay.tagged("farmer");
    replay
        .game
        .entities
        .mob_mut(slot)
        .villager_mut()
        .unwrap()
        .xp = 10;
    let id = replay.game.entities.mob(slot).id;
    replay.act(Serverbound::Interact {
        entity_id: id,
        hand: Hand::Main,
        location: [0.; 3],
        secondary: false,
    });
    for rewarded in [true, false] {
        let menu = replay.game.players[0].open_container.as_mut().unwrap();
        menu.merchant_mut().unwrap().traded = vec![0];
        replay.game.finish_trades(0);
        assert_eq!(
            lines(&replay.chat()),
            ["These trades exceeded the server's limits."]
        );
        let mob = replay.game.entities.mob_mut(slot);
        let villager = mob.villager().unwrap();
        assert_eq!((villager.level, villager.pending_level), (1, true));
        assert_eq!(!mob.effects.clear(None).is_empty(), rewarded);
    }
    replay.game.shutdown();
}

#[test]
fn a_draw_that_stops_after_a_map_search_waits_for_another_click() {
    if !alone() {
        return;
    }
    let files = [
        (
            "minecraft/trade_set/cartographer/level_1",
            r##"{"trades":"#t:maps","amount":9,"random_sequence":"t:maps"}"##.to_owned(),
        ),
        (
            "t/tags/villager_trade/maps",
            r##"{"values":["#cartographer/level_2","t:big"]}"##.to_owned(),
        ),
    ];
    let mut replay = world_with(
        &files,
        r#"{"level-type": "minecraft:flat", "level-seed": "42"}"#,
    );
    run(
        &mut replay,
        r#"summon villager 1 -60 0.5 {NoAI:1b,Tags:[maps],VillagerData:{profession:"minecraft:cartographer",level:1,type:"minecraft:desert"}}"#,
    );
    let slot = replay.tagged("maps");
    // A click that draws the bad trade first has no map to wait for.
    for salt in 0.. {
        run(&mut replay, &format!("random reset t:maps {salt}"));
        assert!(replay.game.use_villager(0, slot, true));
        if !replay.game.trade_draws.is_empty() {
            break;
        }
    }
    replay.chat();
    // Everything runs on this thread, so the searches always take as long.
    let mut ticks = 0;
    while !replay.game.trade_draws.is_empty() {
        replay.tick();
        ticks += 1;
        assert!(ticks < 2_000, "the stopped draw started over");
    }
    assert_eq!(
        lines(&replay.chat()),
        ["These trades exceeded the server's limits."]
    );
    let villager = replay.game.entities.mob(slot).villager().unwrap();
    assert!(villager.offers.is_none());
    assert!(replay.game.players[0].open_container.is_none());
    replay.game.shutdown();
}

#[test]
fn map_searches_match_vanilla() {
    use super::super::super::replay::{component, shown, translation_key};
    let Some(path) = std::env::var_os("GLOWBERRY_MAP_SEARCH") else {
        return;
    };
    if !alone() {
        return;
    }
    let root = Path::new(&path);
    let dir = tempfile::tempdir().unwrap();
    copy(&root.join("packs/maps"), &dir.path().join("datapacks"));
    let mut replay = Replay::open(dir, r#"{"level-type":"minecraft:flat","level-seed":"42"}"#);
    join(&mut replay);
    let trace = std::fs::read_to_string(root.join("maps.tsv")).unwrap();
    let mut replies = Vec::new();
    let mut compared = 0;
    for row in trace.lines() {
        match row.split('\t').collect::<Vec<_>>().as_slice() {
            ["do" | "command", command] => replies = replay.run(command),
            ["reply", body, _] => {
                compared += 1;
                let expected = component(&hex(body)).unwrap();
                let actual = replies.remove(0);
                let (key, args) = translation_key(&expected).unwrap();
                if key == "commands.data.storage.query" {
                    let (ours, values) = translation_key(&actual).unwrap();
                    assert_eq!(ours, key);
                    assert_eq!(
                        shown(&plain(&values[1])).unwrap(),
                        shown(&plain(&args[1])).unwrap()
                    );
                } else {
                    assert_eq!(plain(&actual), plain(&expected));
                }
            }
            ["offers", label, body] => {
                compared += 1;
                assert_eq!(menu(&mut replay, label), hex(body), "{label}");
            }
            _ => {}
        }
    }
    if compared == 0 {
        crate::checks::incomplete_recording("no map search comparisons in maps.tsv");
    }
    replay.game.shutdown();
}
