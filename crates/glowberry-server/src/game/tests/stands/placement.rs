//! Two players, the same plot and the same clicks as the armour stand scripts.
use super::*;
use crate::entity::{BOBBERS, CRYSTALS};
use glowberry_protocol::packets::block::UseItem;

const AT: BlockPos = BlockPos::new(8, 80, 8);

fn plot() -> Replay {
    let mut r = Replay::new();
    r.step("plot");
    r.game.shared.config.spawn_protection.set(0);
    let mut admin = r.game.shared.admin.write().unwrap();
    admin.grant(r.game.players[0].uuid, "Alice".into(), 2);
    admin.deop(r.game.players[1].uuid);
    drop(admin);
    for index in 0..2 {
        r.game.set_game_mode(index, GameMode::Creative);
    }
    r
}

fn place(r: &mut Replay, who: usize, item: &str) {
    let stack = if item.starts_with('{') {
        ItemStack::from_nbt(&probe_tag(item)).unwrap()
    } else {
        ItemStack::decode(&mut Reader::new(&storage::bytes(item)), StackCodec::Trusted).unwrap()
    };
    r.game.world.set_block(AT, glowberry_data::block::AIR);
    r.game.players[who].inventory.set_slot(HOTBAR.start, stack);
    r.game.use_item_on(
        who,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos: BlockPos::new(8, 79, 8),
                face: Direction::Up,
                cursor: [0.5, 1., 0.5],
                inside: false,
                world_border: false,
            },
        },
    );
    r.game.send_block_changes();
}

#[test]
fn unprivileged_items_cannot_install_commands_or_spawn_data() {
    let mut r = plot();
    for id in ["command_block", "structure_block", "jigsaw"] {
        place(
            &mut r,
            1,
            &format!(
                r#"{{id:{id},components:{{"minecraft:block_entity_data":{{id:"minecraft:{id}",Command:"say unsafe"}}}}}}"#
            ),
        );
        assert!(r.game.world.block(AT).data().is_air(), "{id}");
    }
    place(
        &mut r,
        1,
        r#"{id:spawner,components:{"minecraft:block_entity_data":{id:"minecraft:mob_spawner",SpawnData:{entity:{id:command_block_minecart,Command:"say unsafe"}}}}}"#,
    );
    assert!(
        !r.game
            .world
            .block_entity(AT)
            .unwrap()
            .data
            .view_nbt(AT, r.game.world.game_time())
            .contains("SpawnData")
    );
    place(
        &mut r,
        1,
        r#"{id:oak_sign,components:{"minecraft:block_entity_data":{id:"minecraft:sign",allow_op_features:1b},"minecraft:sign_text_front":{messages:["hello","","",""]}}}"#,
    );
    let sign = r.game.world.block_entity(AT).unwrap().sign().unwrap();
    assert!(!sign.allows_commands());
    assert_eq!(
        sign.faces[1].list("messages").unwrap()[0].as_str(),
        Some("hello")
    );
}

fn recording(file: &str) -> Option<String> {
    let root = std::env::var_os("GLOWBERRY_PLACED_TRACE")?;
    Some(std::fs::read_to_string(std::path::PathBuf::from(root).join(file)).unwrap())
}

