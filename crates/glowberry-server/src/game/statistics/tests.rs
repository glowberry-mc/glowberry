use crate::{
    game::{
        Game, Joining, commands,
        entity_chunks::tests::{join_probe, load, open_game},
    },
    net::{OutboundReceiver, play_channel},
    player_data::Statistics,
    world::chunk::ChunkPos,
};
use glowberry_data::{ItemId, block};
use glowberry_protocol::{
    Clientbound, Reader,
    item::{Component, ComponentType, ItemStack},
    packets::{
        block::{BlockPos, Hand},
        play,
    },
};
use std::time::{Duration, Instant};

fn counters(bytes: &[u8]) -> Vec<(i32, i32, i32)> {
    let mut input = Reader::new(bytes);
    let mut entries: Vec<_> = (0..input.varint().unwrap())
        .map(|_| {
            (
                input.varint().unwrap(),
                input.varint().unwrap(),
                input.varint().unwrap(),
            )
        })
        .collect();
    assert_eq!(input.remaining(), 0);
    entries.sort_unstable();
    entries
}

fn compare_packet(game: &mut Game, packets: &mut OutboundReceiver, hex: &str) {
    game.handle_packet(
        0,
        play::Serverbound::ClientCommand(play::ClientCommand::RequestStats),
    );
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    while let Ok(body) = packets.try_recv() {
        let mut input = Reader::new(&body);
        if input.varint().unwrap() == play::AwardStats::ID {
            assert_eq!(
                counters(&body[body.len() - input.remaining()..]),
                counters(&bytes)
            );
            return;
        }
    }
    panic!("missing statistics packet");
}

fn reconnect(game: &mut Game) -> OutboundReceiver {
    let (out, packets) = play_channel();
    let player = &game.players[0];
    let join = Joining {
        conn: player.conn + 1,
        uuid: player.uuid,
        name: player.name.clone(),
        ip: std::net::Ipv4Addr::LOCALHOST.into(),
        properties: Vec::new(),
        client: Default::default(),
        out,
    };
    game.leave(player.conn, None);
    game.begin_join(join);
    let deadline = Instant::now() + Duration::from_secs(10);
    while game.players.is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
        game.world.tick();
        game.finish_joins();
    }
    packets
}

#[test]
fn statistics_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_STATS_TRACE") else {
        return;
    };
    let recording = std::fs::read_to_string(path).unwrap();
    let (actions, json) = recording.split_once("json ").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let pos = [8.5, 100., 8.756];
    let mut packets = join_probe(&mut game, pos);
    let player = &mut game.players[0];
    let uuid = player.uuid;
    player.awaiting_teleport = None;
    player.on_ground = true;
    game.shared
        .admin
        .write()
        .unwrap()
        .op(uuid, player.name.clone());
    player.tick_statistics(&game.entities);
    game.tick_sleep(0);
    game.moved(0, [8.5, 100., 8.5], true);
    let inventory = &mut game.players[0].inventory;
    for slot in 9..45 {
        inventory.set_slot(slot, stack("stone", 64));
    }
    inventory.set_slot(36, stack("dirt", 62));
    game.spawn_item(pos, [0.; 3], stack("dirt", 7), 0, None);
    game.pick_up_items(0);
    for line in actions.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["partial", left, held] => {
                let inv = &mut game.players[0].inventory;
                assert_eq!(inv.main_hand().count(), held.parse::<i32>().unwrap());
                let items = game.entities.items_in(&game.players[0].hitbox());
                assert_eq!(
                    game.entities.item(items[0]).stack.count(),
                    left.parse::<i32>().unwrap()
                );
                game.players[0].inventory.set_slot(36, stack("dirt", 63));
                game.drop_from_player(0, stack("dirt", 1), false);
                game.players[0].inventory.set_slot(37, ItemStack::EMPTY);
                game.pick_up_items(0);
                let at = BlockPos::new(8, 100, 9);
                game.world.set_block(at, block::DIRT);
                assert!(game.destroy_block(0, at));
                game.players[0].inventory.set_slot(36, stack("apple", 1));
                game.start_eating(0, Hand::Main, 36);
                assert!(game.players[0].draw.is_none());
            }
            ["before" | "packet", hex] => compare_packet(&mut game, &mut packets, hex),
            [
                "xp",
                level,
                total,
                progress,
                points,
                damage,
                ref action @ ..,
            ] => {
                match action {
                    ["repair"] => {
                        game.players[0].inventory.set_slot(
                            36,
                            crate::game::bows::tests::enchanted("iron_pickaxe", "mending", 1)
                                .with_component(
                                    ComponentType::from_name("minecraft:damage").unwrap(),
                                    Some(Component::Integer(5)),
                                ),
                        );
                        game.add_experience_orb(pos, 6);
                        game.pick_up_orbs();
                    }
                    ["reconnect"] => packets = reconnect(&mut game),
                    ["death"] => game.kill(0),
                    _ => commands::execute(&mut game, 0, &action.join(" ").replace("Tester", "@s")),
                }
                let xp = game.players[0].experience;
                assert_eq!(
                    (xp.level, xp.total, xp.points()),
                    (
                        level.parse().unwrap(),
                        total.parse().unwrap(),
                        points.parse().unwrap()
                    ),
                    "{line}"
                );
                assert_eq!(xp.progress, progress.parse::<f32>().unwrap(), "{line}");
                assert_eq!(
                    game.players[0]
                        .inventory
                        .main_hand()
                        .integer_component("minecraft:damage", Some(0))
                        .unwrap_or_default(),
                    damage.parse::<i32>().unwrap(),
                    "{line}"
                );
            }
            _ => panic!("{line}"),
        }
    }
    game.save_and_flush();
    let saved = std::fs::read(dir.path().join(Statistics::path(uuid.as_u128()))).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&saved).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
    game.shutdown();
}

