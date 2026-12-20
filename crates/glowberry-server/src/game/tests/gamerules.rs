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
    // Position the player near the target block so the chunks stay loaded.
    game.players[0].position = [75.5, -55.0, -8.5];
    game.players[0].awaiting_teleport = None;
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

/// Vanilla black-box recordings (`wind.py`, `wc-v.json`, `rs/t2/vanilla.txt`)
/// show a wind charge breaking a chorus flower reacts to the struck block first
/// and keeps the flower's drop out of the wind burst: horizontal hits leave the
/// drop within 4 blocks and a downward hit lets the drop pop upward instead of
/// slamming it onto the base block.
#[test]
fn wind_charge_chorus_flower_drop_stays_near_block() {
    let (_dir, mut game, _out) = joined_game();
    load_area(&mut game);
    let rule = find_rule("projectiles_can_break_blocks").unwrap();
    let base = BlockPos::new(10, -60, 0);
    let flower = BlockPos::new(10, -59, 0);
    let origin = [10.5, -58.5, 0.5];
    let dist = |pos: [f64; 3]| {
        ((pos[0] - origin[0]).powi(2) + (pos[1] - origin[1]).powi(2) + (pos[2] - origin[2]).powi(2))
            .sqrt()
    };

    use glowberry_nbt::Tag;
    // With the rule enabled, 8 consecutive runs keep the chorus_flower drop within 4 blocks.
    game.world.set_game_rule(rule, RuleValue::Bool(true));
    for run in 0..8 {
        game.entities.remove_where(|_, _| true);
        game.world.set_block(base, block::END_STONE);
        game.world.set_block(flower, block::CHORUS_FLOWER);
        let nbt = Compound::new().with(
            "Motion",
            vec![Tag::Double(0.0), Tag::Double(0.05), Tag::Double(1.5)],
        );
        game.summon("minecraft:wind_charge", [10.5, -58.5, -2.5], nbt)
            .unwrap();
        for _ in 0..30 {
            game.tick();
        }
        assert!(
            game.world.block(flower).data().is_air(),
            "run {run}: flower was not broken"
        );
        let drops: Vec<_> = game
            .entities
            .slots()
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .map(|s| {
                let item = game.entities.item(s);
                (item.stack.item().name().to_owned(), item.pos)
            })
            .collect();
        assert_eq!(drops.len(), 1, "run {run}: expected 1 drop, got {drops:?}");
        assert_eq!(drops[0].0, "minecraft:chorus_flower");
        let d = dist(drops[0].1);
        assert!(
            d <= 4.0,
            "run {run}: chorus_flower flung to {:?} (distance {d:.2} > 4.0)",
            drops[0].1
        );
    }

    // Downward wind charge (as in `wind_chorus`): the drop pops upward rather
    // than being pushed onto the end stone at y = -59.0.
    for run in 0..8 {
        game.entities.remove_where(|_, _| true);
        game.world.set_block(base, block::END_STONE);
        game.world.set_block(flower, block::CHORUS_FLOWER);
        let nbt = Compound::new().with(
            "Motion",
            vec![Tag::Double(0.0), Tag::Double(-1.5), Tag::Double(0.0)],
        );
        game.summon("minecraft:wind_charge", [10.5, -56.5, 0.5], nbt)
            .unwrap();
        // Tick 1 moves into the flower and breaks it; tick 2 lets the drop rise.
        game.tick();
        game.tick();
        assert!(game.world.block(flower).data().is_air());
        let y = game
            .entities
            .slots()
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .map(|s| game.entities.item(s).pos[1])
            .next()
            .expect("expected chorus_flower drop");
        assert!(
            y > -58.8,
            "run {run}: downward wind burst pushed drop down to y={y:.3}"
        );
    }

    // With the rule disabled, a wind charge leaves the chorus flower intact.
    game.entities.remove_where(|_, _| true);
    game.world.set_game_rule(rule, RuleValue::Bool(false));
    game.world.set_block(base, block::END_STONE);
    game.world.set_block(flower, block::CHORUS_FLOWER);
    let nbt = Compound::new().with(
        "Motion",
        vec![Tag::Double(0.0), Tag::Double(0.05), Tag::Double(1.5)],
    );
    game.summon("minecraft:wind_charge", [10.5, -58.5, -2.5], nbt)
        .unwrap();
    for _ in 0..30 {
        game.tick();
    }
    assert_eq!(
        game.world.block(flower).block(),
        block::CHORUS_FLOWER.block()
    );
    assert_eq!(
        game.entities
            .slots()
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .count(),
        0
    );

    game.shutdown();
}

struct AngerArena {
    _dir: TestWorld,
    game: Game,
    alice: OutboundReceiver,
    bob: OutboundReceiver,
}

