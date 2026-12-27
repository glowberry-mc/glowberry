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
                if restart {
                    replay = replay.reopen(CONFIG);
                    join(&mut replay);
                    restart = false;
                }
                assert_eq!(menu(&mut replay, label), hex(body), "{label}");
            }
            ["refused", stage] => {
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
