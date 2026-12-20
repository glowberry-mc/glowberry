use super::*;
use glowberry_anvil::{Difficulty, RuleValue, gamerules::find_rule};
use glowberry_data::{
    block,
    packets::play::clientbound as out,
    property::{FACING, POWERED, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection},
};
use glowberry_nbt::{Compound, Limits, read_network_slice};
use glowberry_protocol::{Reader, packets::block::BlockPos};

fn collect_packets(rx: &mut OutboundReceiver, id: i32) -> Vec<bytes::Bytes> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|p| Reader::new(p).varint().unwrap() == id)
        .collect()
}

fn load_area(game: &mut Game) {
    for z in -1..=2 {
        for x in -1..=2 {
            entity_chunks::tests::load(game, ChunkPos { x, z });
        }
    }
}

fn drain(rx: &mut OutboundReceiver) {
    while rx.try_recv().is_ok() {}
}

fn chat_translations(rx: &mut OutboundReceiver) -> Vec<(String, Vec<String>)> {
    collect_packets(rx, out::SYSTEM_CHAT)
        .into_iter()
        .filter_map(|packet| {
            let mut r = Reader::new(&packet);
            let _id = r.varint().unwrap();
            let mut payload = r.bytes(r.remaining()).unwrap();
            let tag = read_network_slice(&mut payload, Limits::network()).ok()?;
            let comp = tag.as_compound()?;
            let key = comp.str("translate")?.to_owned();
            let with = comp
                .list("with")
                .map(|list| {
                    list.iter()
                        .map(|t| {
                            t.as_str()
                                .map(str::to_owned)
                                .or_else(|| t.as_int().map(|n| n.to_string()))
                                .or_else(|| {
                                    t.as_compound()
                                        .and_then(|c| c.str("translate").or_else(|| c.str("")))
                                        .map(str::to_owned)
                                })
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some((key, with))
        })
        .collect()
}

fn parse_game_rule_values(packet: &[u8]) -> std::collections::BTreeMap<String, String> {
    let mut r = Reader::new(packet);
    assert_eq!(r.varint().unwrap(), out::GAME_RULE_VALUES);
    let count = r.varint().unwrap() as usize;
    let mut map = std::collections::BTreeMap::new();
    for _ in 0..count {
        let key = r.string(256).unwrap().to_owned();
        let value = r.string(256).unwrap().to_owned();
        map.insert(key, value);
    }
    assert_eq!(r.remaining(), 0);
    map
}

#[test]
fn gamerule_packets_permissions_and_cross_dimension_updates() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    let mut carol = join_reader(&mut game, 3, "carol");

    // Alice is op level 2, Bob is op level 1 (parked in the Nether), Carol is non-op.
    {
        let mut admin = game.shared.admin.write().unwrap();
        admin.grant(game.players[0].uuid, "alice".into(), 2);
        admin.grant(game.players[1].uuid, "bob".into(), 1);
    }
    game.change_dimension(1, Dimension::Nether, [0., 70., 0.], None, false);
    game.enter(Dimension::Overworld);
    drain(&mut alice);
    drain(&mut bob);
    drain(&mut carol);

    // Non-op (Carol, index 1 in Overworld) and level-1 op (Bob, in Nether) get no values.
    game.handle_packet(
        1,
        play::Serverbound::ClientCommand(play::ClientCommand::RequestGameRules),
    );
    assert!(collect_packets(&mut carol, out::GAME_RULE_VALUES).is_empty());

    game.enter(Dimension::Nether);
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::RequestGameRules),
    );
    assert!(collect_packets(&mut bob, out::GAME_RULE_VALUES).is_empty());

    // Level-2 op (Alice) receives all 58 stock rules (max_minecart_speed is feature-gated).
    game.enter(Dimension::Overworld);
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::RequestGameRules),
    );
    let packets = collect_packets(&mut alice, out::GAME_RULE_VALUES);
    assert_eq!(packets.len(), 1);
    let values = parse_game_rule_values(&packets[0]);
    assert_eq!(values.len(), 58);
    assert!(!values.contains_key("minecraft:max_minecart_speed"));
    assert_eq!(
        values.get("minecraft:advance_time").map(String::as_str),
        Some("true")
    );

    // Non-op SetGameRule is ignored.
    game.handle_packet(
        1,
        play::Serverbound::SetGameRule(vec![("minecraft:keep_inventory".into(), "true".into())]),
    );
    assert!(
        !game
            .world
            .game_rules()
            .get_bool("minecraft:keep_inventory", false)
    );

    // Level-2 op SetGameRule applies valid entries, skips invalid ones, broadcasts
    // commands.gamerule.set to all ops (including level-1 Bob in the Nether) and
    // pushes reactive client updates across dimensions.
    drain(&mut alice);
    drain(&mut bob);
    drain(&mut carol);
    game.handle_packet(
        0,
        play::Serverbound::SetGameRule(vec![
            ("minecraft:reduced_debug_info".into(), "true".into()),
            ("minecraft:max_snow_accumulation_height".into(), "99".into()),
            ("limited_crafting".into(), "true".into()),
            ("minecraft:unknown_rule".into(), "true".into()),
        ]),
    );
    assert!(game.world.game_rules().reduced_debug_info());
    assert!(game.world.game_rules().limited_crafting());
    assert_eq!(
        game.world
            .game_rules()
            .get_int("minecraft:max_snow_accumulation_height", 1),
        1
    );

    // Check cross-dimension client updates on Bob (parked in the Nether).
    let mut bob_events = Vec::new();
    let mut bob_game_events = Vec::new();
    let mut bob_chats = Vec::new();
    while let Ok(pkt) = bob.try_recv() {
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            out::ENTITY_EVENT => {
                let eid = i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap());
                let ev = r.u8().unwrap();
                bob_events.push((eid, ev));
            }
            out::GAME_EVENT => {
                let kind = r.u8().unwrap();
                let param = r.f32().unwrap();
                bob_game_events.push((kind, param));
            }
            out::SYSTEM_CHAT => {
                let mut payload = r.bytes(r.remaining()).unwrap();
                let tag = read_network_slice(&mut payload, Limits::network()).unwrap();
                let comp = tag.as_compound().unwrap();
                bob_chats.push(comp.str("translate").unwrap().to_owned());
            }
            _ => {}
        }
    }
    assert!(bob_events.iter().any(|&(_, ev)| ev == 22));
    assert!(bob_game_events.contains(&(12, 1.0)));
    assert_eq!(
        bob_chats,
        ["commands.gamerule.set", "commands.gamerule.set"]
    );
    // Bob's recipe book in the Nether was updated too.
    assert!(
        game.all_players()
            .find(|p| p.name == "bob")
            .unwrap()
            .inventory
            .recipe_book()
            .limited
    );
    // Non-op Carol got the reactive packets but NOT the commands.gamerule.set chat.
    assert!(chat_translations(&mut carol).is_empty());

    // /gamerule supports both bare and namespaced forms, returns bare names in
    // feedback, returns numeric values for `execute store result`, and fails
    // with red commands.gamerule.not_set when setting a rule to its current value.
    drain(&mut alice);
    drain(&mut bob);
    commands::execute(&mut game, 0, "gamerule minecraft:advance_time");
    assert_eq!(
        chat_translations(&mut alice),
        [(
            "commands.gamerule.query".into(),
            vec!["advance_time".into(), "true".into()]
        )]
    );
    commands::execute(&mut game, 0, "scoreboard objectives add res dummy");
    commands::execute(
        &mut game,
        0,
        "execute store result score q_true res run gamerule advance_time",
    );
    commands::execute(
        &mut game,
        0,
        "execute store result score s_false res run gamerule minecraft:advance_time false",
    );
    commands::execute(
        &mut game,
        0,
        "execute store result score s_int res run gamerule random_tick_speed 7",
    );
    drain(&mut alice);
    drain(&mut bob);
    commands::execute(
        &mut game,
        0,
        "execute store result score same_res res run gamerule random_tick_speed 7",
    );
    commands::execute(
        &mut game,
        0,
        "execute store success score same_succ res run gamerule random_tick_speed 7",
    );
    // Same-value /gamerule fails with commands.gamerule.not_set and does not broadcast to ops.
    assert!(chat_translations(&mut bob).is_empty());
    let board = game.world.board();
    let obj = board.objective("res").unwrap();
    assert_eq!(board.score("q_true", obj).map(|s| s.value), Some(1));
    assert_eq!(board.score("s_false", obj).map(|s| s.value), Some(0));
    assert_eq!(board.score("s_int", obj).map(|s| s.value), Some(7));
    assert_eq!(board.score("same_res", obj).map(|s| s.value), Some(0));
    assert_eq!(board.score("same_succ", obj).map(|s| s.value), Some(0));

    // SetGameRule rejects leading '+' on integer values.
    drain(&mut alice);
    game.handle_packet(
        0,
        play::Serverbound::SetGameRule(vec![("minecraft:random_tick_speed".into(), "+5".into())]),
    );
    assert_eq!(
        game.world
            .game_rules()
            .get_int("minecraft:random_tick_speed", 3),
        7
    );
    assert!(chat_translations(&mut alice).is_empty());

    // Changing players_sleeping_percentage does not push a sleep status message.
    drain(&mut alice);
    game.apply_game_rule(
        find_rule("players_sleeping_percentage").unwrap(),
        RuleValue::Int(50),
    );
    assert!(chat_translations(&mut alice).is_empty());

    game.shutdown();
}

