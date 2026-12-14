use super::*;
use crate::game::entity_chunks::tests::{join_probe, open_game};
use serde_json::{Value, json};

#[test]
fn saved_dates_and_unknown_content_survive_changes() {
    let mut doc = json!({
        "DataVersion":glowberry_data::WORLD_VERSION,
        "example:other":{"criteria":{"unknown":"2022-07-01 12:00:00 +0100"},"done":true},
        "minecraft:story/root":{"criteria":{"crafting_table":"2023-01-03 02:01:00 -0330","custom":"old"},"done":true},
        "minecraft:adventure/kill_all_mobs":{"criteria":{"minecraft:zombie":"2024-02-29 00:00:00 +0545"},"done":false}
    });
    let mut saved = Saved::decode(Ok(Some(doc.to_string().as_bytes())));
    let read = |s: &Saved| serde_json::from_slice::<Value>(&s.encode().unwrap()).unwrap();
    assert_eq!(read(&saved), doc);
    let i = tree::find("minecraft:story/root").unwrap();
    assert!(saved.set(tree::get(i).criteria().start, None));
    doc["minecraft:story/root"]["criteria"]
        .as_object_mut()
        .unwrap()
        .remove("crafting_table");
    doc["minecraft:story/root"]["done"] = false.into();
    assert_eq!(read(&saved), doc);
    assert!(Saved::decode(Ok(Some(b"{"))).encode().is_none());
}

#[test]
fn compact_progress() {
    let mut progress = Progress::new(Saved::default());
    let bytes = |p: &Progress| {
        size_of::<Progress>()
            + size_of::<Box<Progress>>()
            + p.saved.heap()
            + tree::count().div_ceil(64) * 16
            + p.changed.capacity() * size_of::<u16>()
    };
    let empty = bytes(&progress);
    let mut recipes = 0;
    let date = Date::now();
    for i in 0..tree::count() as u16 {
        let a = tree::get(i);
        if a.id().starts_with("minecraft:recipes/") && a.parent().is_some() {
            for group in a.requirements() {
                progress.saved.set(group[0], Some(date));
            }
            assert!(progress.saved.done(i));
            recipes += 1;
        }
    }
    let full = bytes(&progress);
    println!("Advancement state in bytes: empty {empty}, {recipes} recipe unlocks {full}");
    assert!(empty <= 1536 && full <= 20 * 1024);
}

#[test]
fn rewards_only_on_completion_and_tab_requires_visible_root() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _packets = join_probe(&mut game, [0.5, -60., 0.5]);
    let player = &game.players[0];
    game.shared
        .admin
        .write()
        .unwrap()
        .op(player.uuid, player.name.clone());
    let command = "advancement grant @s only adventure/overoverkill";
    game.select_tab(0, Some("minecraft:adventure/root"));
    assert!(game.players[0].progress.tab.is_none());
    commands::execute(&mut game, 0, command);
    commands::execute(&mut game, 0, command);
    game.tick_advancements(0, false);
    assert_eq!(game.players[0].experience.total, 50);
    game.select_tab(0, Some("minecraft:adventure/root"));
    assert_eq!(
        game.players[0].progress.tab,
        tree::find("minecraft:adventure/root")
    );
    commands::execute(
        &mut game,
        0,
        "advancement revoke @s only adventure/overoverkill",
    );
    game.tick_advancements(0, false);
    assert!(game.players[0].progress.tab.is_none());
    commands::execute(&mut game, 0, command);
    assert_eq!(game.players[0].experience.total, 100);
    game.shutdown();
}