impl AngerArena {
    fn open() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-anger-{}", Uuid::new_v4())));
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
        Self {
            _dir: dir,
            game,
            alice,
            bob,
        }
    }

    fn run(
        &mut self,
        mob_name: &str,
        how: &str,
        ua: bool,
        forgive: bool,
        delay_ticks: usize,
    ) -> Option<(bool, bool)> {
        if !matches!(how, "creative" | "spectator" | "dead" | "blink") {
            return None;
        }
        let game = &mut self.game;
        drain(&mut self.alice);
        drain(&mut self.bob);
        game.entities.remove_where(|_, _| true);
        game.world
            .set_game_rule(find_rule("universal_anger").unwrap(), RuleValue::Bool(ua));
        game.world.set_game_rule(
            find_rule("forgive_dead_players").unwrap(),
            RuleValue::Bool(forgive),
        );
        let alice_x = if mob_name == "bee" { 2.0 } else { 2.5 };
        for (idx, pos, yaw) in [
            (0, [alice_x, -60.0, 2.5], -90.0),
            (1, [6.5, -60.0, 2.5], 0.0),
        ] {
            let p = &mut game.players[idx];
            p.game_mode = GameMode::Survival;
            p.vitals = Default::default();
            p.effects = Default::default();
            p.spawn_protection = 0;
            p.keep_alive_pending = None;
            p.keep_alive_sent = std::time::Instant::now();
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
        // Advance one tick so the mob's spawn tick (`ticks == 0`) has already
        // passed before the attack, matching live server timing.
        game.tick();
        let health_before = game.entities.mob(slot).health;
        game.players[0].tracking.insert(mob_id);
        game.handle_packet(0, play::Serverbound::Attack(mob_id));
        assert!(
            game.entities.mob(slot).health < health_before,
            "attack did not land on {mob_name}"
        );
        for _ in 0..delay_ticks {
            game.tick();
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        if how == "blink" {
            game.players[1].position = [6.5, -60.0, 40.5];
            game.players[1].awaiting_teleport = None;
            game.set_game_mode(0, GameMode::Creative);
            for _ in 0..10 {
                game.tick();
            }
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
            return Some((false, angerer_hurt_later));
        }
        match how {
            "creative" => {
                game.set_game_mode(0, GameMode::Creative);
            }
            "spectator" => {
                game.set_game_mode(0, GameMode::Spectator);
            }
            "dead" => {
                game.hurt_from(0, crate::vitals::DamageKind::GenericKill, f32::MAX, None);
                assert!(game.players[0].vitals.is_dead());
            }
            _ => unreachable!(),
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
        drain(&mut self.alice);
        drain(&mut self.bob);

        if how == "dead" {
            game.handle_packet(
                0,
                play::Serverbound::ClientCommand(play::ClientCommand::Respawn),
            );
            game.run_travels();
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
        Some((bystander_hurt, angerer_hurt_later))
    }

    fn bind_state(&mut self, mob_name: &str, ua: bool, k: usize) -> &'static str {
        let game = &mut self.game;
        game.entities.remove_where(|_, _| true);
        game.world
            .set_game_rule(find_rule("universal_anger").unwrap(), RuleValue::Bool(ua));
        let alice_x = if mob_name == "bee" { 2.0 } else { 2.5 };
        for (idx, pos, yaw) in [
            (0, [alice_x, -60.0, 2.5], -90.0),
            (1, [6.5, -60.0, 2.5], 0.0),
        ] {
            let p = &mut game.players[idx];
            p.game_mode = GameMode::Survival;
            p.vitals = Default::default();
            p.effects = Default::default();
            p.spawn_protection = 0;
            p.keep_alive_pending = None;
            p.keep_alive_sent = std::time::Instant::now();
            p.position = pos;
            p.yaw = yaw;
            p.pitch = 0.0;
            p.awaiting_teleport = None;
            let id = p.entity_id;
            p.effects.add(
                id,
                crate::effects::Effect::new(
                    crate::effects::EffectId::named("minecraft:resistance").unwrap(),
                    2400,
                    2,
                    false,
                ),
            );
        }
        let y = if mob_name == "bee" { -59.5 } else { -60.0 };
        let slot = game
            .summon(
                &format!("minecraft:{mob_name}"),
                [3.5, y, 2.5],
                Compound::new().with("PersistenceRequired", true),
            )
            .unwrap();
        let mob_id = game.entities.mob(slot).id;
        for _ in 0..10 {
            game.tick();
        }
        if let Some(s) = game.entities.by_id(mob_id) {
            let before = game.entities.mob(s).pos;
            let mob = game.entities.mob_mut(s);
            mob.pos = [3.5, y, 2.5];
            mob.vel = [0.0; 3];
            game.entities.refile(s, before);
        }
        game.players[0].tracking.insert(mob_id);
        let hp = game.entities.mob(slot).health;
        game.handle_packet(0, play::Serverbound::Attack(mob_id));
        assert!(
            game.entities.mob(slot).health < hp,
            "attack did not land on {mob_name}"
        );
        for _ in 0..k {
            game.tick();
            game.players[0].vitals.health = 20.0;
            game.players[1].vitals.health = 20.0;
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        let a = game.players[0].uuid.as_u128();
        let b = game.players[1].uuid.as_u128();
        match game
            .entities
            .by_id(mob_id)
            .map(|s| crate::entity::mob::anger(game.entities.mob(s)))
        {
            None => "gone",
            Some(None) => "calm",
            Some(Some(st)) => match st.target {
                None => "unbound",
                Some(t) if t == a => "A",
                Some(t) if t == b => "B",
                Some(_) => "other",
            },
        }
    }

    fn shutdown(self) {
        self.game.shutdown();
    }
}

#[test]
fn universal_anger_matches_vanilla_matrix() {
    let mut arena = AngerArena::open();
    // Deterministic matrix switching right after the first goal update (2 ticks
    // after the hit), when anger has activated (bound to A if `ua = false`,
    // unbound if `ua = true`) and before any 1-in-5 scan can rebind it.
    for mob in ["bee", "zombified_piglin", "wolf", "enderman", "iron_golem"] {
        let cases = [
            ("creative", false, true, false, false),
            ("creative", true, true, true, false),
            ("spectator", false, true, false, false),
            ("spectator", true, true, true, false),
            ("dead", false, true, false, false),
            ("dead", false, false, false, true),
            ("dead", true, true, true, false),
            ("dead", true, false, true, false),
            ("blink", false, true, false, false),
        ];
        for (how, ua, forgive, exp_b, exp_a) in cases {
            let got = arena.run(mob, how, ua, forgive, 2).unwrap();
            assert_eq!(
                got,
                (exp_b, exp_a),
                "mob={mob} how={how} ua={ua} forgive={forgive}"
            );
        }
    }
    arena.shutdown();
}

/// Tick-stepped vanilla recordings (`b1-v..b6-v`, n=600 for iron golem):
/// - Anger is not set at the hit (`k = 0` calm), activates on the mob's first
///   goal update (`k = 1` half calm / half active, `k = 2` all active).
/// - Under `universal_anger = true`, iron golems, wolves and zombified piglins
///   rebind 1-in-5 per 2-tick goal update starting one goal update after
///   activation (`delay = 1`: `k = 2` 0% bound, `k = 8` ~48.8% bound).
/// - Endermen bind at 8 to 9 ticks (`k = 7` 0%, `k = 8` ~50%, `k = 9` 100%).
#[test]
fn universal_anger_rates_match_vanilla() {
    let mut arena = AngerArena::open();

    // Anger is never set at k=0 and activates over k=1..=2 for both ua=false and ua=true.
    for mob in ["iron_golem", "wolf", "zombified_piglin", "bee", "enderman"] {
        for trial in 0..8u64 {
            arena.game.rng = crate::rng::Rng::seeded(trial * 53 + 11);
            assert_eq!(arena.bind_state(mob, true, 0), "calm", "{mob} ua=true k=0");
            assert_eq!(
                arena.bind_state(mob, false, 0),
                "calm",
                "{mob} ua=false k=0"
            );
        }
    }
    for mob in ["iron_golem", "wolf"] {
        let mut k1_bound = 0usize;
        for trial in 0..20u64 {
            arena.game.rng = crate::rng::Rng::seeded(trial * 71 + 3);
            match arena.bind_state(mob, false, 1) {
                "A" => k1_bound += 1,
                "calm" => {}
                other => panic!("{mob} ua=false k=1 unexpected {other}"),
            }
        }
        assert!(
            (6..=14).contains(&k1_bound),
            "{mob} ua=false k=1 bound {k1_bound}/20 expected ~10/20"
        );
        for trial in 0..20u64 {
            arena.game.rng = crate::rng::Rng::seeded(trial * 71 + 5);
            assert_eq!(arena.bind_state(mob, false, 2), "A", "{mob} ua=false k=2");
        }
    }

    // Fit 1-in-denom with `delay` goal updates across k = [2, 4, 8, 12, 16]
    // and verify (1-in-5, delay=1) beats its neighbours (1-in-4, 1-in-6, delay=0).
    let model = |k: usize, denom: f64, delay: usize| -> f64 {
        let p = 1.0 / denom;
        let mut out = 0.0;
        for ups in [k / 2, k.div_ceil(2)] {
            let scans = ups.saturating_sub(delay) as i32;
            out += 0.5 * (1.0 - (1.0 - p).powi(scans));
        }
        out.clamp(1e-9, 1.0 - 1e-9)
    };
    let log_likelihood = |counts: &[(usize, usize, usize)], denom: f64, delay: usize| -> f64 {
        counts
            .iter()
            .map(|&(k, bound, n)| {
                let q = model(k, denom, delay);
                bound as f64 * q.ln() + (n - bound) as f64 * (1.0 - q).ln()
            })
            .sum()
    };

    for (mob, per_k) in [
        ("iron_golem", 200usize),
        ("wolf", 120usize),
        ("zombified_piglin", 120usize),
    ] {
        let mut counts = Vec::new();
        for k in [2usize, 4, 8, 12, 16] {
            let mut bound = 0usize;
            for trial in 0..per_k {
                arena.game.rng =
                    crate::rng::Rng::seeded((trial as u64 + 1) * 7_919 + k as u64 * 17);
                let state = arena.bind_state(mob, true, k);
                if k == 2 {
                    assert_eq!(state, "unbound", "{mob} k=2 must stay unbound");
                }
                if matches!(state, "A" | "B" | "other") {
                    bound += 1;
                }
            }
            counts.push((k, bound, per_k));
        }
        let ll_best = log_likelihood(&counts, 5.0, 1);
        for (denom, delay) in [(4.0, 1), (6.0, 1), (5.0, 0)] {
            let ll_alt = log_likelihood(&counts, denom, delay);
            assert!(
                ll_best > ll_alt,
                "{mob}: expected 1-in-5 delay=1 ({ll_best:.2}) to beat 1-in-{denom} delay={delay} ({ll_alt:.2}); counts={counts:?}"
            );
        }
    }

    // Enderman under universal_anger: unbound through k=7, ~half bound at k=8,
    // 100% bound from k=9 onwards (vanilla: k7 0/20, k8 13/30, k9 30/30, k10 30/30).
    for k in [2usize, 4, 6, 7] {
        for trial in 0..20u64 {
            arena.game.rng = crate::rng::Rng::seeded(trial * 37 + k as u64);
            assert_eq!(
                arena.bind_state("enderman", true, k),
                "unbound",
                "enderman k={k}"
            );
        }
    }
    let mut k8_bound = 0usize;
    for trial in 0..60u64 {
        arena.game.rng = crate::rng::Rng::seeded(trial * 1_009 + 7);
        match arena.bind_state("enderman", true, 8) {
            "A" | "B" => k8_bound += 1,
            "unbound" => {}
            other => panic!("enderman k=8 unexpected {other}"),
        }
    }
    assert!(
        (20..=40).contains(&k8_bound),
        "enderman k=8 bound {k8_bound}/60 expected ~30/60"
    );
    for k in [9usize, 10] {
        for trial in 0..30u64 {
            arena.game.rng = crate::rng::Rng::seeded(trial * 131 + k as u64);
            let state = arena.bind_state("enderman", true, k);
            assert!(
                matches!(state, "A" | "B"),
                "enderman k={k} must be bound, got {state}"
            );
        }
    }

    // End-to-end bystander switch checks matching those binding windows.
    for (how, forgive) in [("creative", true), ("dead", true), ("dead", false)] {
        let mut bystander_hits = 0usize;
        for seed in 1..=40u64 {
            arena.game.rng = crate::rng::Rng::seeded(seed * 7919 + 17);
            let (got_b, got_a) = arena.run("iron_golem", how, true, forgive, 8).unwrap();
            if got_b {
                bystander_hits += 1;
                assert!(!got_a, "golem bound to B should not return to A");
            } else if how == "dead" && !forgive {
                assert!(got_a, "bound-to-A golem with forgive=false must keep A");
            } else {
                assert!(!got_a, "forgiven golem must not hurt A later");
            }
        }
        assert!(
            (10..=30).contains(&bystander_hits),
            "iron_golem {how}/forgive={forgive} bystander rate {bystander_hits}/40 outside ~51% band at k=8"
        );
    }
    assert_eq!(
        arena.run("enderman", "creative", true, true, 5).unwrap(),
        (true, false),
        "enderman unbound at k=5 turns on B"
    );
    assert_eq!(
        arena.run("enderman", "creative", true, true, 10).unwrap(),
        (false, false),
        "enderman bound to A at k=10 is forgiven"
    );
    assert_eq!(
        arena.run("enderman", "dead", true, false, 10).unwrap(),
        (false, true),
        "enderman bound to A at k=10 keeps A when forgive_dead_players=false"
    );

    arena.shutdown();
}

/// Settled iron golems keep main's 10-tick scan for villager reputation and
/// hostile targets (never slowed by the 1-in-5 `universal_anger` roll).
#[test]
fn iron_golem_village_defence_stays_prompt() {
    use glowberry_nbt::Tag;
    let mut arena = AngerArena::open();
    for case in ["player", "zombie"] {
        let mut hits_at_20 = 0usize;
        for trial in 0..20u64 {
            let game = &mut arena.game;
            game.rng = crate::rng::Rng::seeded(trial * 4_321 + 19);
            game.entities.remove_where(|_, _| true);
            for (idx, pos) in [(0, [2.5, -60.0, 60.5]), (1, [40.5, -60.0, 60.5])] {
                let p = &mut game.players[idx];
                p.game_mode = GameMode::Survival;
                p.vitals = Default::default();
                p.effects = Default::default();
                p.spawn_protection = 0;
                p.keep_alive_pending = None;
                p.keep_alive_sent = std::time::Instant::now();
                p.position = pos;
                p.awaiting_teleport = None;
            }
            let golem = game
                .summon("minecraft:iron_golem", [3.5, -60.0, 2.5], Compound::new())
                .unwrap();
            let gid = game.entities.mob(golem).id;
            if case == "player" {
                let target: Tag =
                    crate::entity::saved::uuid_words(game.players[0].uuid.as_u128()).into();
                let gossip = Compound::new()
                    .with("Type", "major_negative")
                    .with("Target", target)
                    .with("Value", 100i32);
                let villager = Compound::new()
                    .with("NoAI", true)
                    .with("PersistenceRequired", true)
                    .with("Gossips", vec![Tag::from(gossip)]);
                game.summon("minecraft:villager", [3.5, -60.0, 7.5], villager)
                    .unwrap();
            }
            for _ in 0..16 {
                game.tick();
            }
            if let Some(s) = game.entities.by_id(gid) {
                let before = game.entities.mob(s).pos;
                let mob = game.entities.mob_mut(s);
                mob.pos = [3.5, -60.0, 2.5];
                mob.vel = [0.0; 3];
                game.entities.refile(s, before);
            }
            let zid = if case == "zombie" {
                let z = game
                    .summon(
                        "minecraft:zombie",
                        [6.5, -60.0, 2.5],
                        Compound::new()
                            .with("NoAI", true)
                            .with("PersistenceRequired", true),
                    )
                    .unwrap();
                Some(game.entities.mob(z).id)
            } else {
                game.players[0].position = [6.5, -60.0, 2.5];
                None
            };
            let mut hit = false;
            for _ in 0..20 {
                game.tick();
                hit |= match zid {
                    Some(id) => game
                        .entities
                        .by_id(id)
                        .is_none_or(|s| game.entities.mob(s).health < 19.9),
                    None => game.players[0].vitals.health < 19.9,
                };
            }
            if hit {
                hits_at_20 += 1;
            }
            drain(&mut arena.alice);
            drain(&mut arena.bob);
        }
        assert_eq!(
            hits_at_20, 20,
            "iron_golem defence against {case} should hit 20/20 by tick 20"
        );
    }
    arena.shutdown();
}

/// Gated replay against a black-box vanilla `universal_anger` JSON recording
/// produced by `tools/admin-probe/anger.py` (pass `GLOWBERRY_ANGER_TRACE=<path>`).
/// Replays every agreed `ua=false` row deterministically and verifies every
/// agreed `ua=true` outcome is produced within the hit-to-switch window.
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
    let mut arena = AngerArena::open();
    let mut checked = 0usize;
    for (case, outcomes) in grouped {
        let first = outcomes[0];
        if !outcomes.iter().all(|&o| o == first) {
            // Skip rows where vanilla's own repeats disagreed.
            continue;
        }
        let parts: Vec<&str> = case.split('/').collect();
        if parts.len() < 4 {
            continue;
        }
        let mob = parts[0];
        let how = parts[1];
        let ua = parts[2] == "ua=true";
        let forgive = parts[3] == "forgive=true";
        let Some(immediate) = arena.run(mob, how, ua, forgive, 2) else {
            continue;
        };
        if !ua {
            assert_eq!(immediate, first, "replay mismatch on {case}");
        } else {
            // Under universal_anger, switching at k=2 (after anger activates,
            // before any 1-in-5 scan) always turns on B, while a longer delay
            // lets the mob bind to A first (matching vanilla rows where the
            // mob bound during the live wait).
            assert_eq!(
                immediate,
                (true, false),
                "immediate ua=true should turn on bystander for {case}"
            );
            if first != immediate {
                let late = (0..12)
                    .map(|seed| {
                        arena.game.rng = crate::rng::Rng::seeded(seed * 97 + 3);
                        arena.run(mob, how, ua, forgive, 20).unwrap()
                    })
                    .any(|got| got == first);
                assert!(
                    late,
                    "replay mismatch on {case}: vanilla={first:?} unreachable in Glowberry"
                );
            }
        }
        checked += 1;
    }
    assert!(
        checked >= 15,
        "expected at least 15 agreed rows, got {checked}"
    );
    arena.shutdown();
}

impl AngerArena {
    /// Hits `m1` with a pack mate `m2` three blocks away under `universal_anger = false`
    /// and returns `(m1_tick, m2_tick)`: the first tick after the hit on which each mob
    /// both binds `angry_at` to the attacker and sets `goal_target` to the attacker.
    fn pack_alert_ticks(
        &mut self,
        mob_name: &str,
        mate_first: bool,
        extra_tick: bool,
    ) -> (usize, usize) {
        let game = &mut self.game;
        game.entities.remove_where(|_, _| true);
        game.world.set_game_rule(
            find_rule("universal_anger").unwrap(),
            RuleValue::Bool(false),
        );
        for (idx, pos, yaw) in [(0, [1.5, -60.0, 2.5], -90.0), (1, [6.5, -60.0, 2.5], 0.0)] {
            let p = &mut game.players[idx];
            p.game_mode = GameMode::Survival;
            p.vitals = Default::default();
            p.effects = Default::default();
            p.spawn_protection = 0;
            p.keep_alive_pending = None;
            p.keep_alive_sent = std::time::Instant::now();
            p.position = pos;
            p.yaw = yaw;
            p.pitch = 0.0;
            p.awaiting_teleport = None;
            let id = p.entity_id;
            p.effects.add(
                id,
                crate::effects::Effect::new(
                    crate::effects::EffectId::named("minecraft:resistance").unwrap(),
                    1200,
                    4,
                    false,
                ),
            );
        }
        let y = if mob_name == "bee" { -59.5 } else { -60.0 };
        let full = format!("minecraft:{mob_name}");
        let nbt = || Compound::new().with("PersistenceRequired", true);
        let (m1, m2) = if mate_first {
            let m2 = game.summon(&full, [3.5, y, 5.5], nbt()).unwrap();
            let m1 = game.summon(&full, [3.5, y, 2.5], nbt()).unwrap();
            (m1, m2)
        } else {
            let m1 = game.summon(&full, [3.5, y, 2.5], nbt()).unwrap();
            let m2 = game.summon(&full, [3.5, y, 5.5], nbt()).unwrap();
            (m1, m2)
        };
        let m1_id = game.entities.mob(m1).id;
        let m2_id = game.entities.mob(m2).id;
        for _ in 0..(1 + usize::from(extra_tick)) {
            game.tick();
        }
        let m1_slot = game.entities.by_id(m1_id).unwrap();
        let before_health = game.entities.mob(m1_slot).health;
        game.players[0].tracking.insert(m1_id);
        game.handle_packet(0, play::Serverbound::Attack(m1_id));
        assert!(
            game.entities.mob(m1_slot).health < before_health,
            "attack did not land on {mob_name}"
        );
        let attacker_uuid = game.players[0].uuid.as_u128();
        let attacker_id = game.players[0].entity_id;
        let active = |game: &Game, eid: i32| -> bool {
            let Some(slot) = game.entities.by_id(eid) else {
                return false;
            };
            let mob = game.entities.mob(slot);
            crate::entity::mob::anger(mob).is_some_and(|a| a.target == Some(attacker_uuid))
                && mob.goal_target == attacker_id
        };
        assert!(
            !active(game, m1_id) && !active(game, m2_id),
            "{mob_name} must remain calm at tick 0 before goal update"
        );
        let mut first = [None, None];
        for tick in 1..=6 {
            game.tick();
            if first[0].is_none() && active(game, m1_id) {
                first[0] = Some(tick);
            }
            if first[1].is_none() && active(game, m2_id) {
                first[1] = Some(tick);
            }
            if first[0].is_some() && first[1].is_some() {
                break;
            }
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        (
            first[0].unwrap_or_else(|| panic!("{mob_name} victim never activated")),
            first[1].unwrap_or_else(|| panic!("{mob_name} mate never activated")),
        )
    }
}

/// Alerted wolves, zombified piglins and bees must bind `angry_at` and set
/// `goal_target` on the exact same tick as the mob that was hit, regardless of
/// entity-id goal-update parity or tick order.
#[test]
fn pack_alert_same_tick_for_wolves_piglins_and_bees() {
    let mut arena = AngerArena::open();
    for mob in ["wolf", "zombified_piglin", "bee"] {
        let mut saw_t1 = false;
        let mut saw_t2 = false;
        for mate_first in [false, true] {
            for extra_tick in [false, true] {
                let (m1_tick, m2_tick) = arena.pack_alert_ticks(mob, mate_first, extra_tick);
                assert!(
                    matches!(m1_tick, 1 | 2),
                    "{mob} victim activated at unexpected tick {m1_tick}"
                );
                assert_eq!(
                    m2_tick, m1_tick,
                    "{mob} pack mate activated on tick {m2_tick}, victim on tick {m1_tick} \
                     (mate_first={mate_first}, extra_tick={extra_tick})"
                );
                saw_t1 |= m1_tick == 1;
                saw_t2 |= m1_tick == 2;
            }
        }
        assert!(
            saw_t1 && saw_t2,
            "{mob} should cover both t1 and t2 activation parities"
        );
    }
    arena.shutdown();
}

/// Gated replay against black-box vanilla tick-stepped pack-alert JSON
/// recordings produced by `tools/admin-probe/anger.py` (pass
/// `GLOWBERRY_PACK_ALERT_TRACE=<path[:path...]>`). Verifies that every
/// recorded vanilla trial alerts its pack mate on the exact same tick as the
/// victim (16/16 in vanilla) and that Glowberry matches on both summon orders
/// and both activation parities.
#[test]
fn pack_alert_replays_vanilla_recording() {
    let Some(paths) = std::env::var_os("GLOWBERRY_PACK_ALERT_TRACE") else {
        return;
    };
    let mut expected_lag: std::collections::BTreeMap<String, Vec<isize>> = Default::default();
    for path in std::env::split_paths(&paths) {
        let raw = std::fs::read_to_string(&path).unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap();
        for row in rows {
            if !row["landed"].as_bool().unwrap_or(false)
                || !row["pack"].as_bool().unwrap_or(false)
                || row["ua"].as_str() != Some("false")
            {
                continue;
            }
            let mob = row["mob"].as_str().unwrap().to_owned();
            let steps = row["steps"].as_array().unwrap();
            let first = |tag: &str| {
                steps.iter().enumerate().find_map(|(t, step)| {
                    let entry = &step[tag];
                    (entry["anger"].as_str() == Some("A") && entry["target"].as_str() == Some("A"))
                        .then_some(t)
                })
            };
            let m1 = first("m1").expect("vanilla m1 must activate");
            let m2 = first("m2").expect("vanilla m2 must activate");
            assert!(
                matches!(m1, 1 | 2),
                "unexpected vanilla activation tick {m1} for {mob}"
            );
            expected_lag
                .entry(mob)
                .or_default()
                .push(m2 as isize - m1 as isize);
        }
    }
    assert!(
        !expected_lag.is_empty(),
        "no pack-alert rows found in GLOWBERRY_PACK_ALERT_TRACE"
    );
    let mut arena = AngerArena::open();
    for (mob, lags) in expected_lag {
        assert!(
            lags.iter().all(|&lag| lag == 0),
            "vanilla {mob} expected same-tick pack alert, got lags {lags:?}"
        );
        for mate_first in [false, true] {
            for extra_tick in [false, true] {
                let (m1, m2) = arena.pack_alert_ticks(&mob, mate_first, extra_tick);
                assert_eq!(
                    m2 as isize - m1 as isize,
                    0,
                    "{mob} pack alert lag mismatch (victim={m1}, mate={m2}, \
                     mate_first={mate_first}, extra_tick={extra_tick})"
                );
            }
        }
    }
    arena.shutdown();
}

/// An egg breaking a chorus flower must spawn the chorus flower item before
/// any hatched chick (matching vanilla's 7/7 spawn order), whereas a wind
/// charge still defers the drop so its burst does not fling the broken item.
#[test]
fn egg_hatching_on_chorus_flower_drops_item_before_chick() {
    use glowberry_nbt::Tag;
    let (_dir, mut game, mut alice) = joined_game();
    load_area(&mut game);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.players[0].position = [8.5, -55.0, 0.5];
    game.world
        .set_block(BlockPos::new(8, -60, 8), block::END_STONE);

    let mut hatches = 0usize;
    for seed in 0..64u64 {
        game.rng = crate::rng::Rng::seeded(seed * 997 + 13);
        game.entities.remove_where(|_, _| true);
        game.world
            .set_block(BlockPos::new(8, -59, 8), block::CHORUS_FLOWER);
        let motion = vec![Tag::Double(0.0), Tag::Double(-1.5), Tag::Double(0.0)];
        game.summon(
            "minecraft:egg",
            [8.5, -56.5, 8.5],
            Compound::new().with("Motion", motion),
        )
        .unwrap();
        for _ in 0..10 {
            game.tick();
            if game.world.block(BlockPos::new(8, -59, 8)) == block::AIR {
                break;
            }
        }
        assert_eq!(
            game.world.block(BlockPos::new(8, -59, 8)),
            block::AIR,
            "egg should break chorus flower on seed {seed}"
        );
        let item_ids: Vec<i32> = game
            .entities
            .slots()
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .map(|s| game.entities.item(s).id)
            .collect();
        assert_eq!(
            item_ids.len(),
            1,
            "expected one chorus flower drop on seed {seed}"
        );
        let chick_ids: Vec<i32> = game
            .entities
            .mob_slots()
            .filter(|&s| game.entities.mob(s).type_id.name() == "minecraft:chicken")
            .map(|s| game.entities.mob(s).id)
            .collect();
        if !chick_ids.is_empty() {
            hatches += 1;
            for cid in chick_ids {
                assert!(
                    item_ids[0] < cid,
                    "chorus flower drop (id {}) must spawn before chick (id {cid})",
                    item_ids[0]
                );
            }
        }
        drain(&mut alice);
    }
    assert!(
        hatches > 0,
        "expected at least one egg hatch across 64 seeds"
    );

    // Wind charge still defers the chorus flower drop past its burst so the
    // item is not flung away.
    game.entities.remove_where(|_, _| true);
    game.world
        .set_block(BlockPos::new(8, -59, 8), block::CHORUS_FLOWER);
    let motion = vec![Tag::Double(0.0), Tag::Double(-1.5), Tag::Double(0.0)];
    game.summon(
        "minecraft:wind_charge",
        [8.5, -56.5, 8.5],
        Compound::new().with("Motion", motion),
    )
    .unwrap();
    for _ in 0..10 {
        game.tick();
    }
    assert_eq!(game.world.block(BlockPos::new(8, -59, 8)), block::AIR);
    let items: Vec<[f64; 3]> = game
        .entities
        .slots()
        .filter(|s| s.pool() == crate::entity::ITEMS)
        .map(|s| game.entities.item(s).pos)
        .collect();
    assert_eq!(items.len(), 1, "wind charge must leave one chorus drop");
    let dx = (items[0][0] - 8.5).hypot(items[0][2] - 8.5);
    assert!(
        dx < 1.5 && items[0][1] < -57.0,
        "wind charge must not fling the chorus drop it broke loose: {:?}",
        items[0]
    );
    game.shutdown();
}

/// A custom/mod mob type carrying only `MobHooks::neutral = Some(NeutralAnger::DEFAULT)`
/// (no vanilla name check and no `on_hit` override) must anger from a player
/// hit, attack the attacker, forgive creative/dead targets, and switch to a
/// bystander under `universal_anger`.
#[test]
fn hook_only_neutral_mob_angers_from_hit() {
    use crate::entity::mob::{
        MobHooks, MobSounds, MobType, NeutralAnger, anger,
        hostile::{Despawn, Hostile, Melee, PlayerTargeting},
        navigation,
    };

    const TYPE: &str = "minecraft:goat";
    const PASSIVE_TYPE: &str = "minecraft:sheep";
    static HOOK_ONLY: MobType = MobType {
        attributes: &[(crate::entity::mob::Attribute::AttackDamage, 4.0)],
        translation: "entity.minecraft.goat",
        max_health: 20.0,
        width: 0.9,
        height: 1.3,
        eye_height: 1.1,
        speed: 0.25,
        navigation: &navigation::FARM_GROUND,
        follow_range: 16.0,
        breeding: None,
        panic_speed: 0.0,
        hostile: Some(Hostile {
            targeting: PlayerTargeting {
                search_interval: 5,
                unseen_updates: 30,
                disguise: None,
                min_range: 0.0,
            },
            despawn: Despawn::MONSTER,
            melee: Some(Melee {
                damage: 4.0,
                speed: 1.0,
                interval: 20,
                reach: 0.8,
                raise_arms_after: 0,
            }),
            ranged: None,
            burns_in_daylight: false,
            water_breathing: false,
            baby: None,
            armour: 0.0,
            experience: 0,
        }),
        natural_spawn: None,
        food: None,
        tempt_item: None,
        tempt_speed: 1.0,
        tracking_range: 64.0,
        fall_damage: true,
        descent_scale: None,
        appearance: None,
        voice: None,
        initial_state: [0; 5],
        sounds: &MobSounds {
            ambient: "",
            hurt: "",
            death: "",
            step: "",
        },
        riding: &crate::entity::riding::Riding::DEFAULT,
        hooks: MobHooks {
            neutral: Some(NeutralAnger::DEFAULT),
            ..MobHooks::DEFAULT
        },
    };
    static HOOK_ONLY_NO_HOSTILE: MobType = MobType {
        attributes: &[],
        translation: "entity.minecraft.sheep",
        max_health: 20.0,
        width: 0.9,
        height: 1.3,
        eye_height: 1.1,
        speed: 0.25,
        navigation: &navigation::FARM_GROUND,
        follow_range: 16.0,
        breeding: None,
        panic_speed: 0.0,
        hostile: None,
        natural_spawn: None,
        food: None,
        tempt_item: None,
        tempt_speed: 1.0,
        tracking_range: 64.0,
        fall_damage: true,
        descent_scale: None,
        appearance: None,
        voice: None,
        initial_state: [0; 5],
        sounds: &MobSounds {
            ambient: "",
            hurt: "",
            death: "",
            step: "",
        },
        riding: &crate::entity::riding::Riding::DEFAULT,
        hooks: MobHooks {
            neutral: Some(NeutralAnger::DEFAULT),
            ..MobHooks::DEFAULT
        },
    };

    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-hook-{}", Uuid::new_v4())));
    let mut registry = crate::entity::mob::MobRegistry::empty();
    registry.register(TYPE, &HOOK_ONLY);
    registry.register(PASSIVE_TYPE, &HOOK_ONLY_NO_HOSTILE);
    let mut game = entity_chunks::tests::open_game_with_mobs(&dir.0, registry, false);
    let (out, mut alice) = play_channel();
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
    for z in -1..=2 {
        for x in -1..=2 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    let mut bob = join_reader(&mut game, 2, "bob");
    game.world.set_difficulty(Difficulty::Normal);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].position = [2.5, -60.0, 2.5];
    game.players[0].yaw = -90.0;
    game.players[0].awaiting_teleport = None;
    game.players[0].spawn_protection = 0;
    game.players[1].game_mode = GameMode::Survival;
    game.players[1].position = [5.5, -60.0, 2.5];
    game.players[1].awaiting_teleport = None;
    game.players[1].spawn_protection = 0;

    let slot = game
        .summon(
            TYPE,
            [3.5, -60.0, 2.5],
            Compound::new().with("PersistenceRequired", true),
        )
        .unwrap();
    let mob_id = game.entities.mob(slot).id;

    // Unprovoked: stays calm and leaves Alice alone.
    for _ in 0..30 {
        game.tick();
    }
    assert!(anger(game.entities.mob(slot)).is_none());
    assert_eq!(game.players[0].vitals.health, 20.0);

    // Hit with universal_anger=false: bring goat back in range, then hit.
    let before = game.entities.mob(slot).pos;
    game.entities.mob_mut(slot).pos = [3.5, -60.0, 2.5];
    game.entities.mob_mut(slot).vel = [0.0; 3];
    game.entities.refile(slot, before);
    game.world.set_game_rule(
        find_rule("universal_anger").unwrap(),
        RuleValue::Bool(false),
    );
    game.players[0].tracking.insert(mob_id);
    let hp = game.entities.mob(slot).health;
    game.handle_packet(0, play::Serverbound::Attack(mob_id));
    assert!(
        game.entities.mob(slot).health < hp,
        "attack must land on goat"
    );
    assert!(
        anger(game.entities.mob(slot)).is_none(),
        "anger must not be set on the hit tick"
    );
    game.tick();
    game.tick();
    let state = anger(game.entities.mob(slot)).expect("hook-only mob must anger by k=2");
    assert_eq!(state.target, Some(game.players[0].uuid.as_u128()));
    let mut alice_hurt = false;
    for _ in 0..80 {
        game.tick();
        if game.players[0].vitals.health < 19.5 {
            alice_hurt = true;
            game.players[0].vitals.health = 20.0;
        }
    }
    assert!(alice_hurt, "angry hook-only mob should attack Alice");

    // Switching Alice to creative clears anger.
    game.set_game_mode(0, GameMode::Creative);
    game.tick();
    assert!(anger(game.entities.mob(slot)).is_none());

    // Hit with universal_anger=true, let anger activate at k=2, then go creative:
    // resets angry_at and turns on bystander Bob.
    game.set_game_mode(0, GameMode::Survival);
    game.players[0].position = [2.5, -60.0, 2.5];
    game.players[0].vitals = Default::default();
    game.players[1].vitals = Default::default();
    let before = game.entities.mob(slot).pos;
    game.entities.mob_mut(slot).pos = [3.5, -60.0, 2.5];
    game.entities.mob_mut(slot).health = 20.0;
    game.entities.refile(slot, before);
    game.world
        .set_game_rule(find_rule("universal_anger").unwrap(), RuleValue::Bool(true));
    game.handle_packet(0, play::Serverbound::Attack(mob_id));
    assert!(anger(game.entities.mob(slot)).is_none());
    game.tick();
    game.tick();
    let state = anger(game.entities.mob(slot)).expect("universal anger must set expiry by k=2");
    assert_eq!(state.target, None);
    game.set_game_mode(0, GameMode::Creative);
    let mut bob_hurt = false;
    for _ in 0..100 {
        game.tick();
        if game.players[1].vitals.health < 19.5 {
            bob_hurt = true;
            break;
        }
    }
    assert!(
        bob_hurt,
        "hook-only mob should switch to Bob under universal_anger"
    );

    // A neutral mod mob with `hostile: None` still runs the full anger state
    // machine (deferred activation, forgiveness and universal_anger expiry)
    // without attacking on its own.
    game.entities.remove_where(|_, _| true);
    game.set_game_mode(0, GameMode::Survival);
    game.players[0].position = [2.5, -60.0, 2.5];
    game.players[0].vitals = Default::default();
    let passive = game
        .summon(
            PASSIVE_TYPE,
            [3.5, -60.0, 2.5],
            Compound::new().with("PersistenceRequired", true),
        )
        .unwrap();
    let passive_id = game.entities.mob(passive).id;
    for _ in 0..4 {
        game.tick();
    }
    let before = game.entities.mob(passive).pos;
    game.entities.mob_mut(passive).pos = [3.5, -60.0, 2.5];
    game.entities.mob_mut(passive).vel = [0.0; 3];
    game.entities.refile(passive, before);
    game.players[0].tracking.insert(passive_id);
    game.world.set_game_rule(
        find_rule("universal_anger").unwrap(),
        RuleValue::Bool(false),
    );
    game.handle_packet(0, play::Serverbound::Attack(passive_id));
    assert!(anger(game.entities.mob(passive)).is_none());
    game.tick();
    game.tick();
    assert_eq!(
        anger(game.entities.mob(passive)).map(|s| s.target),
        Some(Some(game.players[0].uuid.as_u128()))
    );
    game.set_game_mode(0, GameMode::Creative);
    game.tick();
    assert!(anger(game.entities.mob(passive)).is_none());

    drain(&mut alice);
    drain(&mut bob);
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