fn stack(name: &str, count: i32) -> ItemStack {
    ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
}

fn ticks(game: &mut Game, count: usize) {
    for _ in 0..count {
        game.ticks += 1;
        game.players[0].tick_statistics(&game.entities);
        game.tick_sleep(0);
    }
}

fn travel(game: &mut Game, y: f64, z: f64, ground: bool) {
    let p = &mut game.players[0];
    let from = std::mem::replace(&mut p.position, [8.5, y, z]);
    let was_grounded = std::mem::replace(&mut p.on_ground, ground);
    game.moved(0, from, was_grounded);
}

fn click(game: &mut Game, slot: i16, shift: bool) {
    use glowberry_protocol::{
        item::HashedStack,
        packets::inventory::{ContainerClick, ContainerInput},
    };
    let id = game.players[0]
        .open_container
        .as_ref()
        .map_or(0, |menu| menu.id());
    game.handle_packet(
        0,
        play::Serverbound::ContainerClick(ContainerClick {
            container_id: id,
            state_id: 0,
            slot,
            button: 0,
            input: if shift {
                ContainerInput::QuickMove
            } else {
                ContainerInput::Pickup
            },
            changed_slots: Default::default(),
            carried_item: HashedStack::from_stack(&ItemStack::EMPTY).unwrap(),
        }),
    );
}

fn interact(game: &mut Game, action: &str) {
    use glowberry_protocol::packets::block::{BlockHit, UseItemOn};
    let creative = action.starts_with("creative_");
    game.players[0].game_mode = if creative {
        play::GameMode::Creative
    } else {
        play::GameMode::Survival
    };
    let (state, item, y) = match action
        .trim_start_matches("survival_")
        .trim_start_matches("creative_")
    {
        "place_stone" => (block::STONE, stack("stone", 5), 99),
        "pot_flower" => (block::FLOWER_POT, stack("poppy", 2), 100),
        "unpot" => (block::POTTED_POPPY, ItemStack::EMPTY, 100),
        "campfire" => (block::CAMPFIRE, stack("beef", 2), 100),
        "cauldron_fill" => (block::CAULDRON, stack("water_bucket", 1), 100),
        "anchor" => (block::RESPAWN_ANCHOR, stack("glowstone", 2), 100),
        "composter" => (block::COMPOSTER, stack("pumpkin_pie", 2), 100),
        "hive_shears" => (
            block::BEEHIVE
                .with(glowberry_data::property::HONEY_LEVEL, 5)
                .unwrap(),
            stack("shears", 1),
            100,
        ),
        "tune" => (block::NOTE_BLOCK, ItemStack::EMPTY, 100),
        "till" => (block::DIRT, stack("iron_hoe", 1), 99),
        _ => panic!("{action}"),
    };
    let pos = BlockPos::new(6, y, 8);
    game.world.set_block(BlockPos::new(6, 100, 8), block::AIR);
    game.world.set_block(pos, state);
    game.players[0].inventory.set_slot(36, item);
    game.use_item_on(
        0,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos,
                face: glowberry_data::property::Direction::Up,
                cursor: [0.5, 1., 0.5],
                inside: false,
                world_border: false,
            },
        },
    );
}