use crate::world::chunk::ChunkPos;
use glowberry_data::{SyncedRegistry, packets::play::clientbound};
use glowberry_protocol::{
    Reader,
    item::{ComponentPatch, ItemStack, StackCodec},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

// Compare the two encoders independently of map order, the wall clock and
// vertical layout (siblings change places across runs of the vanilla JVM).
#[derive(Debug, PartialEq)]
struct Node {
    parent: Option<String>,
    display: Option<(i32, i32, u32, Option<String>)>,
    requires: Vec<Vec<String>>,
    telemetry: bool,
    depth: f32,
}
#[derive(Debug, PartialEq)]
struct Update {
    reset: bool,
    added: BTreeMap<String, Node>,
    removed: BTreeSet<String>,
    progress: BTreeMap<String, BTreeMap<String, bool>>,
    show: bool,
}

fn update(bytes: &[u8]) -> Update {
    let mut r = Reader::new(bytes);
    let string = |r: &mut Reader<'_>| r.string(32767).unwrap().to_owned();
    let reset = r.bool().unwrap();
    let mut added = BTreeMap::new();
    for _ in 0..r.varint().unwrap() {
        let id = string(&mut r);
        let parent = r.bool().unwrap().then(|| string(&mut r));
        let display = r.bool().unwrap().then(|| {
            let mut tail = r.bytes(r.remaining()).unwrap();
            for _ in 0..2 {
                glowberry_nbt::read_network_slice(&mut tail, glowberry_nbt::Limits::network())
                    .unwrap();
            }
            r = Reader::new(tail);
            let icon = r.varint().unwrap();
            assert_eq!(r.varint().unwrap(), 1);
            ComponentPatch::decode(&mut r, StackCodec::Trusted).unwrap();
            let frame = r.varint().unwrap();
            let flags = u32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap());
            let background = (flags & 1 != 0).then(|| string(&mut r));
            (icon, frame, flags, background)
        });
        let requires = (0..r.varint().unwrap())
            .map(|_| (0..r.varint().unwrap()).map(|_| string(&mut r)).collect())
            .collect();
        let telemetry = r.bool().unwrap();
        let depth = r.f32().unwrap();
        assert!(r.f32().unwrap().is_finite());
        added.insert(
            id,
            Node {
                parent,
                display,
                requires,
                telemetry,
                depth,
            },
        );
    }
    let removed = (0..r.varint().unwrap()).map(|_| string(&mut r)).collect();
    let mut progress = BTreeMap::new();
    for _ in 0..r.varint().unwrap() {
        let id = string(&mut r);
        let mut criteria = BTreeMap::new();
        for _ in 0..r.varint().unwrap() {
            let name = string(&mut r);
            let done = r.bool().unwrap();
            if done {
                assert!(r.i64().unwrap() > 0);
            }
            criteria.insert(name, done);
        }
        progress.insert(id, criteria);
    }
    let show = r.bool().unwrap();
    assert_eq!(r.remaining(), 0);
    Update {
        reset,
        added,
        removed,
        progress,
        show,
    }
}

fn check_step(packets: &mut crate::net::OutboundReceiver, trace: &str, step: &str) {
    let rows = || {
        trace
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .filter_map(|(k, v)| (k == step).then_some(v))
    };
    let mut expected = rows()
        .filter_map(|v| v.strip_prefix("update\t"))
        .map(|hex| {
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect::<Vec<_>>();
            update(&bytes)
        });
    let keys = [
        "chat.type.advancement.task",
        "chat.type.advancement.goal",
        "chat.type.advancement.challenge",
    ];
    let mut chat = [0; 3];
    while let Ok(bytes) = packets.try_recv() {
        let mut r = Reader::new(&bytes);
        match r.varint().unwrap() {
            clientbound::SYSTEM_CHAT => {
                for (i, key) in keys.iter().enumerate() {
                    chat[i] += usize::from(bytes.windows(key.len()).any(|s| s == key.as_bytes()));
                }
            }
            clientbound::UPDATE_ADVANCEMENTS => {
                let got = update(r.bytes(r.remaining()).unwrap());
                let want = expected.next().unwrap_or_else(|| {
                    panic!(
                        "{step}: unexpected update {:?}",
                        got.progress.keys().take(5).collect::<Vec<_>>()
                    )
                });
                for id in want.added.keys().chain(got.added.keys()) {
                    assert_eq!(got.added.get(id), want.added.get(id), "{step}: added {id}");
                }
                for id in want.progress.keys().chain(got.progress.keys()) {
                    assert_eq!(
                        got.progress.get(id),
                        want.progress.get(id),
                        "{step}: progress {id}"
                    );
                }
                assert_eq!(got.removed, want.removed, "{step}: removed");
                assert_eq!(
                    (got.reset, got.show),
                    (want.reset, want.show),
                    "{step}: flags"
                );
            }
            _ => {}
        }
    }
    assert!(expected.next().is_none(), "{step}: missing update");
    assert_eq!(
        chat,
        keys.map(|k| rows()
            .filter(|s| s.starts_with("chat\t") && s.contains(k))
            .count()),
        "{step}: announcements"
    );
}