#[test]
fn command_block_output_and_log_admin_commands_on_minecart() {
    let (dir, mut game, mut alice) = joined_game();
    load_area(&mut game);
    let mut bob = join_reader(&mut game, 2, "bob");
    game.shared
        .admin
        .write()
        .unwrap()
        .grant(game.players[0].uuid, "alice".into(), 2);

    let rail = BlockPos::new(0, -60, 0);
    let base = BlockPos::new(0, -61, 0);
    game.world.set_block(base, block::REDSTONE_BLOCK);
    game.world
        .set_block(rail, block::ACTIVATOR_RAIL.with(POWERED, true).unwrap());

    let run_cart = |game: &mut Game, track_output: bool, cmd: &str| {
        game.entities.remove_where(|_, _| true);
        let nbt = Compound::new()
            .with("Command", cmd)
            .with("TrackOutput", track_output);
        let id = game.next_entity_id;
        game.next_entity_id += 1;
        let mut cart = crate::entity::cart::Cart::new(
            crate::entity::cart::Kind::Command,
            Uuid::new_v4().as_u128(),
            [0.5, -59.9375, 0.5],
        );
        cart.id = id;
        *cart.data_mut() = nbt;
        let slot = game.entities.add_cart(cart);
        for _ in 0..5 {
            game.tick_cart(slot);
        }
    };

    // Default: command_block_output=true, send_command_feedback=true, log_admin_commands=true.
    drain(&mut alice);
    drain(&mut bob);
    let log_path = dir.0.join("cbo.log");
    let subscriber = tracing_subscriber::fmt()
        .with_writer(std::fs::File::create(&log_path).unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tracing::callsite::rebuild_interest_cache();
        run_cart(&mut game, true, "time set 1000");

        // command_block_output=false suppresses both op chat and admin log.
        game.world.set_game_rule(
            find_rule("command_block_output").unwrap(),
            RuleValue::Bool(false),
        );
        run_cart(&mut game, true, "time set 2000");

        // Re-enable cbo, disable TrackOutput on cart -> silent.
        game.world.set_game_rule(
            find_rule("command_block_output").unwrap(),
            RuleValue::Bool(true),
        );
        run_cart(&mut game, false, "time set 3000");

        // Re-enable TrackOutput, disable log_admin_commands -> op chat yes, log no.
        game.world.set_game_rule(
            find_rule("log_admin_commands").unwrap(),
            RuleValue::Bool(false),
        );
        run_cart(&mut game, true, "time set 4000");
    });

    // Op Alice saw two chat.type.admin messages (1000 and 4000); non-op Bob saw none.
    let alice_msgs = chat_translations(&mut alice);
    assert_eq!(alice_msgs.len(), 2, "{alice_msgs:?}");
    assert!(alice_msgs.iter().all(|(k, _)| k == "chat.type.admin"));
    assert!(chat_translations(&mut bob).is_empty());

    // Console log recorded only 1000 (not 2000 because cbo=false, not 3000 because
    // TrackOutput=false, not 4000 because log_admin_commands=false).
    let log = std::fs::read_to_string(log_path).unwrap();
    assert!(log.contains("1000"), "{log}");
    assert!(!log.contains("2000"), "{log}");
    assert!(!log.contains("3000"), "{log}");
    assert!(!log.contains("4000"), "{log}");

    game.shutdown();
}

