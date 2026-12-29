use super::*;
use crate::world::wait::Wait;
use crate::{
    entity::mob::{MobRegistry, vanilla::COW},
    game::entity_chunks::tests::{
        join_probe, open_game, open_game_on_threads, open_game_with_mobs,
    },
};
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
            if recipes == 100 {
                println!("100 recipe unlocks: {} bytes", bytes(&progress));
            }
        }
    }
    let full = bytes(&progress);
    println!("Advancement state in bytes: empty {empty}, {recipes} recipe unlocks {full}");
    assert!(empty <= 1536 && full <= 3328);
}

#[test]
fn rewards_only_on_completion_and_root_selection_survives_revocation() {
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
    game.select_tab(0, "minecraft:adventure/root");
    assert_eq!(
        game.players[0].progress.tab,
        tree::find("minecraft:adventure/root")
    );
    commands::execute(&mut game, 0, command);
    commands::execute(&mut game, 0, command);
    game.tick_advancements(0, false);
    assert_eq!(game.players[0].experience.total, 50);
    game.select_tab(0, "minecraft:adventure/root");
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
    assert_eq!(
        game.players[0].progress.tab,
        tree::find("minecraft:adventure/root")
    );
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
    let mut feedback = rows().filter_map(|row| row.strip_prefix("feedback\t"));
    let mut tabs = rows().filter_map(|row| row.strip_prefix("tab\t"));
    let mut book = Vec::new();
    while let Ok(bytes) = packets.try_recv() {
        let mut r = Reader::new(&bytes);
        match r.varint().unwrap() {
            clientbound::SELECT_ADVANCEMENTS_TAB => {
                let id = if r.bool().unwrap() {
                    r.string(32767).unwrap()
                } else {
                    "null"
                };
                assert_eq!(tabs.next(), Some(id), "{step}: selected tab");
                assert_eq!(r.remaining(), 0);
            }
            clientbound::RECIPE_BOOK_ADD => {
                use glowberry_data::recipe_book::BookDisplay;
                use glowberry_protocol::packets::inventory::BOOK_NOTIFY;
                for _ in 0..r.varint().unwrap() {
                    let before = r.remaining();
                    let id = r.varint().unwrap();
                    let entry = BookDisplay::get(id).unwrap().entry();
                    r.bytes(entry.len() - (before - r.remaining())).unwrap();
                    book.push((id, r.u8().unwrap() & BOOK_NOTIFY != 0));
                }
            }
            clientbound::SYSTEM_CHAT => {
                let message = glowberry_nbt::read_network(
                    r.bytes(r.remaining()).unwrap(),
                    glowberry_nbt::Limits::network(),
                )
                .unwrap();
                if let Some(obj) = message.as_compound()
                    && let Some(key) = obj.str("translate")
                    && key.starts_with("commands.advancement.")
                {
                    let count = obj
                        .list("with")
                        .and_then(|args| args.first())
                        .and_then(|n| n.as_int())
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    let row = format!("{key}\t{count}");
                    assert_eq!(feedback.next(), Some(row.as_str()), "{step}: feedback");
                }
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
    assert!(
        feedback.next().is_none(),
        "{step}: missing command feedback"
    );
    assert!(tabs.next().is_none(), "{step}: missing tab selection");
    let mut notifications: Vec<_> = rows()
        .filter_map(|row| row.strip_prefix("book\t"))
        .map(|row| {
            let (id, notify) = row.split_once('\t').unwrap();
            (id.parse::<i32>().unwrap(), notify.parse::<bool>().unwrap())
        })
        .collect();
    book.sort_unstable();
    notifications.sort_unstable();
    assert_eq!(book, notifications, "{step}: recipe notifications");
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

fn replay_crossbows(game: &mut Game, packets: &mut crate::net::OutboundReceiver, trace: &str) {
    use crate::{
        game::bows::tests::{enchanted, release, use_item},
        inventory::OFF_HAND,
    };
    use glowberry_protocol::packets::block::Hand;
    let mut check = |game: &mut Game, step: &str| {
        game.tick_advancements(0, false);
        check_step(packets, trace, step);
    };
    let origin = game.players[0].position;
    game.players[0].position = [8.5, 140., 2.5];
    game.players[0].awaiting_teleport = None;
    for (test, targets) in [
        ("multishot", &["phantom", "phantom", "pillager"][..]),
        ("piercing", &["phantom", "phantom"]),
        ("arbalistic", &["cow", "pig", "sheep", "zombie", "skeleton"]),
    ] {
        let multi = test == "multishot";
        let bow = if multi {
            enchanted("crossbow", "multishot", 1)
        } else {
            enchanted("crossbow", "piercing", 4)
        };
        let inv = &mut game.players[0].inventory;
        inv.set_slot(36, bow);
        inv.set_slot(
            OFF_HAND,
            ItemStack::new(ItemId::from_name("arrow").unwrap(), 1, None),
        );
        use_item(game, Hand::Main, 0.);
        release(game, 25);
        check(game, &format!("{test}-load"));
        use_item(game, Hand::Main, 0.);
        check(game, &format!("{test}-fire"));
        let arrows = game.entities.len();
        assert_eq!(arrows, if multi { 3 } else { 1 });
        for (i, name) in targets.iter().enumerate() {
            let offset = 2. * i as f64;
            let pos = if multi {
                [8.5 + offset, 141., 4.5]
            } else {
                [8.5, 141., 4.5 + offset]
            };
            let slot = game
                .summon(&format!("minecraft:{name}"), pos, Default::default())
                .unwrap();
            game.entities.mob_mut(slot).health = 1.;
        }
        for i in 0..arrows {
            let slot = game.entities.at(i);
            let arrow = game.entities.arrow_mut(slot);
            arrow.pos = [8.5 + 2. * i as f64, 141.3, 2.5];
            arrow.velocity = [0., 0., 3.15];
            for _ in 0..4 {
                game.tick_arrow(slot);
            }
        }
        check(game, &format!("{test}-hits"));
        game.entities.remove_where(|_, _| true);
    }
    game.players[0].position = origin;
    game.players[0].inventory.set_slot(36, ItemStack::EMPTY);
}

#[test]
fn vanilla_recording() {
    let Some(dir) = std::env::var_os("GLOWBERRY_ADVANCEMENT_PROBE") else {
        return;
    };
    let dir = Path::new(&dir);
    let world = tempfile::tempdir().unwrap();
    let mut mobs = MobRegistry::vanilla();
    // Only the type and a stationary hitbox matter here. Use the normal
    // registry for targets that don't have a simulation of their own yet.
    for name in ["minecraft:phantom", "minecraft:pillager"] {
        if mobs
            .get(glowberry_data::EntityTypeId::from_name(name).unwrap())
            .is_none()
        {
            mobs.register(name, &COW);
        }
    }
    let mut game = open_game_with_mobs(world.path(), mobs, true);
    let mut packets = join_probe(&mut game, [4.5, 140., 4.5]);
    let p = &game.players[0];
    game.shared
        .admin
        .write()
        .unwrap()
        .op(p.uuid, p.name.clone());
    let stack = |name| ItemStack::new(ItemId::from_name(name).unwrap(), 1, None);
    let planks = glowberry_data::recipe_book::book_recipe("minecraft:oak_planks").unwrap();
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
        let tabs = trace.contains("\ttab\t");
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
                    game.location_criteria(0);
                }
                "log" => game.players[0].inventory.set_slot(36, stack("oak_log")),
                "craft" => game.players[0]
                    .inventory
                    .set_slot(36, stack("crafting_table")),
                "kill" => game.dispatch(
                    0,
                    tree::for_kill("minecraft:zombie"),
                    Event {
                        entity: Some("minecraft:zombie"),
                        ..Default::default()
                    },
                ),
                "sleep" => game.trigger(0, "minecraft:slept_in_bed", Event::default()),
                "lightning" | "channel" => {
                    let villager = [3., 140., 7.];
                    let (at, cause) = if step == "lightning" {
                        game.summon("minecraft:villager", villager, Default::default())
                            .unwrap();
                        ([10.5, 140., 7.5], None)
                    } else {
                        (villager, Some(game.players[0].entity_id))
                    };
                    game.strike(at, false, cause);
                    while !game.bolts.is_empty() {
                        game.tick_lightning();
                    }
                }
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
            if step == "kill" && trace.contains("multishot-fire\t") {
                replay_crossbows(&mut game, &mut packets, &trace);
            }
            if tabs {
                let story = Some("minecraft:story/root");
                let adventure = Some("minecraft:adventure/root");
                let actions: &[(&str, Option<&str>)] = match step {
                    "log" => &[
                        ("open-story", story),
                        ("close", None),
                        ("reopen-story", story),
                        ("open-adventure-invisible", adventure),
                        ("open-nonroot", Some("minecraft:story/mine_stone")),
                    ],
                    "channel" => &[("open-adventure", adventure)],
                    "revoke everything" => &[("reopen-revoked", adventure)],
                    _ => &[],
                };
                for &(step, id) in actions {
                    use glowberry_protocol::packets::play::Serverbound::SeenAdvancements;
                    game.handle_packet(0, SeenAdvancements(id.map(str::to_owned)));
                    game.tick_advancements(0, false);
                    check_step(&mut packets, &trace, step);
                }
            }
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
        if let Some(duration) = trace
            .lines()
            .find_map(|row| row.strip_prefix("spyglass\tduration\t"))
        {
            use glowberry_protocol::packets::block::{Hand, UseItem};
            let duration: u64 = duration.parse().unwrap();
            game.players[0].awaiting_teleport = None;
            game.players[0].inventory.set_slot(36, stack("spyglass"));
            game.use_equipped_item(
                0,
                UseItem {
                    hand: Hand::Main,
                    sequence: 1,
                    yaw: 0.,
                    pitch: 0.,
                },
            );
            game.ticks += duration - 1;
            game.tick_player_use(0);
            assert!(game.players[0].draw.is_some());
            game.ticks += 1;
            game.tick_player_use(0);
            assert!(game.players[0].draw.is_none());
            game.players[0]
                .inventory
                .set_slot(36, stack("crafting_table"));
        }
        let saved = checked_save(dir, visit, &game.players[0].progress);
        if visit == "first" {
            // The game test server restores the advancement file without a player file.
            *game.players[0].inventory.recipe_book_mut() = Default::default();
            *game.players[0].progress = Progress::new(saved);
            game.tick_advancements(0, true);
        }
    }
    game.shutdown();
}

#[test]
fn disconnect_queues_progress_before_the_next_login() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game_on_threads(dir.path());
    let _first = join_probe(&mut game, [0.5, -60., 0.5]);
    let player = &mut game.players[0];
    let uuid = player.uuid;
    let conn = player.conn;
    let name = player.name.clone();
    player.inventory.set_slot(
        36,
        ItemStack::new(ItemId::from_name("diamond").unwrap(), 1, None),
    );
    player.progress.nether_entry = Some([8.5, 140., 10.5]);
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
    let mut wait = Wait::new("the player's file");
    while game.players.is_empty() {
        wait.on_world(&game.world);
        game.world.tick();
        game.finish_joins();
    }
    let saved = Saved::read(dir.path(), uuid.as_u128());
    assert!(saved.done(tree::find("minecraft:story/mine_diamond").unwrap()));
    assert!(game.players[0].progress.done(challenge));
    assert_eq!(game.players[0].experience.total, 50);
    assert_eq!(
        game.players[0].progress.nether_entry,
        Some([8.5, 140., 10.5])
    );
    game.shutdown();
}

#[test]
fn effect_conditions_check_amplifier_remaining_ticks_and_particles() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _packets = join_probe(&mut game, [0.5, -60., 0.5]);
    let player = &game.players[0];
    game.shared
        .admin
        .write()
        .unwrap()
        .op(player.uuid, player.name.clone());
    commands::execute(&mut game, 0, "effect give @s speed 1 0");
    let matches = |test: Value| {
        let conditions = commands::json_to_nbt(&json!({"effects": {"minecraft:speed": test}}));
        Event::default().matches(&game, 0, conditions.as_compound())
    };
    assert!(matches(json!({
        "amplifier": 0, "duration": {"min": 20, "max": 20}, "ambient": false, "visible": true
    })));
    assert!(!matches(json!({"amplifier": {"min": 5}})));
    assert!(!matches(json!({"duration": {"max": 19}})));
    assert!(!matches(json!({"ambient": true})));
    assert!(!matches(json!({"visible": false})));
    game.shutdown();
}