fn checked_save(dir: &Path, visit: &str, p: &Progress) -> Saved {
    let bytes = fs::read(dir.join(format!("{visit}.json"))).unwrap();
    let saved = Saved::decode(Ok(Some(&bytes)));
    let doc = |s: &Saved| serde_json::from_slice::<Value>(&s.encode().unwrap()).unwrap();
    assert_eq!(
        doc(&saved),
        serde_json::from_slice::<Value>(&bytes).unwrap()
    );
    let strip_dates = |mut doc: Value| {
        for v in doc.as_object_mut().unwrap().values_mut() {
            if let Some(c) = v.get_mut("criteria") {
                for date in c.as_object_mut().unwrap().values_mut() {
                    *date = Value::Null;
                }
            }
        }
        doc
    };
    assert_eq!(
        strip_dates(doc(&p.saved)),
        strip_dates(doc(&saved)),
        "{visit}"
    );
    saved
}

#[test]
fn vanilla_recording() {
    let Some(dir) = std::env::var_os("GLOWBERRY_ADVANCEMENT_PROBE") else {
        return;
    };
    let dir = Path::new(&dir);
    let world = tempfile::tempdir().unwrap();
    let mut game = open_game(world.path());
    let mut packets = join_probe(&mut game, [4.5, 140., 4.5]);
    let p = &game.players[0];
    game.shared
        .admin
        .write()
        .unwrap()
        .op(p.uuid, p.name.clone());
    let stack = |name| ItemStack::new(ItemId::from_name(name).unwrap(), 1, None);
    let planks = book_recipe("minecraft:oak_planks").unwrap();
    let scopes = [
        "only story/mine_stone",
        "from story/iron_tools",
        "until story/smelt_iron",
        "through story/obtain_armor",
        "only story/shiny_gear diamond_boots",
        "everything",
    ];
    let mut actions = vec![
        "kill".to_owned(),
        "desert".into(),
        "sleep".into(),
        "lightning".into(),
        "channel".into(),
    ];
    for scope in scopes {
        for verb in ["grant", "revoke"] {
            actions.push(format!("{verb} {scope}"));
        }
    }
    actions.extend(["restore".into(), "take".into()]);
    for visit in ["first", "restart"] {
        let trace = fs::read_to_string(dir.join(format!("{visit}.tsv"))).unwrap();
        check_step(&mut packets, &trace, "join");
        for step in ["biome", "log", "craft"]
            .into_iter()
            .chain(actions.iter().map(String::as_str))
        {
            match step {
                "biome" | "desert" => {
                    let biome = if step == "biome" {
                        "minecraft:plains"
                    } else {
                        "minecraft:desert"
                    };
                    let id = SyncedRegistry::get("minecraft:worldgen/biome")
                        .unwrap()
                        .id_of(biome)
                        .unwrap();
                    game.world
                        .add_test_chunk(ChunkPos { x: 0, z: 0 }, id as u16);
                    game.trigger(0, "minecraft:location", Event::default());
                }
                "log" => game.players[0].inventory.set_slot(36, stack("oak_log")),
                "craft" => game.players[0]
                    .inventory
                    .set_slot(36, stack("crafting_table")),
                "kill" => game.trigger(
                    0,
                    "minecraft:player_killed_entity",
                    Event {
                        entity: Some("minecraft:zombie"),
                        ..Default::default()
                    },
                ),
                "sleep" => game.trigger(0, "minecraft:slept_in_bed", Event::default()),
                "lightning" => game.trigger(
                    0,
                    "minecraft:lightning_strike",
                    Event {
                        entity: Some("minecraft:villager"),
                        position: Some([10.5, 140., 7.5]),
                        count: Some(0),
                        ..Default::default()
                    },
                ),
                "channel" => game.trigger(
                    0,
                    "minecraft:channeled_lightning",
                    Event {
                        victims: &["minecraft:villager"],
                        ..Default::default()
                    },
                ),
                "restore" => {
                    commands::execute(&mut game, 0, "advancement grant @s only story/root");
                    commands::execute(&mut game, 0, "recipe take @s oak_planks");
                    commands::execute(&mut game, 0, "recipe give @s oak_planks");
                }
                "take" => commands::execute(&mut game, 0, "recipe take @s oak_planks"),
                command => {
                    let (verb, scope) = command.split_once(' ').unwrap();
                    commands::execute(&mut game, 0, &format!("advancement {verb} @s {scope}"));
                }
            }
            game.tick_advancements(0, false);
            check_step(&mut packets, &trace, step);
            if step == "log" {
                assert_eq!(
                    game.players[0].inventory.recipe_book().knows(planks),
                    visit == "first"
                );
                if visit == "restart" {
                    break;
                }
            }
        }
        let saved = checked_save(dir, visit, &game.players[0].progress);
        if visit == "first" {
            *game.players[0].progress = Progress::new(saved);
            game.tick_advancements(0, true);
        }
    }
    game.shutdown();
}