#[test]
fn projectiles_can_break_blocks_controls_chorus_flower_and_dripstone() {
    use crate::block::ProjectileKind;

    let (_dir, mut game, _alice) = joined_game();
    load_area(&mut game);
    let pos = BlockPos::new(10, -59, 10);
    let below = BlockPos::new(10, -60, 10);
    let above = BlockPos::new(10, -58, 10);
    let rule = find_rule("projectiles_can_break_blocks").unwrap();
    let dropped_items = |game: &Game| -> Vec<String> {
        game.entities
            .slots()
            .map(|s| game.entities.item(s).stack.item().name().to_owned())
            .collect()
    };

    // Chorus flower: broken by arrow when rule is true (dropping the flower),
    // intact with no drop when false.
    game.world.set_block(below, block::END_STONE);
    game.world.set_block(pos, block::CHORUS_FLOWER);
    game.world.set_game_rule(rule, RuleValue::Bool(false));
    game.hit_target_block(
        pos,
        [10.5, -58.5, 10.0],
        20,
        false,
        (ProjectileKind::Arrow, "minecraft:arrow", 0),
    );
    assert_eq!(game.world.block(pos).block(), block::CHORUS_FLOWER.block());
    assert!(dropped_items(&game).is_empty());

    game.world.set_game_rule(rule, RuleValue::Bool(true));
    game.hit_target_block(
        pos,
        [10.5, -58.5, 10.0],
        20,
        false,
        (ProjectileKind::Arrow, "minecraft:arrow", 0),
    );
    assert!(game.world.block(pos).data().is_air());
    assert_eq!(dropped_items(&game), ["minecraft:chorus_flower"]);

    // Pointed dripstone: broken by trident when true (dropping dripstone),
    // never by arrow, never when false.
    game.entities.remove_where(|_, _| true);
    let dripstone = block::POINTED_DRIPSTONE
        .with(VERTICAL_DIRECTION, VerticalDirection::Down)
        .unwrap()
        .with(THICKNESS, Thickness::Tip)
        .unwrap();
    game.world.set_block(above, block::STONE);
    game.world.set_block(pos, dripstone);
    game.hit_target_block(
        pos,
        [10.5, -58.5, 10.0],
        20,
        false,
        (ProjectileKind::Arrow, "minecraft:arrow", 0),
    );
    assert_eq!(
        game.world.block(pos).block(),
        block::POINTED_DRIPSTONE.block()
    );
    assert!(dropped_items(&game).is_empty());

    game.world.set_game_rule(rule, RuleValue::Bool(false));
    game.hit_target_block(
        pos,
        [10.5, -58.5, 10.0],
        20,
        false,
        (ProjectileKind::Trident, "minecraft:trident", 0),
    );
    assert_eq!(
        game.world.block(pos).block(),
        block::POINTED_DRIPSTONE.block()
    );
    assert!(dropped_items(&game).is_empty());

    game.world.set_game_rule(rule, RuleValue::Bool(true));
    game.hit_target_block(
        pos,
        [10.5, -58.5, 10.0],
        20,
        false,
        (ProjectileKind::Trident, "minecraft:trident", 0),
    );
    assert!(game.world.block(pos).data().is_air());
    assert_eq!(dropped_items(&game), ["minecraft:pointed_dripstone"]);

    // Decorated pot still honours the rule.
    game.world.set_block(
        pos,
        block::DECORATED_POT
            .with(FACING, glowberry_data::property::Direction::North)
            .unwrap(),
    );
    game.world.set_game_rule(rule, RuleValue::Bool(false));
    game.hit_target_block(
        pos,
        [10.5, -58.5, 10.0],
        20,
        false,
        (ProjectileKind::Arrow, "minecraft:arrow", 0),
    );
    assert_eq!(game.world.block(pos).block(), block::DECORATED_POT.block());

    game.shutdown();
}