fn trade(game: &mut Game) {
    use crate::entity::mob::villager::Offer;
    let slot = game
        .summon("minecraft:villager", [9.5, 100., 8.5], Default::default())
        .unwrap();
    let villager = game.entities.mob_mut(slot).villager_mut().unwrap();
    villager.set_profession("minecraft:farmer");
    villager.offers = Some(vec![Offer {
        buy: stack("emerald", 1),
        buy_b: ItemStack::EMPTY,
        sell: stack("bread", 6),
        uses: 0,
        max_uses: 10,
        reward_exp: true,
        special_price: 0,
        demand: 0,
        price_multiplier: 0.05,
        xp: 1,
    }]);
    game.players[0].inventory.set_slot(36, stack("emerald", 2));
    // The probe constructs the menu directly, skipping the opening award.
    let before = game.players[0].statistics.clone();
    assert!(game.use_villager(0, slot, true));
    game.players[0].statistics = before;
    game.select_trade(0, 0);
    click(game, 2, true);
    game.close_open_container(0, false);
}

fn workstation(game: &mut Game, action: &str) {
    let pos = BlockPos::new(10, 100, 8);
    let anvil = action == "anvil";
    game.world.set_block(
        pos,
        if anvil {
            block::ANVIL
        } else {
            block::STONECUTTER
        },
    );
    let before = game.players[0].statistics.clone();
    game.open_menu(0, pos);
    game.players[0].statistics = before;
    let menu = game.players[0].open_container.as_mut().unwrap();
    let id = menu.id();
    menu.carried = if anvil {
        stack("iron_sword", 1)
    } else {
        stack("stone", if action == "stonecutter" { 1 } else { 2 })
    };
    click(game, 0, false);
    if anvil {
        game.players[0].experience.level = 30;
        game.rename_item(0, "Blade");
        click(game, 2, true);
    } else {
        let row = glowberry_data::recipes::stonecutting(ItemId::from_name("stone").unwrap())
            .position(|(id, _)| id.name() == "minecraft:chiseled_stone_bricks")
            .unwrap();
        game.workstation_button(0, id, row as i32);
        click(game, 1, action == "stonecutter");
    }
    game.close_open_container(0, false);
}

const START: [f64; 3] = [8.5, 100., 8.5];

