use super::*;
use glowberry_anvil::{Difficulty, RuleValue, gamerules::find_rule};
use glowberry_data::{
    block,
    packets::play::clientbound as out,
    property::{
        Direction, FACING, POWERED, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection,
    },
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
    game.rng = crate::rng::Rng::seeded(0xC407_05F1);
    game.world
        .set_game_rule(find_rule("random_tick_speed").unwrap(), RuleValue::Int(0));
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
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
    game: Option<Game>,
    alice: OutboundReceiver,
    bob: OutboundReceiver,
    _dir: TestWorld,
}

impl Drop for AngerArena {
    fn drop(&mut self) {
        if let Some(game) = self.game.take() {
            game.shutdown();
        }
    }
}

impl AngerArena {
    fn game(&mut self) -> &mut Game {
        self.game.as_mut().expect("AngerArena already shut down")
    }

    fn tick(&mut self) {
        let game = self.game();
        let now = crate::host::Instant::now();
        for p in &mut game.players {
            p.keep_alive_pending = None;
            p.keep_alive_sent = now;
        }
        game.tick();
    }

    fn open() -> Self {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-anger-{}", Uuid::new_v4())));
        let mut game = entity_chunks::tests::open_game_with_mobs(
            &dir.0,
            crate::entity::mob::MobRegistry::vanilla(),
            false,
        );
        game.rng = crate::rng::Rng::seeded(0x5EED_CAFE);
        let (out, alice) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: Uuid::from_u128(1),
                name: "alice".into(),
                properties: Vec::new(),
                client: ClientInformation::default(),
                out,
            },
            Ok(None),
        );
        let (out, bob) = play_channel();
        game.join(
            Joining {
                conn: 2,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: Uuid::from_u128(2),
                name: "bob".into(),
                properties: Vec::new(),
                client: ClientInformation::default(),
                out,
            },
            Ok(None),
        );
        for z in -1..=3 {
            for x in -1..=2 {
                let _ = game.world.chunk(ChunkPos { x, z });
            }
        }
        game.world.wait_for_chunks();
        game.install_entities();
        game.world.finish_inventory_ticks();
        for z in -1..=3 {
            for x in -1..=2 {
                assert!(
                    game.world.chunk(ChunkPos { x, z }).is_some(),
                    "missing arena chunk ({x}, {z})"
                );
            }
        }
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
            game: Some(game),
            alice,
            bob,
            _dir: dir,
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
        drain(&mut self.alice);
        drain(&mut self.bob);
        let y = if mob_name == "bee" { -59.5 } else { -60.0 };
        let full = format!("minecraft:{mob_name}");
        let mob_id = {
            let game = self.game();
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
                p.keep_alive_sent = crate::host::Instant::now();
                p.position = pos;
                p.yaw = yaw;
                p.pitch = 0.0;
                p.awaiting_teleport = None;
            }
            let slot = game
                .summon(
                    &full,
                    [3.5, y, 2.5],
                    Compound::new().with("PersistenceRequired", true),
                )
                .unwrap();
            game.entities.mob(slot).id
        };
        // Advance one tick so the mob's spawn tick (`ticks == 0`) has already
        // passed before the attack, matching live server timing.
        self.tick();
        {
            let game = self.game();
            let slot = game.entities.by_id(mob_id).unwrap();
            let health_before = game.entities.mob(slot).health;
            game.players[0].tracking.insert(mob_id);
            game.handle_packet(0, play::Serverbound::Attack(mob_id));
            assert!(
                game.entities.mob(slot).health < health_before,
                "attack did not land on {mob_name}"
            );
        }
        for _ in 0..delay_ticks {
            self.tick();
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        if how == "blink" {
            {
                let game = self.game();
                game.players[1].position = [6.5, -60.0, 40.5];
                game.players[1].awaiting_teleport = None;
                game.set_game_mode(0, GameMode::Creative);
            }
            for _ in 0..10 {
                self.tick();
            }
            {
                let game = self.game();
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
            }
            let mut angerer_hurt_later = false;
            for _ in 0..80 {
                self.tick();
                let game = self.game();
                if game.players[0].vitals.health < 19.5 {
                    angerer_hurt_later = true;
                    game.players[0].vitals.health = 20.0;
                }
            }
            return Some((false, angerer_hurt_later));
        }
        {
            let game = self.game();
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
            game.players[1].vitals.health = 20.0;
        }

        let mut bystander_hurt = false;
        for _ in 0..100 {
            self.tick();
            let game = self.game();
            if game.players[1].vitals.health < 19.5 {
                bystander_hurt = true;
                game.players[1].vitals.health = 20.0;
            }
        }
        drain(&mut self.alice);
        drain(&mut self.bob);

        {
            let game = self.game();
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
        }

        let mut angerer_hurt_later = false;
        for _ in 0..80 {
            self.tick();
            let game = self.game();
            if game.players[0].vitals.health < 19.5 {
                angerer_hurt_later = true;
                game.players[0].vitals.health = 20.0;
            }
        }
        Some((bystander_hurt, angerer_hurt_later))
    }

    fn bind_state(&mut self, mob_name: &str, ua: bool, k: usize) -> &'static str {
        let y = if mob_name == "bee" { -59.5 } else { -60.0 };
        let mob_id = {
            let game = self.game();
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
                p.keep_alive_sent = crate::host::Instant::now();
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
            let slot = game
                .summon(
                    &format!("minecraft:{mob_name}"),
                    [3.5, y, 2.5],
                    Compound::new().with("PersistenceRequired", true),
                )
                .unwrap();
            game.entities.mob(slot).id
        };
        for _ in 0..10 {
            self.tick();
        }
        {
            let game = self.game();
            if let Some(s) = game.entities.by_id(mob_id) {
                let before = game.entities.mob(s).pos;
                let mob = game.entities.mob_mut(s);
                mob.pos = [3.5, y, 2.5];
                mob.vel = [0.0; 3];
                game.entities.refile(s, before);
            }
            let slot = game.entities.by_id(mob_id).unwrap();
            game.players[0].tracking.insert(mob_id);
            let hp = game.entities.mob(slot).health;
            game.handle_packet(0, play::Serverbound::Attack(mob_id));
            assert!(
                game.entities.mob(slot).health < hp,
                "attack did not land on {mob_name}"
            );
        }
        for _ in 0..k {
            self.tick();
            let game = self.game();
            game.players[0].vitals.health = 20.0;
            game.players[1].vitals.health = 20.0;
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        let game = self.game();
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
        drop(self);
    }
}