fn run_anger_case(
    game: &mut Game,
    alice: &mut OutboundReceiver,
    bob: &mut OutboundReceiver,
    mob_name: &str,
    how: &str,
    ua: bool,
    forgive: bool,
) -> (bool, bool) {
    drain(alice);
    drain(bob);
    game.entities.remove_where(|_, _| true);
    game.world
        .set_game_rule(find_rule("universal_anger").unwrap(), RuleValue::Bool(ua));
    game.world.set_game_rule(
        find_rule("forgive_dead_players").unwrap(),
        RuleValue::Bool(forgive),
    );
    for (idx, pos, yaw) in [(0, [2.5, -60.0, 2.5], -90.0), (1, [6.5, -60.0, 2.5], 0.0)] {
        let p = &mut game.players[idx];
        p.game_mode = GameMode::Survival;
        p.vitals = Default::default();
        p.effects = Default::default();
        p.spawn_protection = 0;
        p.position = pos;
        p.yaw = yaw;
        p.pitch = 0.0;
        p.awaiting_teleport = None;
    }

    let y = if mob_name == "bee" { -59.5 } else { -60.0 };
    let full = format!("minecraft:{mob_name}");
    let slot = game
        .summon(
            &full,
            [3.5, y, 2.5],
            Compound::new().with("PersistenceRequired", true),
        )
        .unwrap();
    let mob_id = game.entities.mob(slot).id;
    let health_before = game.entities.mob(slot).health;
    game.players[0].tracking.insert(mob_id);
    game.handle_packet(0, play::Serverbound::Attack(mob_id));
    assert!(
        game.entities.mob(slot).health < health_before,
        "attack did not land on {mob_name}"
    );
    // Let a few ticks pass (as in a live server run) before A switches mode or dies.
    for _ in 0..4 {
        game.tick();
    }
    drain(alice);
    drain(bob);
    match how {
        "creative" => {
            game.set_game_mode(0, GameMode::Creative);
        }
        "dead" => {
            game.hurt_from(0, crate::vitals::DamageKind::GenericKill, f32::MAX, None);
            assert!(game.players[0].vitals.is_dead());
        }
        other => panic!("unexpected anger case mode: {other}"),
    }

    let mut bystander_hurt = false;
    game.players[1].vitals.health = 20.0;
    for _ in 0..100 {
        game.tick();
        if game.players[1].vitals.health < 19.5 {
            bystander_hurt = true;
            game.players[1].vitals.health = 20.0;
        }
    }
    drain(alice);
    drain(bob);

    if how == "dead" {
        game.handle_packet(
            0,
            play::Serverbound::ClientCommand(play::ClientCommand::Respawn),
        );
    }
    // Move bystander B far away and bring original attacker A back in survival.
    game.players[1].position = [6.5, -60.0, 40.5];
    game.players[1].awaiting_teleport = None;
    game.set_game_mode(0, GameMode::Survival);
    game.players[0].position = [2.5, -60.0, 2.5];
    game.players[0].awaiting_teleport = None;
    game.players[0].vitals = Default::default();
    game.players[0].effects = Default::default();
    game.players[0].spawn_protection = 0;
    if let Some(s) = game.entities.by_id(mob_id) {
        let before = game.entities.mob(s).pos;
        let mob = game.entities.mob_mut(s);
        mob.pos = [3.5, y, 2.5];
        mob.vel = [0.0; 3];
        mob.reset_navigation();
        game.entities.refile(s, before);
    }

    let mut angerer_hurt_later = false;
    for _ in 0..80 {
        game.tick();
        if game.players[0].vitals.health < 19.5 {
            angerer_hurt_later = true;
            game.players[0].vitals.health = 20.0;
        }
    }
    (bystander_hurt, angerer_hurt_later)
}