fn items_and_blocks(game: &mut Game, check: &mut impl FnMut(&Game, &str)) {
    let worn = stack("iron_pickaxe", 1).with_component(
        ComponentType::from_name("minecraft:damage").unwrap(),
        Some(Component::Integer(249)),
    );
    for (name, tool, state) in [
        ("mine_pickaxe", stack("iron_pickaxe", 1), block::STONE),
        ("mine_hand", ItemStack::EMPTY, block::STONE),
        ("mine_dirt_pickaxe", stack("iron_pickaxe", 1), block::DIRT),
        ("break_tool", worn, block::STONE),
        ("mine_iron_sword", stack("iron_sword", 1), block::STONE),
        ("mine_shears", stack("shears", 1), block::STONE),
        ("mine_stick", stack("stick", 1), block::STONE),
        ("mine_iron_pickaxe", stack("iron_pickaxe", 1), block::TORCH),
    ] {
        let pos = BlockPos::new(8, 100, 10);
        game.world.set_block(pos, state);
        game.players[0].inventory.set_slot(36, tool);
        assert!(game.destroy_block(0, pos));
        check(game, name);
    }
    for (label, mob, weapon, delay) in [
        ("hit_pig", "minecraft:pig", "iron_sword", 40),
        ("hit_stick", "minecraft:cow", "stick", 20),
    ] {
        let slot = game
            .summon(mob, [8.5, 100., 9.5], Default::default())
            .unwrap();
        let id = game.entities.mob(slot).id;
        game.players[0].tracking.insert(id);
        game.players[0].inventory.set_slot(36, stack(weapon, 1));
        game.players[0].update_attack_item(game.ticks);
        ticks(game, delay);
        game.attack(0, id);
        check(game, label);
    }
    for action in [
        "place_stone",
        "survival_pot_flower",
        "survival_unpot",
        "survival_campfire",
        "survival_cauldron_fill",
        "survival_anchor",
        "survival_composter",
        "survival_hive_shears",
        "creative_pot_flower",
        "creative_unpot",
        "creative_campfire",
        "creative_cauldron_fill",
        "creative_anchor",
        "creative_composter",
        "creative_hive_shears",
        "tune",
        "till",
    ] {
        interact(game, action);
        check(game, action);
    }
    game.players[0].inventory.set_slot(36, stack("snowball", 4));
    game.use_equipped_item(
        0,
        glowberry_protocol::packets::block::UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.,
            pitch: 0.,
        },
    );
    check(game, "snowball");
    game.drop_from_player(0, stack("cobblestone", 20), false);
    check(game, "drop_stack");
    for (label, count) in [("shift_craft", 2), ("click_craft", 1)] {
        game.players[0]
            .inventory
            .set_slot(36, stack("oak_log", count));
        click(game, 36, false);
        click(game, 1, false);
        click(game, 0, count == 2);
        check(game, label);
    }
    click(game, 36, false);
}

fn movement(game: &mut Game, check: &mut impl FnMut(&Game, &str)) {
    ticks(game, 1);
    game.players[0].sprinting = true;
    travel(game, 100., 9.5, true);
    check(game, "sprint");
    game.players[0].sprinting = false;
    game.players[0].sneaking = true;
    ticks(game, 2);
    travel(game, 100., 10., true);
    check(game, "crouch");
    game.players[0].sneaking = false;
    game.players[0].flying = true;
    for (label, y, z) in [
        ("fly_small", 101., 10.2),
        ("fly_vertical", 102., 10.6),
        ("fly_horizontal", 102., 11.6),
    ] {
        travel(game, y, z, false);
        check(game, label);
    }
    game.players[0].flying = false;
    game.players[0].position = START;
    let feet = BlockPos::new(8, 100, 8);
    game.world.set_block(feet, block::LADDER);
    ticks(game, 2);
    travel(game, 100.6, 8.5, false);
    check(game, "climb");
    for mode in ["wade", "underwater", "swim"] {
        for z in 8..=10 {
            game.world.set_block(BlockPos::new(8, 100, z), block::WATER);
            game.world.set_block(
                BlockPos::new(8, 101, z),
                if mode == "wade" {
                    block::AIR
                } else {
                    block::WATER
                },
            );
        }
        game.players[0].position = START;
        game.players[0].on_ground = true;
        game.players[0].sprinting = mode == "swim";
        game.tick_movement(0);
        ticks(game, 4);
        travel(game, 100.3, 8.9, false);
        check(game, mode);
        if mode == "underwater" {
            travel(game, 100.7, 9.2, false);
            check(game, "surface");
            game.tick_movement(0);
            ticks(game, 1);
            travel(game, 100.1, 9.5, false);
            check(game, "dive");
        }
    }
    for z in 8..=10 {
        for y in 100..=101 {
            game.world.set_block(BlockPos::new(8, y, z), block::AIR);
        }
    }
    game.players[0].sprinting = false;
    game.players[0].position = [8.5, 105., 8.5];
    // The recorder ticks here too, which takes the player out of the water.
    game.tick_movement(0);
    game.players[0].inventory.set_slot(6, stack("elytra", 1));
    game.start_gliding(0);
    ticks(game, 5);
    travel(game, 104.7, 8.9, false);
    check(game, "glide");
    game.players[0].motion = Default::default();
    game.players[0].vitals.fall_distance = 0.;
    game.players[0].position = [8.5, 104., 8.5];
    ticks(game, 26);
    let mut speed = 0.;
    let mut y = 104.;
    while y > 100. {
        speed = (speed - 0.08) * 0.98;
        y = f64::max(100., y + speed);
        travel(game, y, 8.5, y == 100.);
        ticks(game, 1);
    }
    check(game, "fall");
    let horse = game
        .summon("minecraft:skeleton_horse", START, Default::default())
        .unwrap();
    game.players[0].controls.vehicle = game.entities.mob(horse).id;
    game.players[0].last_tick_position = START;
    ticks(game, 2);
    check(game, "mounted");
    game.players[0].position = [8.5, 100.3, 8.9];
    ticks(game, 1);
    check(game, "ride");
    game.players[0].controls.vehicle = 0;
    game.players[0].position = START;
    ticks(game, 1);
}