#[test]
fn disconnect_queues_progress_before_the_next_login() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _first = join_probe(&mut game, [0.5, -60., 0.5]);
    let player = &mut game.players[0];
    let uuid = player.uuid;
    let conn = player.conn;
    let name = player.name.clone();
    player.inventory.set_slot(
        36,
        ItemStack::new(ItemId::from_name("diamond").unwrap(), 1, None),
    );
    let challenge = tree::find("minecraft:adventure/overoverkill").unwrap();
    game.change_advancement(0, challenge, None, true);
    game.leave(conn, None);

    let (out, _second) = crate::net::play_channel();
    game.begin_join(crate::game::Joining {
        conn: conn + 1,
        ip: std::net::Ipv4Addr::LOCALHOST.into(),
        uuid,
        name,
        properties: Vec::new(),
        client: Default::default(),
        out,
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while game.players.is_empty() {
        assert!(Instant::now() < deadline, "waiting for player IO");
        std::thread::sleep(Duration::from_millis(1));
        game.world.tick();
        game.finish_joins();
    }
    let saved = Saved::read(dir.path(), uuid.as_u128());
    assert!(saved.done(tree::find("minecraft:story/mine_diamond").unwrap()));
    assert!(game.players[0].progress.done(challenge));
    assert_eq!(game.players[0].experience.total, 50);
    game.shutdown();
}

#[test]
fn block_uses_check_the_removed_finish_and_the_added_charge() {
    use glowberry_data::{block, property::Direction};
    use glowberry_protocol::packets::block::{BlockHit, BlockPos, Hand, UseItemOn};
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let pos = BlockPos::new(8, 80, 8);
    game.world.add_test_chunk(ChunkPos::of_block(pos), 0);
    let _packets = join_probe(&mut game, [8.5, 80., 6.5]);
    game.players[0].awaiting_teleport = None;
    let click = |game: &mut Game, item: &str| {
        game.players[0].inventory.set_slot(
            36,
            ItemStack::new(ItemId::from_name(item).unwrap(), 1, None),
        );
        game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Main,
                sequence: 1,
                hit: BlockHit {
                    pos,
                    face: Direction::Up,
                    cursor: [0.5, 1., 0.5],
                    inside: false,
                    world_border: false,
                },
            },
        );
    };
    let done = |game: &Game, name: &str| game.players[0].progress.done(tree::find(name).unwrap());
    game.world.set_block(pos, block::COPPER_BLOCK);
    click(&mut game, "honeycomb");
    assert!(done(&game, "minecraft:husbandry/wax_on"));
    assert!(!done(&game, "minecraft:husbandry/wax_off"));
    click(&mut game, "iron_axe");
    assert!(done(&game, "minecraft:husbandry/wax_off"));
    game.world
        .set_block(pos, block::RESPAWN_ANCHOR.with_str("charges", "2").unwrap());
    click(&mut game, "glowstone");
    assert!(!done(&game, "minecraft:nether/charge_respawn_anchor"));
    click(&mut game, "glowstone");
    assert!(done(&game, "minecraft:nether/charge_respawn_anchor"));
    game.shutdown();
}