fn anger_arena() -> (TestWorld, Game, OutboundReceiver, OutboundReceiver) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-anger-{}", Uuid::new_v4())));
    let mut game = entity_chunks::tests::open_game_with_mobs(
        &dir.0,
        crate::entity::mob::MobRegistry::vanilla(),
        false,
    );
    let (out, alice) = play_channel();
    game.join(
        Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: Uuid::new_v4(),
            name: "alice".into(),
            properties: Vec::new(),
            client: ClientInformation::default(),
            out,
        },
        Ok(None),
    );
    for z in -1..=3 {
        for x in -1..=2 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    let bob = join_reader(&mut game, 2, "bob");
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(18_000);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.world
        .set_game_rule(find_rule("advance_time").unwrap(), RuleValue::Bool(false));
    game.world.set_game_rule(
        find_rule("advance_weather").unwrap(),
        RuleValue::Bool(false),
    );
    (dir, game, alice, bob)
}

#[test]
fn universal_anger_matches_vanilla_matrix() {
    let (_dir, mut game, mut alice, mut bob) = anger_arena();
    // Every row where vanilla's black-box recordings are deterministic across repeats.
    let cases = [
        // Bees: sting bystander in all three universal_anger=true cases; keep
        // anger across respawn when forgive_dead_players=false and ua=false.
        ("bee", "creative", false, true, false, false),
        ("bee", "creative", true, true, true, false),
        ("bee", "dead", false, true, false, false),
        ("bee", "dead", false, false, false, true),
        ("bee", "dead", true, true, true, false),
        ("bee", "dead", true, false, true, false),
        // Zombified piglins: switch to bystander in all three ua=true cases
        // (even with forgive_dead_players=true) and do not return to A after B leaves.
        ("zombified_piglin", "creative", false, true, false, false),
        ("zombified_piglin", "creative", true, true, true, false),
        ("zombified_piglin", "dead", false, true, false, false),
        ("zombified_piglin", "dead", false, false, false, true),
        ("zombified_piglin", "dead", true, true, true, false),
        ("zombified_piglin", "dead", true, false, true, false),
        // Wolves: forgive creative and dead players; switch to bystander under ua=true
        // and stay on B rather than returning to A once B leaves.
        ("wolf", "creative", false, true, false, false),
        ("wolf", "creative", true, true, true, false),
        ("wolf", "dead", false, true, false, false),
        ("wolf", "dead", false, false, false, true),
        ("wolf", "dead", true, false, true, false),
        // Endermen: do NOT switch to bystander on creative or dead/forgive=false;
        // stay on A when dead with forgive_dead_players=false even under ua=true.
        ("enderman", "creative", false, true, false, false),
        ("enderman", "creative", true, true, false, false),
        ("enderman", "dead", false, true, false, false),
        ("enderman", "dead", false, false, false, true),
        ("enderman", "dead", true, false, false, true),
        // Iron golems: forgive creative and dead players.
        ("iron_golem", "creative", false, true, false, false),
        ("iron_golem", "dead", false, true, false, false),
        ("iron_golem", "dead", false, false, false, true),
        ("iron_golem", "dead", true, true, false, false),
    ];
    for (mob, how, ua, forgive, exp_b, exp_a) in cases {
        let (got_b, got_a) = run_anger_case(&mut game, &mut alice, &mut bob, mob, how, ua, forgive);
        assert_eq!(
            (got_b, got_a),
            (exp_b, exp_a),
            "mob={mob} how={how} ua={ua} forgive={forgive}"
        );
    }
    game.shutdown();
}