#[test]
fn action_statistics_match_vanilla() {
    use glowberry_data::DamageKind;
    let Some(path) = std::env::var_os("GLOWBERRY_STATS_ACTIONS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let mut packets = join_probe(&mut game, START);
    let p = &mut game.players[0];
    p.awaiting_teleport = None;
    p.spawn_protection = 0;
    p.on_ground = true;
    p.game_mode = play::GameMode::Survival;
    game.shared
        .admin
        .write()
        .unwrap()
        .op(p.uuid, p.name.clone());
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    for x in 5..12 {
        for z in 6..12 {
            game.world.set_block(BlockPos::new(x, 99, z), block::STONE);
        }
    }
    let mut lines = trace.lines();
    let mut check = |game: &Game, label: &str| {
        let line = lines.next().unwrap().strip_prefix("case ").unwrap();
        let (name, json) = line.split_once(' ').unwrap();
        assert_eq!(name, label);
        let bytes = game
            .players
            .last()
            .unwrap()
            .statistics
            .clone()
            .merge(None)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            serde_json::from_str::<serde_json::Value>(json).unwrap(),
            "{label}"
        );
    };
    ticks(&mut game, 1);
    check(&game, "start");
    items_and_blocks(&mut game, &mut check);
    movement(&mut game, &mut check);
    let pig = game
        .summon("minecraft:pig", [9.5, 100., 9.5], Default::default())
        .unwrap();
    let attacker = (game.players[0].entity_id, START);
    game.damage_mob(
        pig,
        100.,
        "minecraft:player_attack",
        Some(attacker),
        0,
        false,
    );
    check(&game, "kill_pig_source");
    while packets.try_recv().is_ok() {}
    trade(&mut game);
    check(&game, "trade");
    for action in ["stonecutter", "stonecutter_click", "anvil"] {
        workstation(&mut game, action);
        check(&game, action);
    }
    let pos = [12.5, 100., 8.5];
    let zombie = game
        .summon("minecraft:zombie", pos, Default::default())
        .unwrap();
    let source = Some((game.entities.mob(zombie).id, pos));
    game.hurt_from(0, DamageKind::MobAttack, 3., source);
    check(&game, "zombie_hit");
    game.hurt_from(0, DamageKind::MobAttack, 100., source);
    check(&game, "zombie_kill");
    let _other = join_probe(&mut game, START);
    let p = &mut game.players[1];
    p.spawn_protection = 0;
    p.awaiting_teleport = None;
    p.tick_statistics(&game.entities);
    game.tick_sleep(1);
    game.hurt_from(1, DamageKind::MobAttack, 3., source);
    game.hurt(1, DamageKind::Fall, 100.);
    check(&game, "assisted_fall");
    assert!(lines.next().is_none());
    game.shutdown();
}
