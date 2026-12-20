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

/// Vanilla black-box recordings (`wind.py`, `wc-v.json`, `probe_bb_out.json`)
/// show a wind charge breaking a chorus flower leaves the dropped flower within
/// ~2.5 blocks (always within 4 blocks) because the wind burst runs before the
/// block's projectile hit spawns the new item.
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

    fn shutdown(self) {
        self.game.shutdown();
    }
}

#[test]
fn universal_anger_matches_vanilla_matrix() {
    let mut arena = AngerArena::open();
    // Deterministic matrix with an immediate mode switch (0-tick delay),
    // matching vanilla's 0.0s black-box probe where every neutral mob resets
    // `angry_at` under `universal_anger = true` before any scan binds it back.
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
            let got = arena.run(mob, how, ua, forgive, 0).unwrap();
            assert_eq!(
                got,
                (exp_b, exp_a),
                "mob={mob} how={how} ua={ua} forgive={forgive}"
            );
        }
    }
    arena.shutdown();
}

/// Under `universal_anger = true`, a delay between the hit and the attacker
/// leaving survival produces a probabilistic split in vanilla: iron golems roll
/// a 1-in-5 scan per 2-tick goal update (so ~51% stay unbound at 6 ticks / 0.3s,
/// matching vanilla's 11/22), while endermen bind after 5 goal updates (9-10
/// ticks, matching vanilla's tick-stepped 9-10 tick binding, 10/10 at 0.15s,
/// 9/22 live in `anger2.py` and 0/10 at 0.6s).
#[test]
fn universal_anger_rates_match_vanilla() {
    let mut arena = AngerArena::open();

    // Iron golem across 40 seeds at 6 ticks (0.3s): turns on bystander ~half
    // the time in creative, dead/forgive=true and dead/forgive=false.
    for (how, forgive) in [("creative", true), ("dead", true), ("dead", false)] {
        let mut bystander_hits = 0usize;
        for seed in 1..=40u64 {
            arena.game.rng = crate::rng::Rng::seeded(seed * 7919 + 17);
            let (got_b, got_a) = arena.run("iron_golem", how, true, forgive, 6).unwrap();
            if got_b {
                bystander_hits += 1;
                assert!(!got_a, "golem bound to B should not return to A");
            } else if how == "dead" && !forgive {
                assert!(got_a, "unbound-to-B golem with forgive=false must keep A");
            } else {
                assert!(!got_a, "forgiven golem must not hurt A later");
            }
        }
        assert!(
            (10..=30).contains(&bystander_hits),
            "iron_golem {how}/forgive={forgive} bystander rate {bystander_hits}/40 outside vanilla ~50% band"
        );
    }

    // Enderman: 100% turns on bystander before 9 ticks (matching vanilla's
    // 10/10 at 0.15s), splits around half across the 9..=10 tick AGGRO_UPDATES
    // boundary (matching vanilla's tick-stepped 9-10 tick binding and 9/22 live
    // rate), and 0% at 12 ticks (0.6s).
    for trial in 0..8u64 {
        arena.game.rng = crate::rng::Rng::seeded(trial * 31 + 1);
        let (got_b, got_a) = arena.run("enderman", "creative", true, true, 5).unwrap();
        assert_eq!((got_b, got_a), (true, false), "enderman at 5 ticks");
    }
    let mut enderman_hits = 0usize;
    for trial in 0..40usize {
        arena.game.rng = crate::rng::Rng::seeded((trial as u64 + 1) * 1009);
        // Alternate 9 and 10 ticks across consecutive entity ids to mirror
        // live packet timing straddling vanilla's 9-10 tick binding boundary.
        let delay = 9 + (trial % 2);
        let (got_b, got_a) = arena
            .run("enderman", "creative", true, true, delay)
            .unwrap();
        assert!(!got_a);
        if got_b {
            enderman_hits += 1;
        }
    }
    assert!(
        (8..=32).contains(&enderman_hits),
        "enderman creative ua=true bystander rate {enderman_hits}/40 outside vanilla ~41-50% band"
    );
    let (got_b, got_a) = arena.run("enderman", "creative", true, true, 12).unwrap();
    assert_eq!((got_b, got_a), (false, false), "enderman at 12 ticks");
    let (got_b, got_a) = arena.run("enderman", "dead", true, false, 12).unwrap();
    assert_eq!(
        (got_b, got_a),
        (false, true),
        "enderman dead/forgive=false at 12 ticks keeps A"
    );

    arena.shutdown();
}

/// Gated replay against a black-box vanilla `universal_anger` JSON recording
/// (e.g. `GLOWBERRY_ANGER_TRACE=/tmp/build/issue85/scratch2/an2-v.json`).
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
        let Some(immediate) = arena.run(mob, how, ua, forgive, 0) else {
            continue;
        };
        if !ua {
            assert_eq!(immediate, first, "replay mismatch on {case}");
        } else {
            // Under universal_anger, 0-tick switch always turns on B, while a
            // longer delay lets the mob bind to A first (matching vanilla rows
            // where the mob bound during the live wait).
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

    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-hook-{}", Uuid::new_v4())));
    let mut registry = crate::entity::mob::MobRegistry::empty();
    registry.register(TYPE, &HOOK_ONLY);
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
    let state = anger(game.entities.mob(slot)).expect("hook-only mob must anger on hit");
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

    // Hit with universal_anger=true then immediate creative: resets angry_at and
    // turns on bystander Bob.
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
    let state = anger(game.entities.mob(slot)).expect("universal anger must set expiry");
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