/// Gated replay against a black-box vanilla `universal_anger` JSON recording
/// (e.g. `GLOWBERRY_ANGER_TRACE=/tmp/build/issue85/scratch/an-v.json`).
/// Replays every mob and case where all vanilla repeats agree.
#[test]
fn universal_anger_replays_vanilla_recording() {
    let Some(path) = std::env::var_os("GLOWBERRY_ANGER_TRACE") else {
        return;
    };
    let raw = std::fs::read_to_string(path).unwrap();
    let root: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let entries = root["universal_anger"]
        .as_object()
        .expect("universal_anger object");
    let mut grouped: std::collections::BTreeMap<String, Vec<(bool, bool)>> = Default::default();
    for (key, value) in entries {
        let base = key.split('#').next().unwrap().to_owned();
        if !value["attack_landed"].as_bool().unwrap_or(false) {
            continue;
        }
        let b = value["bystander_hurt"].as_bool().unwrap();
        let a = value["angerer_hurt_later"].as_bool().unwrap();
        grouped.entry(base).or_default().push((b, a));
    }
    let (_dir, mut game, mut alice, mut bob) = anger_arena();
    let mut checked = 0usize;
    for (case, outcomes) in grouped {
        let first = outcomes[0];
        if !outcomes.iter().all(|&o| o == first) {
            // Skip rows where vanilla's own repeats disagreed.
            continue;
        }
        let parts: Vec<&str> = case.split('/').collect();
        let mob = parts[0];
        let how = parts[1];
        let ua = parts[2] == "ua=true";
        let forgive = parts[3] == "forgive=true";
        let got = run_anger_case(&mut game, &mut alice, &mut bob, mob, how, ua, forgive);
        assert_eq!(got, first, "replay mismatch on {case}");
        checked += 1;
    }
    assert!(
        checked >= 25,
        "expected at least 25 agreed rows, got {checked}"
    );
    game.shutdown();
}