#[test]
fn placed_data_matches_vanilla() {
    let Some(trace) = recording("placed.txt") else {
        return;
    };
    let mut r = plot();
    let mut faults = Vec::new();
    let (placements, other) = trace.split_once("> plot dispenser").unwrap();
    for row in placements.split("> ").skip(1) {
        let (step, lines) = row.split_once('\n').unwrap();
        if step == "cmd gamemode survival Alice" {
            r.game.set_game_mode(0, GameMode::Survival);
        }
        let Some(args) = step.strip_prefix("place ") else {
            continue;
        };
        let (name, item) = args.split_once(' ').unwrap();
        let who = usize::from(name == "Bob");
        for client in &mut r.clients {
            while client.packets.try_recv().is_ok() {}
        }
        let wire = lines.lines().find_map(|s| s.strip_prefix("I ")).unwrap();
        place(&mut r, who, wire);
        let Some(expected) = lines
            .lines()
            .find_map(|s| s.strip_prefix("N 0 8 80 8 "))
            .map(probe_tag)
        else {
            assert!(r.game.world.block(AT).data().is_air(), "{step}");
            continue;
        };
        let mut actual = r
            .game
            .world
            .block_entity(AT)
            .map(|e| e.data.view_nbt(AT, r.game.world.game_time()))
            .unwrap_or_default();
        for key in ["x", "y", "z", "id"] {
            actual.remove(key);
        }
        if item.contains("run_command") {
            assert!(!format!("{actual:?}").contains("/say hello"));
        } else if actual != expected {
            faults.push(format!("{step}\nexpected {expected:?}\ngot {actual:?}"));
        }
        for client in &mut r.clients {
            let mut editor = false;
            let mut updates = Vec::new();
            while let Ok(body) = client.packets.try_recv() {
                match Reader::new(&body).varint().unwrap() {
                    clientbound::OPEN_SIGN_EDITOR => editor = true,
                    clientbound::BLOCK_ENTITY_DATA => updates.push(body),
                    _ => {}
                }
            }
            let prefix = format!("{} 1 entity 8, 80, 8 ", client.name);
            let sent = lines.lines().find_map(|line| line.strip_prefix(&prefix));
            let editing = lines.contains(&format!("{} 0 editor ", client.name));
            if editing != editor || updates.len() != usize::from(sent.is_some()) {
                faults.push(format!(
                    "{step} {} editor={editor} expected={editing}, {} updates expected {sent:?}",
                    client.name,
                    updates.len()
                ));
            }
            if let (Some(tag), [packet]) = (sent, updates.as_slice()) {
                let mut reader = Reader::new(packet);
                reader.varint().unwrap();
                reader.bytes(8).unwrap();
                reader.varint().unwrap();
                let data = glowberry_nbt::read_network(
                    reader.bytes(reader.remaining()).unwrap(),
                    glowberry_nbt::Limits::network(),
                )
                .unwrap();
                if item.contains("run_command") {
                    assert!(!format!("{data:?}").contains("/say hello"));
                } else if data != Tag::compound(probe_tag(tag)) {
                    faults.push(format!(
                        "{step} {} update {data:?} expected {tag}",
                        client.name
                    ));
                }
            }
        }
    }
    r.step("plot");
    for row in other.split("> ").skip(1) {
        let (step, lines) = row.split_once('\n').unwrap();
        if step.starts_with("watch ") {
            continue;
        }
        if step.starts_with("cmd item replace") {
            let wire = lines
                .lines()
                .find_map(|l| l.strip_prefix("H Alice main "))
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap();
            let stack =
                ItemStack::decode(&mut Reader::new(&storage::bytes(wire)), StackCodec::Trusted)
                    .unwrap();
            r.game.players[0].inventory.set_slot(HOTBAR.start, stack);
        } else {
            r.step(step);
        }
        for expected in lines
            .lines()
            .filter_map(|s| s.strip_prefix("N "))
            .filter_map(|s| s.split_once(" 8 80 8 "))
        {
            let mut actual = r
                .game
                .world
                .block_entity(AT)
                .map(|e| e.data.view_nbt(AT, r.game.world.game_time()))
                .unwrap_or_default();
            for key in ["x", "y", "z", "id"] {
                actual.remove(key);
            }
            if actual != probe_tag(expected.1) {
                faults.push(format!("{step}: {actual:?} expected {}", expected.1));
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn contacts_match_vanilla() {
    let Some(trace) = recording("gaps.txt") else {
        return;
    };
    let mut r = Replay::new();
    let mut faults = Vec::new();
    for scene in trace.split("> plot ").skip(1) {
        let (name, steps) = scene.split_once('\n').unwrap();
        r.step("plot");
        if name == "projectiles" {
            r.step("cmd setblock 8 80 9 sculk_sensor");
        }
        for row in steps.split("> ").skip(1) {
            let (step, lines) = row.split_once('\n').unwrap();
            if step.starts_with("watch ") {
                continue;
            }
            r.said.clear();
            if step == "Alice air" {
                r.game.use_equipped_item(
                    0,
                    UseItem {
                        hand: Hand::Main,
                        yaw: 0.,
                        pitch: 0.,
                        sequence: 1,
                    },
                );
            } else if let Some(ticks) = step.strip_prefix("trace ") {
                r.tick = 0;
                for tick in 1..=ticks.parse::<usize>().unwrap() {
                    r.game_tick();
                    if name == "honey" {
                        let stand = r.game.entities.stand(r.stands()[0]);
                        let expected = lines
                            .lines()
                            .find(|line| {
                                line.starts_with(&format!("E {tick} "))
                                    && line.contains(" armor_stand ")
                            })
                            .unwrap();
                        let nbt = probe_tag(expected.splitn(5, ' ').nth(4).unwrap());
                        for (key, values) in [("Pos", stand.pos), ("Motion", stand.vel)] {
                            for (value, want) in values.into_iter().zip(nbt.list(key).unwrap()) {
                                if (value - want.as_double().unwrap()).abs() > 1e-6 {
                                    faults
                                        .push(format!("{name} {tick} {key}: {value} vs {want:?}"));
                                }
                            }
                        }
                    }
                    if name == "falling" {
                        for pool in [crate::entity::FALLING_BLOCKS, crate::entity::TNT] {
                            let slot = r
                                .game
                                .entities
                                .all_slots()
                                .find(|s| s.pool() == pool)
                                .unwrap();
                            let (id, vel) = match pool {
                                crate::entity::FALLING_BLOCKS => {
                                    ("e1", r.game.entities.falling_block(slot).velocity)
                                }
                                crate::entity::TNT => ("e2", r.game.entities.tnt(slot).velocity),
                                _ => unreachable!(),
                            };
                            let expected = lines
                                .lines()
                                .find(|l| l.starts_with(&format!("K {tick} {id} ")))
                                .unwrap();
                            let [x, y, z] = vel;
                            if !expected.contains(&format!(" {x:.6},{y:.6},{z:.6} ")) {
                                faults.push(format!("{vel:?} vs {expected}"));
                            }
                        }
                    }
                    if name == "rose" {
                        let stand = r.game.entities.stand(r.stands()[0]);
                        let cow = r
                            .game
                            .entities
                            .all_slots()
                            .find(|s| s.is_mob() && !r.game.entities.removed(*s))
                            .unwrap();
                        let state = lines
                            .lines()
                            .filter(|l| l.starts_with("E ") && l.contains(" armor_stand "))
                            .take_while(|l| {
                                l.split_whitespace()
                                    .nth(1)
                                    .unwrap()
                                    .parse::<usize>()
                                    .unwrap()
                                    <= tick
                            })
                            .last()
                            .unwrap();
                        let want = probe_tag(state.splitn(5, ' ').nth(4).unwrap())
                            .list("active_effects")
                            .unwrap()[0]
                            .as_compound()
                            .unwrap()
                            .int("duration");
                        for (label, effects) in [
                            ("stand", &stand.effects),
                            ("cow", &r.game.entities.mob(cow).effects),
                            ("Alice", &r.game.players[0].effects),
                        ] {
                            let actual = effects
                                .iter()
                                .find(|v| v.id.name() == "minecraft:wither")
                                .map(|v| v.duration);
                            if actual != want {
                                faults.push(format!(
                                    "{label} wither at {tick} got {actual:?} expected {want:?}"
                                ));
                            }
                        }
                    }
                }
                if name == "fishing" && lines.contains("projectile_land") {
                    let slot = r
                        .game
                        .entities
                        .all_slots()
                        .find(|s| s.pool() == BOBBERS)
                        .unwrap();
                    if r.game.entities.bobber(slot).target()
                        != Some(r.game.entities.stand(r.stands()[0]).id)
                    {
                        faults.push("hook missed stand".into());
                    }
                }
            } else {
                r.step(step);
            }
            if name == "fishing" && step == "tick 1" {
                let stand = r.game.entities.stand(r.stands()[0]);
                if !lines.contains(&format!("K 1 e1 8.500000,80.000000,{:.6} ", stand.pos[2])) {
                    faults.push(format!("reeled in to {:?}", stand.pos));
                }
            }
            if name == "dust"
                && let Some(block) = lines.lines().find_map(|l| l.strip_prefix("B 0 8 80 8 "))
                && r.game.world.block(AT) != probe_block(block)
            {
                faults.push(format!("{step} expected {block}"));
            }
            if name == "projectiles" {
                let expected = lines
                    .lines()
                    .filter(|l| l.contains(" projectile_shoot "))
                    .map(|l| l.rsplit_once(' ').unwrap().0)
                    .collect::<Vec<_>>();
                let actual = r
                    .said
                    .iter()
                    .filter(|l| l.contains(" projectile_shoot "))
                    .map(String::as_str)
                    .collect::<Vec<_>>();
                if actual != expected {
                    faults.push(format!("{step} got {actual:?} expected {expected:?}"));
                }
            }
        }
        if name == "crystal" {
            let crystals = r
                .game
                .entities
                .all_slots()
                .filter(|s| s.pool() == CRYSTALS)
                .map(|s| r.game.entities.crystal(s))
                .collect::<Vec<_>>();
            assert_eq!(crystals.len(), scene.matches("Alice 0 add ").count());
            assert!(crystals[0].base && !crystals[1].base);
            assert_eq!(crystals[1].beam, Some(BlockPos::new(1, 2, 3)));
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn hostile_data_cannot_move_a_block_or_overflow_a_machine() {
    let mut r = plot();
    for value in [
        format!("\"{}\"", "x".repeat(65500)),
        format!("{}0{}", "{a:".repeat(20), "}".repeat(20)),
    ] {
        let item = format!(
            r#"{{id:hopper,components:{{"minecraft:block_entity_data":{{id:"minecraft:hopper",TransferCooldown:45,x:1000,unknown:{value}}}}}}}"#
        );
        place(&mut r, 1, &item);
        let nbt = r
            .game
            .world
            .block_entity(AT)
            .unwrap()
            .data
            .view_nbt(AT, r.game.world.game_time());
        assert_eq!(nbt.int("x"), Some(AT.x));
        assert_ne!(nbt.int("TransferCooldown"), Some(45));
        assert!(!nbt.contains("unknown"));
    }
    place(
        &mut r,
        1,
        r#"{id:furnace,components:{"minecraft:block_entity_data":{id:"minecraft:furnace",lit_time_remaining:2,cooking_time_spent:2147483647,cooking_total_time:1},"minecraft:container":[{slot:0,item:{id:"minecraft:iron_ore",count:1}}]}}"#,
    );
    r.game_tick();
}

#[test]
fn a_dispenser_places_shulker_loot_but_cannot_create_another_block_entity() {
    let mut r = plot();
    r.step(r#"cmd setblock 8 80 9 dispenser[facing=north]{Items:[{Slot:0b,id:"minecraft:shulker_box",count:1,components:{"minecraft:block_entity_data":{id:"minecraft:shulker_box",LootTable:"minecraft:chests/simple_dungeon",Command:"say unsafe"}}}]}"#);
    r.step("cmd setblock 8 80 10 redstone_block");
    r.step("tick 6");
    let nbt = r
        .game
        .world
        .block_entity(AT)
        .unwrap()
        .data
        .view_nbt(AT, r.game.world.game_time());
    assert_eq!(nbt.str("id"), Some("minecraft:shulker_box"));
    assert_eq!(
        nbt.str("LootTable"),
        Some("minecraft:chests/simple_dungeon")
    );
    assert!(!nbt.contains("Command"));
}