#[test]
fn effect_removal_and_expiry_recheck_the_remaining_potions() {
    use crate::{
        effects::{Effect, EffectId},
        game::effects::Living,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _packets = join_probe(&mut game, [0.5, -60., 0.5]);
    let target = Living::Player(0);
    let potions = tree::find("minecraft:nether/all_potions").unwrap();
    let glowing = EffectId::named("minecraft:glowing").unwrap();
    for &name in EffectId::registry().entries {
        let id = EffectId::named(name).unwrap();
        if !id.instant() && id != glowing {
            game.add_effect(target, Effect::new(id, 100, 0, false));
        }
    }
    assert!(game.players[0].progress.done(potions));
    // Glowing is outside the required set. Both ways it can end should
    // notice the still-active potions after a command clears progress.
    for expire in [false, true] {
        assert!(game.add_effect(target, Effect::new(glowing, 1, 0, false)));
        assert!(game.change_advancement(0, potions, None, false));
        if expire {
            game.tick_player_effects(0);
        } else {
            assert!(game.clear_effects(target, Some(glowing)));
        }
        assert!(game.players[0].progress.done(potions));
    }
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

#[test]
fn action_criteria_match_vanilla() {
    use crate::entity::mob::vanilla::companions;
    use glowberry_block_updates::scheduled::TickStorage;
    use glowberry_data::block;
    use glowberry_data::{custom_stat, property::Direction, stat_type};
    use glowberry_protocol::packets::{
        block::{BlockHit, BlockPos, Hand, UseItemOn},
        play::GameMode,
    };

    use crate::packs::tests::{Server, alone};
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // Exercise the default namespace without a second, fully qualified listener.
    Server::write(
        &dir.path().join("datapacks/actions"),
        &[
            (
                "data/minecraft/advancement/adventure/crafters_crafting_crafters.json",
                r#"{"criteria":{"crafted":{"trigger":"minecraft:crafter_recipe_crafted","conditions":{"recipes":"crafter"}}}}"#,
            ),
            (
                "data/test/advancement/short.json",
                r#"{"criteria":{"crafted":{"trigger":"minecraft:recipe_crafted","conditions":{"recipes":"crafting_table"}}}}"#,
            ),
        ],
    );
    let mut game = open_game(dir.path());
    let pos = BlockPos::new(8, 140, 8);
    crate::game::entity_chunks::tests::load(&mut game, ChunkPos::of_block(pos));
    let _packets = join_probe(&mut game, [8.5, 140., 10.5]);
    game.players[0].awaiting_teleport = None;
    game.players[0].game_mode = GameMode::Survival;
    let stack = |name| ItemStack::new(ItemId::from_name(name).unwrap(), 1, None);
    game.players[0]
        .inventory
        .recipe_book_mut()
        .crafted("minecraft:crafting_table", &[]);
    game.menu_criteria(0);
    assert!(
        game.players[0]
            .progress
            .done(tree::find("test:short").unwrap())
    );

    let mut actual = Vec::new();
    game.world.set_block(pos, glowberry_data::block::JUKEBOX);
    for name in ["music_disc_cat", "music_disc_13", "air", "music_disc_13"] {
        game.players[0].inventory.set_slot(36, stack(name));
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
        let count = game.players[0]
            .statistics
            .get(stat_type::CUSTOM, custom_stat::PLAY_RECORD);
        actual.push(format!("record minecraft:{name} {count}"));
    }
    assert_eq!(actual.last().unwrap(), "record minecraft:music_disc_13 2");
    let wolf = game
        .summon(companions::WOLF, [8., 140., 10.], Default::default())
        .unwrap();
    let mob = game.entities.mob_mut(wolf);
    companions::tame(mob, game.players[0].uuid);
    mob.equip_loot("body", &stack("wolf_armor"));
    game.players[0].inventory.set_slot(36, stack("shears"));
    assert!(game.shear_gear(0, wolf, Hand::Main));
    game.tick();
    let done = game.players[0]
        .progress
        .done(tree::find("minecraft:husbandry/remove_wolf_armor").unwrap());
    assert!(done);
    actual.push(format!("shear {done}"));

    for x in -1..=1 {
        for z in -1..=1 {
            crate::game::entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    let award = tree::find("minecraft:adventure/crafters_crafting_crafters").unwrap();
    let chest = BlockPos::new(8, 140, 7);
    let craft = |game: &mut Game| {
        game.world.set_block(
            pos,
            block::CRAFTER.with_str("orientation", "north_up").unwrap(),
        );
        use crate::block_entity::{BlockEntityData, StorageBlockEntity, StorageKind};
        let mut crafter = StorageBlockEntity::new(StorageKind::Crafter);
        let grid = &mut crafter.items;
        for (i, cell) in grid.iter_mut().enumerate() {
            *cell = stack(match i {
                4 => "crafting_table",
                6 | 8 => "redstone",
                7 => "dropper",
                _ => "iron_ingot",
            });
        }
        game.world
            .set_block_entity(pos, BlockEntityData::Storage(crafter));
        game.world
            .schedule_block_tick(pos, block::CRAFTER.block(), 1);
        game.world.tick();
        game.run_scheduled_ticks();
        assert!(
            game.world
                .block_entity(pos)
                .unwrap()
                .as_storage()
                .unwrap()
                .items[0]
                .is_empty()
        );
        let done = game.players[0].progress.done(award);
        game.change_advancement(0, award, None, false);
        done
    };
    assert!(craft(&mut game));
    game.world.set_block(chest, block::CHEST);
    assert!(craft(&mut game));
    assert_eq!(
        game.world
            .block_entity(chest)
            .unwrap()
            .as_storage()
            .unwrap()
            .items[0]
            .item(),
        ItemId::from_name("crafter").unwrap()
    );
    if let Ok(path) = std::env::var("GLOWBERRY_ACTIONS") {
        let trace = std::fs::read_to_string(path).unwrap();
        for row in actual {
            assert!(trace.lines().any(|line| line == row), "{row}");
        }
        let mut cases = 0;
        for row in trace.lines().filter(|s| s.starts_with("craft ")) {
            let fields: Vec<_> = row.split_whitespace().collect();
            game.players[0].game_mode = match fields[1] {
                "SURVIVAL" => GameMode::Survival,
                "CREATIVE" => GameMode::Creative,
                "ADVENTURE" => GameMode::Adventure,
                "SPECTATOR" => GameMode::Spectator,
                _ => panic!("{row}"),
            };
            game.players[0].position = std::array::from_fn(|i| {
                [8.5, 140.5, 8.5][i] + fields[i + 2].parse::<f64>().unwrap()
            });
            assert_eq!(craft(&mut game), fields[5] == "true", "{row}");
            cases += 1;
        }
        assert!(cases > 0);
    }
    game.shutdown();
}

#[test]
fn action_criteria_match_vanilla_enchanting() {
    use crate::{
        container::ContainerKind,
        packs::tests::{Server, alone},
    };
    use glowberry_protocol::packets::block::BlockPos;
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    Server::write(
        &dir.path().join("datapacks/actions"),
        &[(
            "data/test/advancement/enchant.json",
            include_str!("../../../../../tools/advancement-probe/enchant.json"),
        )],
    );
    let mut game = open_game(dir.path());
    let pos = BlockPos::new(8, 140, 8);
    crate::game::entity_chunks::tests::load(&mut game, ChunkPos::of_block(pos));
    let _packets = join_probe(&mut game, [8.5, 140., 10.5]);
    game.world
        .set_block(pos, glowberry_data::block::ENCHANTING_TABLE);
    game.open_menu(0, pos);
    let player = &mut game.players[0];
    player.experience.level = 40;
    player.enchantment_seed = 42;
    let menu = player.open_container.as_mut().unwrap();
    let id = menu.id();
    let ContainerKind::Workstation(station) = &mut menu.kind else {
        panic!()
    };
    station.inputs[0] = ItemStack::new(ItemId::from_name("book").unwrap(), 1, None);
    station.inputs[1] = ItemStack::new(ItemId::from_name("lapis_lazuli").unwrap(), 3, None);
    game.workstation_button(0, id, 2);
    let done = game.players[0]
        .progress
        .done(tree::find("test:enchant").unwrap());
    assert_eq!(game.players[0].experience.level, 37);
    assert!(done);
    if let Ok(path) = std::env::var("GLOWBERRY_ACTIONS") {
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .any(|row| row == "enchant 1 minecraft:enchanted_book true")
        );
    }
    game.shutdown();
}

#[test]
fn action_criteria_match_vanilla_nether_death() {
    use crate::world::Dimension::{Nether, Overworld};
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let first = [8.5, 140., 10.5];
    let far = [10000.5, 140., 0.5];
    let inside = [1., 80., 1.];
    let _packets = join_probe(&mut game, first);
    let travel = tree::find("minecraft:nether/fast_travel").unwrap();
    let trace = std::env::var("GLOWBERRY_ACTIONS")
        .ok()
        .map(|path| std::fs::read_to_string(path).unwrap());
    for anchor in [false, true] {
        let start = if anchor { far } else { first };
        game.players[0].position = start;
        game.change_dimension(0, Nether, inside, None, false);
        game.players[0].vitals.health = 0.;
        game.finish_respawn(0, if anchor { Nether } else { Overworld }, inside, [0.; 2]);
        assert_eq!(game.players[0].progress.nether_entry, Some(start));
        assert!(!game.players[0].progress.done(travel));
        if !anchor {
            game.players[0].position = far;
            game.change_dimension(0, Nether, inside, None, false);
        }
        assert_eq!(game.players[0].progress.nether_entry, Some(far));
        game.change_dimension(0, Overworld, first, None, false);
        assert!(game.players[0].progress.nether_entry.is_none());
        assert!(game.players[0].progress.done(travel));
        if let Some(trace) = &trace {
            let saved = if anchor {
                "respawn minecraft:the_nether [10000.5d,140.0d,0.5d]"
            } else {
                "respawn minecraft:overworld [8.5d,140.0d,10.5d]"
            };
            assert!(trace.lines().any(|line| line == saved));
            assert!(
                trace
                    .lines()
                    .any(|line| line == format!("travel {anchor} true"))
            );
        }
        game.change_advancement(0, travel, None, false);
    }
    game.shutdown();
}