#[test]
fn locator_bar_toggle_untracks_and_retracks_waypoints() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    game.players[0].position = [0.5, -60.0, 0.5];
    game.players[1].position = [20.5, -60.0, 0.5];
    game.track_waypoints();
    drain(&mut alice);
    drain(&mut bob);

    let locator = find_rule("locator_bar").unwrap();
    game.apply_game_rule(locator, RuleValue::Bool(false));
    let off = collect_packets(&mut alice, out::WAYPOINT);
    assert!(
        off.iter().any(|p| {
            let mut r = Reader::new(p);
            let _ = r.varint().unwrap();
            r.varint().unwrap() == 1 // untrack
        }),
        "expected waypoint untrack when locator_bar is disabled"
    );

    drain(&mut alice);
    game.apply_game_rule(locator, RuleValue::Bool(true));
    let on = collect_packets(&mut alice, out::WAYPOINT);
    assert!(
        on.iter().any(|p| {
            let mut r = Reader::new(p);
            let _ = r.varint().unwrap();
            r.varint().unwrap() == 0 // track
        }),
        "expected waypoint track when locator_bar is re-enabled"
    );

    game.shutdown();
}

#[test]
fn command_fork_and_sequence_limits_and_trader_rule_toggle_live() {
    let (_dir, mut game, mut alice) = joined_game();
    load_area(&mut game);
    game.shared
        .admin
        .write()
        .unwrap()
        .grant(game.players[0].uuid, "alice".into(), 2);

    // Spawn 4 pigs and test max_command_forks and max_command_sequence_length.
    for i in 0..4 {
        game.summon("minecraft:pig", [f64::from(i), -60.0, 0.5], Compound::new())
            .unwrap();
    }
    commands::execute(&mut game, 0, "scoreboard objectives add cnt dummy");

    // Lower max_command_forks to 2: 4 pigs exceed the fork limit.
    game.world
        .set_game_rule(find_rule("max_command_forks").unwrap(), RuleValue::Int(2));
    drain(&mut alice);
    commands::execute(
        &mut game,
        0,
        "execute as @e[type=pig] run scoreboard players add forks cnt 1",
    );
    let obj = game.world.board().objective("cnt").unwrap();
    assert!(game.world.board().score("forks", obj).is_none());

    // Raise max_command_forks to 10, lower max_command_sequence_length to 2: only 2 run.
    game.world
        .set_game_rule(find_rule("max_command_forks").unwrap(), RuleValue::Int(10));
    game.world.set_game_rule(
        find_rule("max_command_sequence_length").unwrap(),
        RuleValue::Int(2),
    );
    commands::execute(
        &mut game,
        0,
        "execute as @e[type=pig] run scoreboard players add seq cnt 1",
    );
    let obj = game.world.board().objective("cnt").unwrap();
    assert_eq!(
        game.world.board().score("seq", obj).map(|s| s.value),
        Some(2)
    );

    // Raise max_command_sequence_length to 10: all 4 run.
    game.world.set_game_rule(
        find_rule("max_command_sequence_length").unwrap(),
        RuleValue::Int(10),
    );
    commands::execute(
        &mut game,
        0,
        "execute as @e[type=pig] run scoreboard players add seq_all cnt 1",
    );
    let obj = game.world.board().objective("cnt").unwrap();
    assert_eq!(
        game.world.board().score("seq_all", obj).map(|s| s.value),
        Some(4)
    );

    // spawn_wandering_traders=false prevents the trader clock from advancing on tick.
    game.world.set_game_rule(
        find_rule("spawn_wandering_traders").unwrap(),
        RuleValue::Bool(false),
    );
    let before = *game.world.trader_clock();
    game.tick();
    assert_eq!(*game.world.trader_clock(), before);

    game.world.set_game_rule(
        find_rule("spawn_wandering_traders").unwrap(),
        RuleValue::Bool(true),
    );
    game.tick();
    assert_ne!(*game.world.trader_clock(), before);

    game.shutdown();
}