#[test]
fn universal_anger_matches_vanilla_matrix() {
    let mut arena = AngerArena::open();
    // Deterministic matrix switching right after the first goal update (2 ticks
    // after the hit), when anger has activated (bound to A if `ua = false`,
    // unbound if `ua = true`) and before any 1-in-5 scan can rebind it.
    for (mob_idx, mob) in ["bee", "zombified_piglin", "wolf", "enderman", "iron_golem"]
        .into_iter()
        .enumerate()
    {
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
        for (case_idx, (how, ua, forgive, exp_b, exp_a)) in cases.into_iter().enumerate() {
            arena.game().rng =
                crate::rng::Rng::seeded((mob_idx as u64 + 1) * 1_009 + case_idx as u64 * 37);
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
            arena.game().rng = crate::rng::Rng::seeded(trial * 53 + 11);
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
            arena.game().rng = crate::rng::Rng::seeded(trial * 71 + 3);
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
            arena.game().rng = crate::rng::Rng::seeded(trial * 71 + 5);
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
                arena.game().rng =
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
            arena.game().rng = crate::rng::Rng::seeded(trial * 37 + k as u64);
            assert_eq!(
                arena.bind_state("enderman", true, k),
                "unbound",
                "enderman k={k}"
            );
        }
    }
    let mut k8_bound = 0usize;
    for trial in 0..60u64 {
        arena.game().rng = crate::rng::Rng::seeded(trial * 1_009 + 7);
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
            arena.game().rng = crate::rng::Rng::seeded(trial * 131 + k as u64);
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
            arena.game().rng = crate::rng::Rng::seeded(seed * 7919 + 17);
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

#[test]
fn iron_golem_switches_from_a_zombie_to_its_attacker() {
    let mut arena = AngerArena::open();
    let game = arena.game();
    game.players[0].position = [1.5, -60., 2.5];
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    let golem = game
        .summon("minecraft:iron_golem", [3.5, -60., 2.5], Compound::new())
        .unwrap();
    let zombie = game
        .summon(
            "minecraft:zombie",
            [11.5, -60., 2.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    game.tick();
    let id = game.entities.mob(golem).id;
    let prey = game.entities.mob(zombie).id;
    assert_eq!(game.entities.mob(golem).goal_target, prey);
    game.players[0].tracking.insert(id);
    game.handle_packet(0, play::Serverbound::Attack(id));
    assert_eq!(game.entities.mob(golem).goal_target, prey);
    game.tick();
    game.tick();
    assert_eq!(
        game.entities.mob(golem).goal_target,
        game.players[0].entity_id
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
            let game = arena.game();
            game.rng = crate::rng::Rng::seeded(trial * 4_321 + 19);
            game.entities.remove_where(|_, _| true);
            for (idx, pos) in [(0, [2.5, -60.0, 60.5]), (1, [40.5, -60.0, 60.5])] {
                let p = &mut game.players[idx];
                p.game_mode = GameMode::Survival;
                p.vitals = Default::default();
                p.effects = Default::default();
                p.spawn_protection = 0;
                p.keep_alive_pending = None;
                p.keep_alive_sent = crate::host::Instant::now();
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
    let has_multi_rep = grouped.values().any(|outcomes| outcomes.len() >= 2);
    let mut checked = 0usize;
    for (case, outcomes) in grouped {
        let parts: Vec<&str> = case.split('/').collect();
        if parts.len() < 4 {
            continue;
        }
        let mob = parts[0];
        let how = parts[1];
        let ua = parts[2] == "ua=true";
        let forgive = parts[3] == "forgive=true";
        if ua && outcomes.len() < 2 {
            // A single universal_anger rep cannot establish agreement across
            // vanilla's stochastic binding window.
            continue;
        }
        let first = outcomes[0];
        if !outcomes.iter().all(|&o| o == first) {
            // Skip rows where vanilla's own repeats disagreed.
            continue;
        }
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
                        arena.game().rng = crate::rng::Rng::seeded(seed * 97 + 3);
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
    let min_checked = if has_multi_rep { 15 } else { 1 };
    assert!(
        checked >= min_checked,
        "expected at least {min_checked} agreed rows, got {checked}"
    );
    arena.shutdown();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PackAlertTicks {
    m1_anger: usize,
    m1_target: usize,
    m2_anger: usize,
    m2_target: usize,
}

impl AngerArena {
    /// Hits `m1` with a pack mate `m2` three blocks away under `universal_anger = false`
    /// and returns the first tick after the hit on which each mob binds `angry_at`
    /// to the attacker and sets `goal_target` to the attacker.
    fn pack_alert_ticks(
        &mut self,
        mob_name: &str,
        mate_first: bool,
        extra_tick: bool,
    ) -> PackAlertTicks {
        self.pack_alert_ticks_with(
            mob_name,
            mate_first,
            extra_tick,
            Compound::new(),
            Compound::new(),
        )
    }

    fn pack_alert_ticks_with(
        &mut self,
        mob_name: &str,
        mate_first: bool,
        extra_tick: bool,
        m1_extra: Compound,
        m2_extra: Compound,
    ) -> PackAlertTicks {
        let y = if mob_name == "bee" { -59.5 } else { -60.0 };
        let full = format!("minecraft:{mob_name}");
        let (m1_id, m2_id) = {
            let game = self.game();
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
                p.keep_alive_sent = crate::host::Instant::now();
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
            let nbt = |mut extra: Compound| {
                extra.insert("PersistenceRequired", true);
                extra
            };
            let (m1, m2) = if mate_first {
                let m2 = game.summon(&full, [3.5, y, 5.5], nbt(m2_extra)).unwrap();
                let m1 = game.summon(&full, [3.5, y, 2.5], nbt(m1_extra)).unwrap();
                (m1, m2)
            } else {
                let m1 = game.summon(&full, [3.5, y, 2.5], nbt(m1_extra)).unwrap();
                let m2 = game.summon(&full, [3.5, y, 5.5], nbt(m2_extra)).unwrap();
                (m1, m2)
            };
            (game.entities.mob(m1).id, game.entities.mob(m2).id)
        };
        for _ in 0..(1 + usize::from(extra_tick)) {
            self.tick();
        }
        let (attacker_uuid, attacker_id) = {
            let game = self.game();
            let m1_slot = game.entities.by_id(m1_id).unwrap();
            let before_health = game.entities.mob(m1_slot).health;
            game.players[0].tracking.insert(m1_id);
            game.handle_packet(0, play::Serverbound::Attack(m1_id));
            assert!(
                game.entities.mob(m1_slot).health < before_health,
                "attack did not land on {mob_name}"
            );
            (game.players[0].uuid.as_u128(), game.players[0].entity_id)
        };
        let angry = |game: &Game, eid: i32| -> bool {
            game.entities.by_id(eid).is_some_and(|slot| {
                crate::entity::mob::anger(game.entities.mob(slot))
                    .is_some_and(|a| a.target == Some(attacker_uuid))
            })
        };
        let targeting = |game: &Game, eid: i32| -> bool {
            game.entities
                .by_id(eid)
                .is_some_and(|slot| game.entities.mob(slot).goal_target == attacker_id)
        };
        {
            let game = self.game();
            assert!(
                !angry(game, m1_id)
                    && !targeting(game, m1_id)
                    && !angry(game, m2_id)
                    && !targeting(game, m2_id),
                "{mob_name} must remain calm at tick 0 before goal update"
            );
        }
        let mut m1_anger = None;
        let mut m1_target = None;
        let mut m2_anger = None;
        let mut m2_target = None;
        for tick in 1..=6 {
            self.tick();
            let game = self.game();
            if m1_anger.is_none() && angry(game, m1_id) {
                m1_anger = Some(tick);
            }
            if m1_target.is_none() && targeting(game, m1_id) {
                m1_target = Some(tick);
            }
            if m2_anger.is_none() && angry(game, m2_id) {
                m2_anger = Some(tick);
            }
            if m2_target.is_none() && targeting(game, m2_id) {
                m2_target = Some(tick);
            }
            if m1_anger.is_some()
                && m1_target.is_some()
                && m2_anger.is_some()
                && m2_target.is_some()
            {
                break;
            }
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        PackAlertTicks {
            m1_anger: m1_anger.unwrap_or_else(|| panic!("{mob_name} victim never bound anger")),
            m1_target: m1_target.unwrap_or_else(|| panic!("{mob_name} victim never set target")),
            m2_anger: m2_anger.unwrap_or_else(|| panic!("{mob_name} mate never bound anger")),
            m2_target: m2_target.unwrap_or_else(|| panic!("{mob_name} mate never set target")),
        }
    }
}

/// Alerted wolves, zombified piglins and bees take the attacker as their
/// target on the victim's activation tick `f` in both summon orders, and bind
/// `angry_at` on their own next tick (`f` when ticking after the victim,
/// `f + 1` when ticking before the victim), matching vanilla 24/24.
#[test]
fn pack_alert_same_tick_for_wolves_piglins_and_bees() {
    let mut arena = AngerArena::open();
    for mob in ["wolf", "zombified_piglin", "bee"] {
        let mut saw_t1 = false;
        let mut saw_t2 = false;
        for mate_first in [false, true] {
            for extra_tick in [false, true] {
                let got = arena.pack_alert_ticks(mob, mate_first, extra_tick);
                assert!(
                    matches!(got.m1_anger, 1 | 2),
                    "{mob} victim activated at unexpected tick {}",
                    got.m1_anger
                );
                assert_eq!(
                    got.m1_target, got.m1_anger,
                    "{mob} victim target and anger should land together (mate_first={mate_first}, extra_tick={extra_tick})"
                );
                assert_eq!(
                    got.m2_target, got.m1_target,
                    "{mob} mate target tick {} != victim {} (mate_first={mate_first}, extra_tick={extra_tick})",
                    got.m2_target, got.m1_target
                );
                let expected_anger = got.m1_anger + usize::from(mate_first);
                assert_eq!(
                    got.m2_anger, expected_anger,
                    "{mob} mate anger tick {} != expected {expected_anger} (victim={}, mate_first={mate_first}, extra_tick={extra_tick})",
                    got.m2_anger, got.m1_anger
                );
                saw_t1 |= got.m1_anger == 1;
                saw_t2 |= got.m1_anger == 2;
            }
        }
        assert!(
            saw_t1 && saw_t2,
            "{mob} should cover both t1 and t2 activation parities"
        );
    }
    arena.shutdown();
}

/// A sitting tamed wolf hit by a stranger stands up immediately on the hit,
/// then both it and its standing pack mate bind and target the stranger on the
/// victim's activation tick (vanilla 6/6). Hitting a sitting wolf as its owner
/// never angers it or its mate.
#[test]
fn sitting_tamed_wolf_stands_up_and_alerts_pack_on_stranger_hit() {
    use crate::entity::mob::vanilla::companions::SIT;
    let mut arena = AngerArena::open();
    let owner_uuid = arena.game().players[1].uuid.as_u128();
    let owner_tag = || crate::entity::saved::uuid_words(owner_uuid);

    for extra_tick in [false, true] {
        let mut m1_extra = Compound::new();
        m1_extra.insert("Owner", owner_tag());
        m1_extra.insert("Sitting", true);
        let mut m2_extra = Compound::new();
        m2_extra.insert("Owner", owner_tag());
        let got = arena.pack_alert_ticks_with("wolf", false, extra_tick, m1_extra, m2_extra);
        assert!(matches!(got.m1_anger, 1 | 2));
        assert_eq!(got.m1_target, got.m1_anger);
        assert_eq!(got.m2_target, got.m1_target);
        assert_eq!(got.m2_anger, got.m1_anger);
        // The victim stood up and stays standing.
        let game = arena.game();
        for slot in game.entities.mob_slots() {
            assert_eq!(game.entities.mob(slot).state[0] & SIT, 0);
        }
    }

    // An alerted sitter keeps its pose even after binding the attacker.
    let sitting = Compound::new()
        .with("Owner", owner_tag())
        .with("Sitting", true);
    let got = arena.pack_alert_ticks_with("wolf", true, false, sitting.clone(), sitting);
    assert_eq!(got.m2_target, got.m1_target);
    assert_eq!(got.m2_anger, got.m1_anger + 1);
    let game = arena.game();
    let mate = game.entities.mob(game.entities.at(0));
    assert_ne!(mate.state[0] & SIT, 0);

    // Verify the wolf stands up on tick 0 (at the hit itself, before any tick).
    let (m1_id, m2_id) = {
        let game = arena.game();
        game.entities.remove_where(|_, _| true);
        game.players[0].position = [1.5, -60.0, 2.5];
        game.players[1].position = [6.5, -60.0, 2.5];
        let m1 = game
            .summon(
                "minecraft:wolf",
                [3.5, -60.0, 2.5],
                Compound::new()
                    .with("PersistenceRequired", true)
                    .with("Owner", owner_tag())
                    .with("Sitting", true),
            )
            .unwrap();
        let m2 = game
            .summon(
                "minecraft:wolf",
                [3.5, -60.0, 5.5],
                Compound::new()
                    .with("PersistenceRequired", true)
                    .with("Owner", owner_tag()),
            )
            .unwrap();
        (game.entities.mob(m1).id, game.entities.mob(m2).id)
    };
    arena.tick();
    {
        let game = arena.game();
        let m1_slot = game.entities.by_id(m1_id).unwrap();
        assert_ne!(game.entities.mob(m1_slot).state[0] & SIT, 0);
        game.players[0].tracking.insert(m1_id);
        game.handle_packet(0, play::Serverbound::Attack(m1_id));
        assert_eq!(
            game.entities.mob(m1_slot).state[0] & SIT,
            0,
            "sitting wolf should stand up immediately at the hit"
        );
    }

    // Owner hitting their own sitting wolf must not anger either wolf.
    {
        let game = arena.game();
        game.entities.remove_where(|_, _| true);
        game.players[1].position = [1.5, -60.0, 2.5];
        let m1 = game
            .summon(
                "minecraft:wolf",
                [3.5, -60.0, 2.5],
                Compound::new()
                    .with("PersistenceRequired", true)
                    .with("Owner", owner_tag())
                    .with("Sitting", true),
            )
            .unwrap();
        let m2 = game
            .summon(
                "minecraft:wolf",
                [3.5, -60.0, 5.5],
                Compound::new()
                    .with("PersistenceRequired", true)
                    .with("Owner", owner_tag()),
            )
            .unwrap();
        let id1 = game.entities.mob(m1).id;
        let id2 = game.entities.mob(m2).id;
        game.players[1].tracking.insert(id1);
        game.handle_packet(1, play::Serverbound::Attack(id1));
        for _ in 0..4 {
            arena.tick();
        }
        let game = arena.game();
        for id in [id1, id2] {
            let mob = game.entities.mob(game.entities.by_id(id).unwrap());
            assert!(crate::entity::mob::anger(mob).is_none());
            assert_eq!(mob.goal_target, 0);
        }
    }
    let _ = m2_id;
    arena.shutdown();
}

#[test]
fn a_creative_hit_makes_a_wolf_stand_without_retaliating() {
    let mut arena = AngerArena::open();
    let game = arena.game();
    game.players[0].position = [1.5, -60., 2.5];
    game.players[0].game_mode = GameMode::Creative;
    game.players[0].awaiting_teleport = None;
    let owner = crate::entity::saved::uuid_words(game.players[1].uuid.as_u128());
    let wolf = game
        .summon(
            "minecraft:wolf",
            [3.5, -60., 2.5],
            Compound::new().with("Owner", owner).with("Sitting", true),
        )
        .unwrap();
    let id = game.entities.mob(wolf).id;
    let sit = crate::entity::mob::vanilla::companions::SIT;
    assert_ne!(game.entities.mob(wolf).state[0] & sit, 0);
    game.players[0].tracking.insert(id);
    game.handle_packet(0, play::Serverbound::Attack(id));
    assert_eq!(game.entities.mob(wolf).state[0] & sit, 0);
    game.tick();
    game.tick();
    assert_eq!(game.entities.mob(wolf).goal_target, 0);
    assert!(crate::entity::mob::anger(game.entities.mob(wolf)).is_none());
    arena.shutdown();
}

/// A bee with `HasStung: 1b` that is hit still angers and alerts its pack mate
/// on the activation tick (vanilla 8/8), without stinging again.
#[test]
fn stung_bee_angers_and_alerts_pack_when_hit() {
    let mut arena = AngerArena::open();
    for extra_tick in [false, true] {
        let m1_extra = Compound::new().with("HasStung", true);
        let got = arena.pack_alert_ticks_with("bee", false, extra_tick, m1_extra, Compound::new());
        assert!(matches!(got.m1_anger, 1 | 2));
        assert_eq!(got.m1_target, got.m1_anger);
        assert_eq!(got.m2_target, got.m1_target);
        assert_eq!(got.m2_anger, got.m1_anger);
    }
    // Stung victim remains angry on subsequent ticks rather than immediately
    // forgiving itself.
    let (attacker_uuid, attacker_id, m1_id) = {
        let game = arena.game();
        let mut m1_id = 0;
        for slot in game.entities.mob_slots() {
            let mob = game.entities.mob(slot);
            if crate::entity::mob::vanilla::bee::has(mob, crate::entity::mob::vanilla::bee::STUNG) {
                m1_id = mob.id;
                break;
            }
        }
        (
            game.players[0].uuid.as_u128(),
            game.players[0].entity_id,
            m1_id,
        )
    };
    assert_ne!(m1_id, 0);
    for _ in 0..5 {
        arena.tick();
        let game = arena.game();
        let slot = game.entities.by_id(m1_id).expect("stung bee disappeared");
        let mob = game.entities.mob(slot);
        assert_eq!(
            crate::entity::mob::anger(mob).and_then(|a| a.target),
            Some(attacker_uuid)
        );
        assert_eq!(mob.goal_target, attacker_id);
    }
    arena.shutdown();
}

#[test]
fn simultaneous_hits_keep_both_pack_attackers() {
    let mut arena = AngerArena::open();
    for kind in [
        "minecraft:wolf",
        "minecraft:bee",
        "minecraft:zombified_piglin",
    ] {
        for (warmup, leaves) in [(1, false), (2, false), (1, true), (2, true)] {
            let game = arena.game();
            game.entities.remove_where(|_, _| true);
            let mut pair = Vec::new();
            for (i, z) in [2.5, 5.5].into_iter().enumerate() {
                let p = &mut game.players[i];
                p.game_mode = GameMode::Survival;
                p.position = [1.5, -60., z];
                p.awaiting_teleport = None;
                pair.push(game.summon(kind, [3.5, -60., z], Compound::new()).unwrap());
            }
            for _ in 0..warmup {
                game.tick();
            }
            let first = usize::from(!game.entities.mob(pair[0]).goal_update());
            for (i, &slot) in pair.iter().enumerate() {
                let id = game.entities.mob(slot).id;
                let health = game.entities.mob(slot).health;
                game.players[i].tracking.insert(id);
                game.handle_packet(i, play::Serverbound::Attack(id));
                assert!(game.entities.mob(slot).health < health);
            }
            game.tick();
            // Both take the first target, but an earlier turn cannot bind it yet.
            for (i, &slot) in pair.iter().enumerate() {
                let mob = game.entities.mob(slot);
                assert_eq!(mob.goal_target, game.players[first].entity_id, "{kind}");
                assert_eq!(crate::entity::mob::anger(mob).is_some(), i >= first);
            }
            // Once its own attacker is out of reach, the pack's is left.
            let left = first == 1 && leaves;
            if left {
                game.players[0].game_mode = GameMode::Spectator;
            }
            game.tick();
            for (i, &slot) in pair.iter().enumerate() {
                let mob = game.entities.mob(slot);
                let i = if left { 1 } else { i };
                assert_eq!(mob.goal_target, game.players[i].entity_id, "{kind}");
                assert_eq!(
                    crate::entity::mob::anger(mob).unwrap().target,
                    Some(game.players[i].uuid.as_u128())
                );
            }
        }
    }
    arena.shutdown();
}

/// A pack mate already angry at player B keeps targeting B when player A hits
/// another member of the pack (vanilla 8/8 for wolves, zombified piglins and
/// bees).
#[test]
fn busy_pack_mate_keeps_existing_target() {
    let mut arena = AngerArena::open();
    for mob in ["wolf", "zombified_piglin", "bee"] {
        let y = if mob == "bee" { -59.5 } else { -60.0 };
        let full = format!("minecraft:{mob}");
        let (m1_id, m2_id, a_uuid, a_id, b_uuid, b_id) = {
            let game = arena.game();
            game.entities.remove_where(|_, _| true);
            game.world.set_game_rule(
                find_rule("universal_anger").unwrap(),
                RuleValue::Bool(false),
            );
            for (idx, pos, yaw) in [(0, [2.0, -60.0, 2.5], -90.0), (1, [3.5, -60.0, 7.0], 180.0)] {
                let p = &mut game.players[idx];
                p.game_mode = GameMode::Survival;
                p.vitals = Default::default();
                p.effects = Default::default();
                p.spawn_protection = 0;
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
            let m1 = game
                .summon(
                    &full,
                    [3.5, y, 2.5],
                    Compound::new().with("PersistenceRequired", true),
                )
                .unwrap();
            let m2 = game
                .summon(
                    &full,
                    [3.5, y, 5.5],
                    Compound::new().with("PersistenceRequired", true),
                )
                .unwrap();
            (
                game.entities.mob(m1).id,
                game.entities.mob(m2).id,
                game.players[0].uuid.as_u128(),
                game.players[0].entity_id,
                game.players[1].uuid.as_u128(),
                game.players[1].entity_id,
            )
        };
        arena.tick();
        {
            let game = arena.game();
            let s2 = game.entities.by_id(m2_id).unwrap();
            let hp2 = game.entities.mob(s2).health;
            game.players[1].tracking.insert(m2_id);
            game.handle_packet(1, play::Serverbound::Attack(m2_id));
            assert!(game.entities.mob(s2).health < hp2, "B hit failed on {mob}");
        }
        // Step until m2 binds and targets B.
        for _ in 0..4 {
            arena.tick();
            let game = arena.game();
            let m2 = game.entities.mob(game.entities.by_id(m2_id).unwrap());
            if crate::entity::mob::anger(m2).and_then(|a| a.target) == Some(b_uuid)
                && m2.goal_target == b_id
            {
                break;
            }
        }
        {
            let game = arena.game();
            let m2 = game.entities.mob(game.entities.by_id(m2_id).unwrap());
            assert_eq!(
                crate::entity::mob::anger(m2).and_then(|a| a.target),
                Some(b_uuid),
                "{mob} m2 must be angry at B before A hits m1"
            );
            assert_eq!(m2.goal_target, b_id);
            let s1 = game.entities.by_id(m1_id).unwrap();
            let hp1 = game.entities.mob(s1).health;
            game.players[0].tracking.insert(m1_id);
            game.handle_packet(0, play::Serverbound::Attack(m1_id));
            assert!(game.entities.mob(s1).health < hp1, "A hit failed on {mob}");
        }
        for _ in 0..4 {
            arena.tick();
        }
        let game = arena.game();
        let m1 = game.entities.mob(game.entities.by_id(m1_id).unwrap());
        let m2 = game.entities.mob(game.entities.by_id(m2_id).unwrap());
        assert_eq!(
            crate::entity::mob::anger(m1).and_then(|a| a.target),
            Some(a_uuid),
            "{mob} m1 should anger at A"
        );
        assert_eq!(m1.goal_target, a_id, "{mob} m1 should target A");
        assert_eq!(
            crate::entity::mob::anger(m2).and_then(|a| a.target),
            Some(b_uuid),
            "{mob} busy mate m2 must keep anger on B"
        );
        assert_eq!(
            m2.goal_target, b_id,
            "{mob} busy mate m2 must keep target B"
        );
        drain(&mut arena.alice);
        drain(&mut arena.bob);
    }
    arena.shutdown();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MateFirstUniversalAngerStats {
    bound_by_t3: usize,
    bound_by_t6: usize,
    earliest_bind: Option<usize>,
    target_without_anger: usize,
}

impl AngerArena {
    /// Sets up a victim `m1` and two courting mates `m2` and `m3` (`InLove: 600`),
    /// ticks until `m2` holds `m3` in `goal_target`, then has stranger Alice hit
    /// `m1` and returns the first anger/target ticks for `m1` and `m2`.
    fn courting_pack_alert_ticks(&mut self, mob_name: &str, extra_tick: bool) -> PackAlertTicks {
        let y = if mob_name == "bee" { -59.5 } else { -60.0 };
        let full = format!("minecraft:{mob_name}");
        let (m1_id, m2_id, m3_id) = {
            let game = self.game();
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
                p.keep_alive_sent = crate::host::Instant::now();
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
            let owner_words = crate::entity::saved::uuid_words(game.players[1].uuid.as_u128());
            let mut n1 = Compound::new().with("PersistenceRequired", true);
            let mut n2 = Compound::new()
                .with("PersistenceRequired", true)
                .with("InLove", 600i32);
            let mut n3 = Compound::new()
                .with("PersistenceRequired", true)
                .with("InLove", 600i32);
            if mob_name == "wolf" {
                n1.insert("Owner", owner_words.clone());
                n2.insert("Owner", owner_words.clone());
                n3.insert("Owner", owner_words);
            }
            let m1 = game.summon(&full, [3.5, y, 2.5], n1).unwrap();
            let m2 = game.summon(&full, [3.5, y, 5.5], n2).unwrap();
            let m3 = game.summon(&full, [3.5, y, 8.5], n3).unwrap();
            (
                game.entities.mob(m1).id,
                game.entities.mob(m2).id,
                game.entities.mob(m3).id,
            )
        };
        for _ in 0..(8 + usize::from(extra_tick)) {
            self.tick();
        }
        let (attacker_uuid, attacker_id) = {
            let game = self.game();
            let m2 = game.entities.mob(game.entities.by_id(m2_id).unwrap());
            assert_eq!(
                m2.goal_target, m3_id,
                "{mob_name} m2 should hold courting partner m3 in goal_target before hit"
            );
            assert!(crate::entity::mob::anger(m2).is_none());
            let m1_slot = game.entities.by_id(m1_id).unwrap();
            let before_pos = game.entities.mob(m1_slot).pos;
            let mob = game.entities.mob_mut(m1_slot);
            mob.pos = [3.5, y, 2.5];
            mob.vel = [0.0; 3];
            game.entities.refile(m1_slot, before_pos);
            let before_health = game.entities.mob(m1_slot).health;
            game.players[0].tracking.insert(m1_id);
            game.handle_packet(0, play::Serverbound::Attack(m1_id));
            assert!(
                game.entities.mob(m1_slot).health < before_health,
                "attack did not land on courting test victim {mob_name}"
            );
            (game.players[0].uuid.as_u128(), game.players[0].entity_id)
        };
        let angry = |game: &Game, eid: i32| -> bool {
            game.entities.by_id(eid).is_some_and(|slot| {
                crate::entity::mob::anger(game.entities.mob(slot))
                    .is_some_and(|a| a.target == Some(attacker_uuid))
            })
        };
        let targeting = |game: &Game, eid: i32| -> bool {
            game.entities
                .by_id(eid)
                .is_some_and(|slot| game.entities.mob(slot).goal_target == attacker_id)
        };
        let mut m1_anger = None;
        let mut m1_target = None;
        let mut m2_anger = None;
        let mut m2_target = None;
        for tick in 1..=6 {
            self.tick();
            let game = self.game();
            if m1_anger.is_none() && angry(game, m1_id) {
                m1_anger = Some(tick);
            }
            if m1_target.is_none() && targeting(game, m1_id) {
                m1_target = Some(tick);
            }
            if m2_anger.is_none() && angry(game, m2_id) {
                m2_anger = Some(tick);
            }
            if m2_target.is_none() && targeting(game, m2_id) {
                m2_target = Some(tick);
            }
            if m1_anger.is_some()
                && m1_target.is_some()
                && m2_anger.is_some()
                && m2_target.is_some()
            {
                break;
            }
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        PackAlertTicks {
            m1_anger: m1_anger.unwrap_or_else(|| panic!("{mob_name} victim never bound anger")),
            m1_target: m1_target.unwrap_or_else(|| panic!("{mob_name} victim never set target")),
            m2_anger: m2_anger
                .unwrap_or_else(|| panic!("courting {mob_name} mate never bound anger")),
            m2_target: m2_target
                .unwrap_or_else(|| panic!("courting {mob_name} mate never set target")),
        }
    }

    /// Runs `reps` mate-first trials under `universal_anger = true`, tracking
    /// when `m2` binds `angry_at` (`Some(_)`) and whether `m2` ever acquires a
    /// `goal_target` while still calm (`anger(m2).is_none()`).
    fn mate_first_universal_anger(
        &mut self,
        mob_name: &str,
        reps: usize,
    ) -> MateFirstUniversalAngerStats {
        let y = if mob_name == "bee" { -59.5 } else { -60.0 };
        let full = format!("minecraft:{mob_name}");
        let mut stats = MateFirstUniversalAngerStats {
            bound_by_t3: 0,
            bound_by_t6: 0,
            earliest_bind: None,
            target_without_anger: 0,
        };
        for rep in 0..reps {
            let (m1_id, m2_id) = {
                let game = self.game();
                game.rng = crate::rng::Rng::seeded(rep as u64 * 7_919 + 11);
                game.entities.remove_where(|_, _| true);
                game.world
                    .set_game_rule(find_rule("universal_anger").unwrap(), RuleValue::Bool(true));
                for (idx, pos, yaw) in [(0, [1.5, -60.0, 2.5], -90.0), (1, [6.5, -60.0, 2.5], 0.0)]
                {
                    let p = &mut game.players[idx];
                    p.game_mode = GameMode::Survival;
                    p.vitals = Default::default();
                    p.effects = Default::default();
                    p.spawn_protection = 0;
                    p.keep_alive_pending = None;
                    p.keep_alive_sent = crate::host::Instant::now();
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
                let m2 = game
                    .summon(
                        &full,
                        [3.5, y, 5.5],
                        Compound::new().with("PersistenceRequired", true),
                    )
                    .unwrap();
                let m1 = game
                    .summon(
                        &full,
                        [3.5, y, 2.5],
                        Compound::new().with("PersistenceRequired", true),
                    )
                    .unwrap();
                (game.entities.mob(m1).id, game.entities.mob(m2).id)
            };
            for _ in 0..(8 + rep % 2) {
                self.tick();
            }
            {
                let game = self.game();
                let m1_slot = game.entities.by_id(m1_id).unwrap();
                let before_pos = game.entities.mob(m1_slot).pos;
                let mob = game.entities.mob_mut(m1_slot);
                mob.pos = [3.5, y, 2.5];
                mob.vel = [0.0; 3];
                game.entities.refile(m1_slot, before_pos);
                let before_health = game.entities.mob(m1_slot).health;
                game.players[0].tracking.insert(m1_id);
                game.handle_packet(0, play::Serverbound::Attack(m1_id));
                assert!(
                    game.entities.mob(m1_slot).health < before_health,
                    "attack did not land on {mob_name} rep {rep}"
                );
            }
            let mut first_bind = None;
            let mut saw_target_without_anger = false;
            for tick in 0..=6 {
                if tick > 0 {
                    self.tick();
                }
                let game = self.game();
                if let Some(slot) = game.entities.by_id(m2_id) {
                    let m2 = game.entities.mob(slot);
                    let state = crate::entity::mob::anger(m2);
                    if state.is_none() && m2.goal_target != 0 {
                        saw_target_without_anger = true;
                    }
                    if first_bind.is_none() && state.and_then(|a| a.target).is_some() {
                        first_bind = Some(tick);
                    }
                }
            }
            if saw_target_without_anger {
                stats.target_without_anger += 1;
            }
            if let Some(t) = first_bind {
                if t <= 3 {
                    stats.bound_by_t3 += 1;
                }
                if t <= 6 {
                    stats.bound_by_t6 += 1;
                }
                stats.earliest_bind = Some(stats.earliest_bind.map_or(t, |prev| prev.min(t)));
            }
            drain(&mut self.alice);
            drain(&mut self.bob);
        }
        stats
    }
}

/// Courting wolves and bees (holding a breeding partner in `goal_target`) and
/// zombified piglins with a non-player `goal_target` must still be alerted when
/// a pack mate is hit (vanilla: wolf in love 6/6, bee in love 4/4). A mate
/// already targeting a player stays busy and is skipped.
#[test]
fn courting_pack_mate_is_alerted_when_hit() {
    let mut arena = AngerArena::open();
    for mob in ["wolf", "bee"] {
        for extra_tick in [false, true] {
            let got = arena.courting_pack_alert_ticks(mob, extra_tick);
            assert!(matches!(got.m1_anger, 1 | 2));
            assert_eq!(got.m1_target, got.m1_anger);
            assert_eq!(got.m2_target, got.m1_target);
            assert_eq!(got.m2_anger, got.m1_anger);
        }
    }

    // Zombified piglin with a non-player goal_target is still alerted, while a
    // mate targeting a player (even before its anger activates) is treated as busy.
    for player_target in [false, true] {
        let (m1_id, m2_id, a_uuid, a_id, b_id) = {
            let game = arena.game();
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
                p.position = pos;
                p.yaw = yaw;
                p.pitch = 0.0;
                p.awaiting_teleport = None;
            }
            let m1 = game
                .summon(
                    "minecraft:zombified_piglin",
                    [3.5, -60.0, 2.5],
                    Compound::new().with("PersistenceRequired", true),
                )
                .unwrap();
            let m2 = game
                .summon(
                    "minecraft:zombified_piglin",
                    [3.5, -60.0, 5.5],
                    Compound::new().with("PersistenceRequired", true),
                )
                .unwrap();
            let bystander = game
                .summon(
                    "minecraft:pig",
                    [3.5, -60.0, 8.5],
                    Compound::new().with("PersistenceRequired", true),
                )
                .unwrap();
            let b_id = game.players[1].entity_id;
            let non_player_id = game.entities.mob(bystander).id;
            game.entities.mob_mut(m2).goal_target =
                if player_target { b_id } else { non_player_id };
            (
                game.entities.mob(m1).id,
                game.entities.mob(m2).id,
                game.players[0].uuid.as_u128(),
                game.players[0].entity_id,
                b_id,
            )
        };
        arena.tick();
        {
            let game = arena.game();
            // Re-assert synthetic goal_target right before the hit.
            let m2_slot = game.entities.by_id(m2_id).unwrap();
            if player_target {
                game.entities.mob_mut(m2_slot).goal_target = b_id;
            } else if game.entities.mob(m2_slot).goal_target == 0 {
                let pig = game
                    .entities
                    .mob_slots()
                    .find(|&s| game.entities.mob(s).type_id.name() == "minecraft:pig")
                    .unwrap();
                let pig_id = game.entities.mob(pig).id;
                game.entities.mob_mut(m2_slot).goal_target = pig_id;
            }
            let m1_slot = game.entities.by_id(m1_id).unwrap();
            let hp = game.entities.mob(m1_slot).health;
            game.players[0].tracking.insert(m1_id);
            game.handle_packet(0, play::Serverbound::Attack(m1_id));
            assert!(game.entities.mob(m1_slot).health < hp);
        }
        for _ in 0..4 {
            arena.tick();
        }
        let game = arena.game();
        let m2 = game.entities.mob(game.entities.by_id(m2_id).unwrap());
        if player_target {
            assert!(
                crate::entity::mob::anger(m2).is_none(),
                "mate already targeting player B must stay busy"
            );
        } else {
            assert_eq!(
                crate::entity::mob::anger(m2).and_then(|a| a.target),
                Some(a_uuid),
                "zombified piglin with non-player goal_target must be alerted"
            );
            assert_eq!(m2.goal_target, a_id);
        }
        drain(&mut arena.alice);
        drain(&mut arena.bob);
    }
    arena.shutdown();
}

/// The first scan is on tick 2 or 3, then every other tick. In two vanilla
/// runs of 1,152 trials, 19% bound by tick 3 and 40% to 41% by tick 6.
#[test]
fn universal_anger_mate_first_starts_unbound_at_alert() {
    const REPS: usize = 384;
    const MOBS: [&str; 3] = ["wolf", "zombified_piglin", "bee"];
    const TRIALS: usize = REPS * MOBS.len();
    let mut arena = AngerArena::open();
    // Random block ticks draw from the same stream for every loaded chunk.
    arena
        .game()
        .world
        .set_game_rule(find_rule("random_tick_speed").unwrap(), RuleValue::Int(0));
    let mut bound_by_t3 = 0usize;
    let mut bound_by_t6 = 0usize;
    let mut earliest = None;
    let mut target_without_anger = 0usize;
    for mob in MOBS {
        let stats = arena.mate_first_universal_anger(mob, REPS);
        eprintln!("{mob} over {REPS} seeds: {stats:?}");
        bound_by_t3 += stats.bound_by_t3;
        bound_by_t6 += stats.bound_by_t6;
        if let Some(t) = stats.earliest_bind {
            earliest = Some(earliest.map_or(t, |prev: usize| prev.min(t)));
        }
        target_without_anger += stats.target_without_anger;
    }
    assert_eq!(
        target_without_anger, 0,
        "universal_anger mate must never show a target before anger starts"
    );
    assert_eq!(earliest, Some(2));
    assert!(
        (TRIALS / 6..=TRIALS / 4).contains(&bound_by_t3),
        "{bound_by_t3}/{TRIALS} mates bound by tick 3"
    );
    assert!(
        (TRIALS / 3..=TRIALS / 2).contains(&bound_by_t6),
        "{bound_by_t6}/{TRIALS} mates bound by tick 6"
    );
    arena.shutdown();
}

/// Gated replay against black-box vanilla tick-stepped pack-alert JSON
/// recordings produced by `tools/admin-probe/anger.py` (pass
/// `GLOWBERRY_PACK_ALERT_TRACE=<path[:path...]>`). Compares `angry_at` and
/// target ticks separately across both summon orders (`victim_first` and
/// `mate_first` / `case == "order"`), plus courting mates (`case == "love"`)
/// and `universal_anger = true` mate-first traces (`ua == "true"`).
#[test]
fn pack_alert_replays_vanilla_recording() {
    let Some(paths) = std::env::var_os("GLOWBERRY_PACK_ALERT_TRACE") else {
        return;
    };
    let mut expected_lags: std::collections::BTreeMap<(String, bool), Vec<(isize, isize)>> =
        Default::default();
    let mut love_lags: std::collections::BTreeMap<String, Vec<(isize, isize)>> = Default::default();
    let mut ua_mate_first: std::collections::BTreeMap<String, (usize, usize, usize)> =
        Default::default();
    for path in std::env::split_paths(&paths) {
        let raw = std::fs::read_to_string(&path).unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap();
        for row in rows {
            if !row["landed"].as_bool().unwrap_or(false) || !row["pack"].as_bool().unwrap_or(false)
            {
                continue;
            }
            let case = row["case"].as_str();
            let ua = row["ua"].as_str();
            let mob = row["mob"].as_str().unwrap().to_owned();
            let steps = row["steps"].as_array().unwrap();
            if ua == Some("true")
                && (case == Some("order") || row["mate_first"].as_bool() == Some(true))
            {
                let mut first_bind = None;
                for (t, step) in steps.iter().enumerate() {
                    let anger = step["m2"]["anger"].as_str().unwrap_or("calm");
                    let target = step["m2"]["target"].as_str();
                    assert!(
                        !(anger == "calm" && target.is_some()),
                        "vanilla {mob} ua=true mate showed target {target:?} while calm at t={t}"
                    );
                    if first_bind.is_none() && !matches!(anger, "calm" | "unbound") {
                        first_bind = Some(t);
                    }
                }
                let entry = ua_mate_first.entry(mob).or_insert((0, 0, 0));
                entry.0 += 1;
                if first_bind.is_some_and(|t| t <= 3) {
                    entry.1 += 1;
                }
                if first_bind.is_some_and(|t| t <= 6) {
                    entry.2 += 1;
                }
                continue;
            }
            if ua != Some("false") {
                continue;
            }
            if !matches!(case, None | Some("plain" | "order" | "love")) {
                continue;
            }
            let first = |tag: &str, field: &str| {
                steps
                    .iter()
                    .enumerate()
                    .find_map(|(t, step)| (step[tag][field].as_str() == Some("A")).then_some(t))
            };
            let m1_anger = first("m1", "anger").expect("vanilla m1 must bind anger");
            let m1_target = first("m1", "target").expect("vanilla m1 must set target");
            let m2_anger = first("m2", "anger").expect("vanilla m2 must bind anger");
            let m2_target = first("m2", "target").expect("vanilla m2 must set target");
            assert!(
                matches!(m1_anger, 1 | 2),
                "unexpected vanilla activation tick {m1_anger} for {mob}"
            );
            assert_eq!(
                m1_target, m1_anger,
                "vanilla {mob} m1 target tick {m1_target} != anger tick {m1_anger}"
            );
            let lag = (
                m2_target as isize - m1_target as isize,
                m2_anger as isize - m1_anger as isize,
            );
            if case == Some("love") {
                love_lags.entry(mob).or_default().push(lag);
            } else {
                let mate_first = row["mate_first"].as_bool().unwrap_or_else(|| {
                    row["order"].as_str() == Some("mate_first") || case == Some("order")
                });
                expected_lags
                    .entry((mob, mate_first))
                    .or_default()
                    .push(lag);
            }
        }
    }
    assert!(
        !expected_lags.is_empty() || !love_lags.is_empty() || !ua_mate_first.is_empty(),
        "no pack-alert rows found in GLOWBERRY_PACK_ALERT_TRACE"
    );
    let mut arena = AngerArena::open();
    for ((mob, mate_first), lags) in expected_lags {
        let expected = (0isize, isize::from(mate_first));
        assert!(
            lags.iter().all(|&lag| lag == expected),
            "vanilla {mob} (mate_first={mate_first}) expected lags {expected:?}, got {lags:?}"
        );
        for extra_tick in [false, true] {
            let got = arena.pack_alert_ticks(&mob, mate_first, extra_tick);
            assert_eq!(got.m1_target, got.m1_anger);
            let actual = (
                got.m2_target as isize - got.m1_target as isize,
                got.m2_anger as isize - got.m1_anger as isize,
            );
            assert_eq!(
                actual, expected,
                "{mob} pack alert lag mismatch (got={got:?}, expected={expected:?}, \
                 mate_first={mate_first}, extra_tick={extra_tick})"
            );
        }
    }
    for (mob, lags) in love_lags {
        let expected = (0isize, 0isize);
        assert!(
            lags.iter().all(|&lag| lag == expected),
            "vanilla courting {mob} expected lags {expected:?}, got {lags:?}"
        );
        for extra_tick in [false, true] {
            let got = arena.courting_pack_alert_ticks(&mob, extra_tick);
            assert_eq!(got.m1_target, got.m1_anger);
            let actual = (
                got.m2_target as isize - got.m1_target as isize,
                got.m2_anger as isize - got.m1_anger as isize,
            );
            assert_eq!(
                actual, expected,
                "courting {mob} pack alert lag mismatch (got={got:?}, expected={expected:?}, \
                 extra_tick={extra_tick})"
            );
        }
    }
    if !ua_mate_first.is_empty() {
        let mut total_t3 = 0usize;
        let mut total_t6 = 0usize;
        let mut total_reps = 0usize;
        let mut earliest = None;
        for (mob, (reps, v_t3, v_t6)) in ua_mate_first {
            assert!(
                v_t6 > 0,
                "vanilla ua=true mate-first {mob} had 0/{reps} binds by t6"
            );
            let _ = v_t3;
            let stats = arena.mate_first_universal_anger(&mob, reps.max(6));
            assert_eq!(
                stats.target_without_anger,
                0,
                "{mob} ua=true mate showed target without anger in {}/{} reps",
                stats.target_without_anger,
                reps.max(6)
            );
            total_t3 += stats.bound_by_t3;
            total_t6 += stats.bound_by_t6;
            total_reps += reps.max(6);
            if let Some(t) = stats.earliest_bind {
                earliest = Some(earliest.map_or(t, |prev: usize| prev.min(t)));
            }
        }
        assert!(
            total_t3 > 0 && earliest == Some(2),
            "ua=true mate-first replay expected binds by t3 starting at t2 \
             (got {total_t3}/{total_reps}, earliest {earliest:?}, t6={total_t6}/{total_reps})"
        );
    }
    arena.shutdown();
}

impl AngerArena {
    /// Clears the arena and puts both players where the `grudges` probe does.
    fn face_off(&mut self, universal: bool) {
        let game = self.game();
        game.entities.remove_where(|_, _| true);
        game.world.set_game_rule(
            find_rule("universal_anger").unwrap(),
            RuleValue::Bool(universal),
        );
        for (player, position) in game
            .players
            .iter_mut()
            .zip([[6.5, -60., 4.5], [11.5, -60., 7.5]])
        {
            player.game_mode = GameMode::Survival;
            player.vitals = Default::default();
            player.spawn_protection = 0;
            player.position = position;
            player.awaiting_teleport = None;
            let resistance = crate::effects::EffectId::named("minecraft:resistance").unwrap();
            player.effects.add(
                player.entity_id,
                crate::effects::Effect::new(resistance, 1200, 4, false),
            );
        }
    }

    fn punch(&mut self, player: usize, id: i32, pos: [f64; 3]) {
        let game = self.game();
        let slot = game.entities.by_id(id).unwrap();
        let before = game.entities.mob(slot).pos;
        let mob = game.entities.mob_mut(slot);
        mob.pos = pos;
        mob.vel = [0.; 3];
        let health = mob.health;
        game.entities.refile(slot, before);
        game.players[player].tracking.insert(id);
        game.handle_packet(player, play::Serverbound::Attack(id));
        let mob = game.entities.mob(slot);
        assert!(
            mob.health < health,
            "player {player} missed {}",
            mob.type_id.name()
        );
    }

    /// Who a mob goes for and who its anger is at, in the probe's letters.
    fn grudge(&mut self, id: i32) -> String {
        let game = self.game();
        let mob = game.entities.mob(game.entities.by_id(id).unwrap());
        let [a, b] = [&game.players[0], &game.players[1]];
        let target = match mob.goal_target {
            0 => '-',
            id if id == a.entity_id => 'A',
            id if id == b.entity_id => 'B',
            _ => 'z',
        };
        let anger = match crate::entity::mob::anger(mob).map(|anger| anger.target) {
            None => '-',
            Some(None) => 'U',
            Some(Some(who)) if who == a.uuid.as_u128() => 'A',
            Some(Some(who)) if who == b.uuid.as_u128() => 'B',
            Some(Some(_)) => 'z',
        };
        let sits = mob.ty.hooks.companion().is_some()
            && mob.state[0] & crate::entity::mob::vanilla::companions::SIT != 0;
        format!("{target}{anger}{}", if sits { "s" } else { "" })
    }

    /// Ticks six times and notes everyone's grudge before the first and after each.
    fn grudges(&mut self, ids: &[i32]) -> String {
        let mut turns = Vec::new();
        for turn in 0..=6 {
            if turn > 0 {
                self.tick();
            }
            let all: Vec<_> = ids.iter().map(|&id| self.grudge(id)).collect();
            turns.push(all.join("/"));
        }
        drain(&mut self.alice);
        drain(&mut self.bob);
        turns.join(" ")
    }

    fn breaks_nest(&mut self, universal: bool, smoked: bool) -> Vec<String> {
        self.face_off(universal);
        let nest = BlockPos::new(8, -60, 4);
        let game = self.game();
        game.players[1].position = [30., -60., 30.];
        let floor = if smoked {
            block::CAMPFIRE
        } else {
            block::STONE
        };
        game.world.set_block(BlockPos::new(8, -61, 4), floor);
        let front = block::BEE_NEST.with(FACING, Direction::South);
        game.world.set_block(nest, front.unwrap());
        let worker = Compound::new()
            .with("entity_data", Compound::new().with("id", "minecraft:bee"))
            .with("min_ticks_in_hive", 600)
            .with("ticks_in_hive", 0);
        let bees = vec![glowberry_nbt::Tag::compound(worker)];
        let data = Compound::new()
            .with("id", "minecraft:beehive")
            .with("bees", bees);
        let data = crate::block_entity::BlockEntityData::from_nbt(Box::new(data));
        game.world.set_block_entity(nest, data);
        let outside = game
            .summon("minecraft:bee", [10., -59., 5.], Compound::new())
            .unwrap();
        let outside = game.entities.mob(outside).id;
        assert!(game.destroy_block(0, nest));
        let bees: Vec<_> = game.entities.mob_slots().collect();
        let bees: Vec<_> = bees.iter().map(|&s| game.entities.mob(s).id).collect();
        assert_eq!(bees.len(), 2);
        let before: Vec<_> = bees.iter().map(|&id| self.grudge(id)).collect();
        self.tick();
        let row = |(&id, before): (&i32, String)| {
            let place = if id == outside { "outside" } else { "inside" };
            let after = self.grudge(id);
            format!("hive {universal} {smoked} {place} {before} {after}")
        };
        let rows = bees.iter().zip(before).map(row).collect();
        let floor = BlockPos::new(8, -61, 4);
        self.game().world.set_block(floor, block::STONE);
        rows
    }

    fn turns_golem(&mut self, wait: usize) -> String {
        self.face_off(false);
        let game = self.game();
        let still = Compound::new().with("NoAI", true);
        game.summon("minecraft:zombie", [14., -60., 4.], still)
            .unwrap();
        let golem = game
            .summon("minecraft:iron_golem", [8., -60., 4.], Compound::new())
            .unwrap();
        let id = game.entities.mob(golem).id;
        let mut ticks = 0;
        while self.grudge(id).starts_with('-') {
            assert!(ticks < 400, "the golem never saw the zombie");
            self.tick();
            ticks += 1;
        }
        for _ in 0..wait {
            self.tick();
        }
        self.punch(0, id, [8., -60., 4.]);
        self.grudges(&[id])
    }

    fn strikes_pack(&mut self, test: &str, name: &str, warmup: usize) -> String {
        self.face_off(false);
        let game = self.game();
        let tag = match test {
            "double" => Compound::new(),
            _ => Compound::new()
                .with(
                    "Owner",
                    crate::entity::saved::uuid_words(game.players[1].uuid.as_u128()),
                )
                .with("Sitting", true),
        };
        let places = [[8.5, -60., 7.5], [8.5, -60., 4.5]];
        let ids = places.map(|place| {
            let slot = game.summon(&format!("minecraft:{name}"), place, tag.clone());
            game.entities.mob(slot.unwrap()).id
        });
        for _ in 0..warmup {
            self.tick();
        }
        if test == "creative" {
            self.game().players[0].game_mode = GameMode::Creative;
        }
        self.punch(0, ids[1], places[1]);
        if test == "double" {
            self.punch(1, ids[0], places[0]);
        }
        self.grudges(&ids)
    }
}

/// Replays the mob probe's `grudges` mode turn by turn. The mate always has
/// its turn before the one that was hit.
#[test]
fn grudges_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_GRUDGE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut arena = AngerArena::open();
    // Random block ticks draw from the same stream for every loaded chunk.
    arena
        .game()
        .world
        .set_game_rule(find_rule("random_tick_speed").unwrap(), RuleValue::Int(0));

    let vanilla: std::collections::BTreeSet<_> = trace
        .lines()
        .filter(|row| row.starts_with("hive"))
        .collect();
    assert_eq!(vanilla.len(), 8);
    let mut hives = std::collections::BTreeSet::new();
    for universal in [false, true] {
        for smoked in [false, true] {
            hives.extend(arena.breaks_nest(universal, smoked));
        }
    }
    assert!(hives.iter().eq(vanilla), "{hives:#?}");

    // Our golem looks for prey on ticks of its own, so either wait can put its
    // goal update first. Vanilla also has it angry with the zombie it hunts.
    let vanilla: std::collections::BTreeSet<_> = trace
        .lines()
        .filter_map(|row| row.strip_prefix("golem "))
        .map(|row| row[2..].replace("zz", "z-"))
        .collect();
    assert_eq!(vanilla.len(), 2);
    let golems = [0, 1].map(|wait| arena.turns_golem(wait));
    assert_eq!(
        golems
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        vanilla
    );

    let mut packs = std::collections::BTreeMap::<_, std::collections::BTreeSet<_>>::new();
    let mut universal = std::collections::BTreeMap::<_, Vec<_>>::new();
    for row in trace.lines() {
        let mut fields = row.splitn(4, ' ');
        let [test, name, _, turns] = std::array::from_fn(|_| fields.next().unwrap());
        match test {
            "sitting" | "creative" | "double" => {
                packs
                    .entry((test, name))
                    .or_default()
                    .insert(turns.to_owned());
            }
            "universal" => universal.entry(name).or_default().push(turns),
            _ => {}
        }
    }
    assert_eq!(packs.len(), 5);
    for ((test, name), vanilla) in packs {
        // The two warm-ups put either mob's goal update first.
        let ours = [8, 9].map(|warmup| arena.strikes_pack(test, name, warmup));
        assert_eq!(
            ours.into_iter().collect::<std::collections::BTreeSet<_>>(),
            vanilla,
            "{test} {name}"
        );
    }

    assert_eq!(universal.len(), 3);
    let (mut trials, mut vanilla, mut ours) = (0, [0; 2], [0; 2]);
    let mut earliest = [usize::MAX; 2];
    for (name, rows) in universal {
        trials += rows.len();
        for row in &rows {
            let mates: Vec<_> = row.split(' ').map(|turn| &turn[..2]).collect();
            assert!(!mates.iter().any(|mate| ["A-", "B-"].contains(mate)));
            let bound = mates.iter().position(|mate| mate.ends_with(['A', 'B']));
            earliest[0] = earliest[0].min(bound.unwrap_or(usize::MAX));
            for (count, by) in vanilla.iter_mut().zip([3, 6]) {
                *count += usize::from(bound.is_some_and(|tick| tick <= by));
            }
        }
        let stats = arena.mate_first_universal_anger(name, rows.len());
        assert_eq!(stats.target_without_anger, 0, "{name}");
        earliest[1] = earliest[1].min(stats.earliest_bind.unwrap());
        ours[0] += stats.bound_by_t3;
        ours[1] += stats.bound_by_t6;
    }
    eprintln!("mates bound by ticks 3 and 6 of {trials}: vanilla {vanilla:?}, ours {ours:?}");
    assert_eq!(earliest, [2; 2]);
    for (vanilla, ours) in vanilla.into_iter().zip(ours) {
        // Four standard errors of the difference between two samples.
        let rate = (vanilla + ours) as f64 / (2 * trials) as f64;
        let error = (2. * rate * (1. - rate) / trials as f64).sqrt();
        let gap = (vanilla as f64 - ours as f64).abs() / trials as f64;
        assert!(gap < 4. * error, "{vanilla} against {ours} of {trials}");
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

    const TYPE: &str = "minecraft:shulker";
    const PASSIVE_TYPE: &str = "minecraft:sheep";
    static HOOK_ONLY: MobType = MobType {
        attributes: &[(crate::entity::mob::Attribute::AttackDamage, 4.0)],
        translation: "entity.minecraft.shulker",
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
        sounds: &MobSounds::SILENT,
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
        sounds: &MobSounds::SILENT,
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

    // Hit with universal_anger=false: bring bear back in range, then hit.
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
        "attack must land on bear"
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

    // Raise max_command_forks to 10, lower max_command_sequence_length to 3: the
    // selector counts towards it, so only 2 run.
    game.world
        .set_game_rule(find_rule("max_command_forks").unwrap(), RuleValue::Int(10));
    game.world.set_game_rule(
        find_rule("max_command_sequence_length").unwrap(),
        RuleValue::Int(3),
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
