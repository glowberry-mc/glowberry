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
    Some(crate::checks::read_recording(
        &std::path::PathBuf::from(root).join(file),
    ))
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
    let mut scenes = 0;
    for scene in trace.split("> plot ").skip(1) {
        scenes += 1;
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
    if scenes == 0 {
        crate::checks::incomplete_recording("no scenes in gaps.txt");
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn hostile_data_cannot_move_a_block_or_overflow_a_machine() {
    let mut r = plot();
    r.game.set_game_mode(1, GameMode::Survival);
    for value in [
        format!("\"{}\"", "x".repeat(65500)),
        format!("{}0{}", "{a:".repeat(20), "}".repeat(20)),
    ] {
        let item = format!(
            r#"{{id:hopper,components:{{"minecraft:block_entity_data":{{id:"minecraft:hopper",TransferCooldown:45,x:1000,unknown:{value}}}}}}}"#
        );
        place(&mut r, 1, &item);
        assert!(r.game.world.block(AT).data().is_air());
        assert!(!r.game.players[1].inventory.slot(HOTBAR.start).is_empty());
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

#[test]
fn saved_times_and_weights_cannot_overflow_on_tick() {
    let mut r = plot();
    place(
        &mut r,
        1,
        r#"{id:vault,components:{"minecraft:block_entity_data":{id:"minecraft:vault",server_data:{state_updating_resumes_at:-9223372036854775808L}}}}"#,
    );
    assert_eq!(
        r.game
            .world
            .block_entity(AT)
            .unwrap()
            .data
            .view_nbt(AT, 0)
            .compound("server_data")
            .unwrap()
            .long("state_updating_resumes_at"),
        Some(i64::MIN)
    );
    r.game.tick_vault(AT);
    for (phase, when) in [
        ("waiting_for_reward_ejection", i64::MAX),
        ("ejecting_reward", i64::MIN),
    ] {
        r.step("cmd setblock 8 80 8 air");
        r.step(&format!("cmd setblock 8 80 8 trial_spawner[trial_spawner_state={phase}]{{cooldown_ends_at:{when}L,target_cooldown_length:1}}"));
        assert_eq!(
            r.game
                .world
                .block_entity(AT)
                .unwrap()
                .data
                .view_nbt(AT, 0)
                .long("cooldown_ends_at"),
            Some(when)
        );
        r.game.tick_trial_spawner(AT);
    }
    r.step("cmd setblock 8 80 8 vault[vault_state=ejecting]{server_data:{total_ejections_needed:-2147483648,items_to_eject:[{id:stone}]}}");
    r.game.tick_vault(AT);
    r.step("cmd setblock 8 80 8 trial_spawner{normal_config:{spawn_potentials:[{weight:2147483647,data:{entity:{id:pig}}},{weight:1,data:{entity:{id:cow}}}]}}");
    r.game.tick_trial_spawner(AT);
    assert!(
        r.game
            .world
            .block_entity(AT)
            .unwrap()
            .data
            .view_nbt(AT, 0)
            .compound("spawn_data")
            .unwrap()
            .compound("entity")
            .unwrap()
            .is_empty()
    );
    assert!(
        r.game
            .spawner_point(AT, 4., &probe_tag("{Pos:[1.0e100d,80d,8d]}"))
            .is_none()
    );
}

fn output_after_placement(item: &str, expected: i32) {
    let mut r = plot();
    let reader = BlockPos::new(8, 80, 9);
    r.step("cmd setblock 8 80 9 comparator[facing=north]");
    r.step("tick 3");
    place(&mut r, 0, item);
    let scheduled = r
        .game
        .world
        .trace
        .as_ref()
        .unwrap()
        .iter()
        .any(|event| matches!(event,Traced::Scheduled(pos,_,2,_) if *pos==reader));
    assert_eq!(scheduled, expected != 0, "{item}");
    let mut first = None;
    while let Ok(packet) = r.clients[0].packets.try_recv() {
        let mut bytes = Reader::new(&packet);
        if bytes.varint().unwrap() == clientbound::BLOCK_UPDATE
            && bytes.i64().unwrap() == AT.packed()
        {
            first = Some(bytes.varint().unwrap());
            break;
        }
    }
    let state = r.game.world.block(AT);
    assert_eq!(first, Some(i32::from(state.id())), "{item}");
    for signal in [0, expected] {
        r.game_tick();
        let data = r
            .game
            .world
            .block_entity(reader)
            .unwrap()
            .data
            .view_nbt(reader, 0);
        assert_eq!(data.int("OutputSignal"), Some(signal), "{item}");
    }
}

#[test]
fn a_dispensed_filled_box_reaches_the_comparator() {
    let mut r = plot();
    // To the side, as the dispenser wakes whatever it can reach in line.
    let reader = BlockPos::new(9, 80, 8);
    r.step("cmd setblock 9 80 8 comparator[facing=west]");
    r.step("cmd setblock 8 80 7 dispenser[facing=south]{Items:[{Slot:0b,id:shulker_box,components:{\"minecraft:container\":[{slot:0,item:{id:diamond,count:64}}]}}]}");
    r.step("cmd setblock 8 80 6 redstone_block");
    r.step("tick 8");
    assert!(r.game.world.block(AT).block().data().has_analog_output());
    let data = &r.game.world.block_entity(reader).unwrap().data;
    assert_eq!(data.view_nbt(reader, 0).int("OutputSignal"), Some(1));
}

#[test]
fn a_filled_block_appears_complete_before_the_comparator_tick() {
    for (item, signal) in [
        (
            r#"{id:chest,components:{"minecraft:container":[{slot:0,item:{id:diamond,count:64}}]}}"#,
            1,
        ),
        (
            r#"{id:lectern,components:{"minecraft:block_entity_data":{id:lectern,Book:{id:writable_book}}}}"#,
            15,
        ),
        (
            r#"{id:jukebox,components:{"minecraft:block_entity_data":{id:jukebox,RecordItem:{id:music_disc_cat}}}}"#,
            2,
        ),
    ] {
        output_after_placement(item, signal);
    }
}

#[test]
fn first_update_and_comparator_timing_match_vanilla() {
    let Some(trace) = recording("placing.txt") else {
        return;
    };
    for scene in trace.split("> plot ").skip(2) {
        let wire = scene
            .lines()
            .filter_map(|line| line.strip_prefix("H Alice main "))
            .filter_map(|s| s.split_whitespace().next())
            .find(|&s| s != "-")
            .unwrap();
        let expected = scene
            .lines()
            .find_map(|l| l.strip_prefix("N 2 8 80 9 "))
            .map_or(0, |nbt| probe_tag(nbt).int("OutputSignal").unwrap());
        assert_eq!(scene.contains("T 0 8 80 9 block"), expected != 0);
        output_after_placement(wire, expected);
    }
}

#[test]
fn roses_spare_invulnerable_bodies() {
    for protected in [false, true] {
        let mut r = plot();
        r.step("cmd setblock 8 79 8 dirt");
        r.step("cmd setblock 8 80 8 wither_rose");
        for kind in ["armor_stand", "cow"] {
            r.step(&format!(
                "cmd summon {kind} 8.5 80 8.5 {{NoAI:1b,Invulnerable:{}b}}",
                u8::from(protected)
            ));
        }
        r.game_tick();
        let cow = r
            .game
            .entities
            .all_slots()
            .find(|s| s.is_mob() && !r.game.entities.removed(*s))
            .unwrap();
        assert_eq!(
            r.game.entities.stand(r.stands()[0]).is(Flags::INVULNERABLE),
            protected
        );
        assert_eq!(r.game.entities.mob(cow).flags.invulnerable(), protected);
        for effects in [
            &r.game.entities.stand(r.stands()[0]).effects,
            &r.game.entities.mob(cow).effects,
        ] {
            assert_eq!(effects.level("minecraft:wither"), u16::from(!protected));
        }
    }
}

#[test]
fn dust_switches_between_dot_and_cross() {
    let mut r = plot();
    r.step("cmd setblock 8 80 8 redstone_wire");
    for side in ["side", "none"] {
        r.step("Alice use 8 80 8 up 0.5 0.05 0.5");
        assert_eq!(
            r.game.world.block(AT),
            probe_block(&format!(
                "minecraft:redstone_wire[east={side},north={side},power=0,south={side},west={side}]"
            ))
        );
    }
}

#[test]
fn a_fishing_hook_reels_in_a_stand() {
    let mut r = Replay::new();
    r.step("plot");
    r.step("Bob at 4 80 4");
    r.step("cmd summon armor_stand 8.5 80 8.5");
    r.step("cmd item replace entity Alice weapon.mainhand with fishing_rod");
    for ticks in [7, 1] {
        r.game.use_equipped_item(
            0,
            UseItem {
                hand: Hand::Main,
                yaw: 0.,
                pitch: 0.,
                sequence: 1,
            },
        );
        r.step(&format!("tick {ticks}"));
    }
    assert!((r.game.entities.stand(r.stands()[0]).pos[2] - 8.2).abs() < 1e-6);
}

#[test]
fn a_plain_pot_uses_only_its_default_sides() {
    let mut r = plot();
    let plain = ItemStack::from_nbt(&probe_tag("{id:decorated_pot}")).unwrap();
    assert!(
        crate::block::placed::Placement::Pot
            .read(glowberry_data::block::DECORATED_POT, AT, &plain, false)
            .is_none()
    );
    place(&mut r, 1, "{id:decorated_pot}");
    let nbt = r.game.world.block_entity(AT).unwrap().data.view_nbt(AT, 0);
    assert_eq!(nbt.compound("sherds").unwrap().len(), 4);
    assert!(!nbt.contains("item"));
    for key in ["minecraft:pot_decorations", "!minecraft:pot_decorations"] {
        place(
            &mut r,
            1,
            &format!("{{id:decorated_pot,components:{{'{key}':{{}}}}}}"),
        );
        let nbt = r.game.world.block_entity(AT).unwrap().data.view_nbt(AT, 0);
        assert!(!nbt.contains("sherds"), "{nbt:?}");
        assert!(nbt.compound("components").is_none_or(Compound::is_empty));
    }
}

#[test]
fn stored_items_survive_placement_but_observers_never_receive_commands() {
    let mut r = plot();
    r.game.set_game_mode(1, GameMode::Survival);
    let pages = "a".repeat(3000);
    let books=(0..27).map(|slot|format!(r#"{{slot:{slot},item:{{id:"minecraft:written_book",count:1,components:{{"minecraft:written_book_content":{{title:"Notes",author:"Bob",pages:[{{text:"{pages}",click_event:{{action:"run_command",command:"/say secret"}}}}]}}}}}}}}"#)).collect::<Vec<_>>().join(",");
    let large = format!(
        r#"{{id:"minecraft:shulker_box",count:1,components:{{"minecraft:container":[{books}]}}}}"#
    );
    for dispenser in [false, true] {
        if dispenser {
            r.step("plot");
            r.step(&format!(r#"cmd setblock 8 80 9 dispenser[facing=north]{{Items:[{{Slot:0b,id:shulker_box,components:{{"minecraft:container":[{books}]}}}}]}}"#));
            r.step("cmd setblock 8 80 10 redstone_block");
            r.step("tick 6");
        } else {
            place(&mut r, 1, &large);
        }
        let stored = r.game.world.block_entity(AT).unwrap().data.view_nbt(AT, 0);
        let items = stored.list("Items").unwrap();
        assert_eq!(items.len(), 27);
        assert!(
            items
                .iter()
                .all(|entry| format!("{entry:?}").contains("/say secret"))
        );
    }
    r.step("plot");
    for block in ["shulker_box", "oak_shelf", "campfire"] {
        place(
            &mut r,
            1,
            &format!(
                r#"{{id:{block},components:{{"minecraft:container":[{{slot:0,item:{{id:command_block,components:{{"minecraft:block_entity_data":{{id:"minecraft:command_block",Command:"say hidden",LastOutput:"private"}}}}}}}},{{slot:1,item:{{id:written_book,components:{{"minecraft:written_book_content":{{title:"Notes",author:"Bob",pages:[{{text:"Run",click_event:{{action:"run_command",command:"/say secret"}}}}]}}}}}}}}]}}}}"#
            ),
        );
        let entity = r.game.world.block_entity(AT).unwrap();
        let saved = format!("{:?}", entity.data.view_nbt(AT, 0));
        let mut chunk = bytes::BytesMut::new();
        crate::block_entity::write_chunk_block_entities(std::slice::from_ref(entity), &mut chunk);
        let update = r.game.block_entity_packet(AT).unwrap_or_default();
        for secret in ["say hidden", "private", "/say secret"] {
            assert!(saved.contains(secret));
            for bytes in [&chunk[..], &update[..]] {
                assert!(!bytes.windows(secret.len()).any(|s| s == secret.as_bytes()));
            }
        }
    }
}

#[test]
fn oversized_metadata_refuses_placement_without_spending_the_box() {
    let mut r = plot();
    r.game.set_game_mode(1, GameMode::Survival);
    let mut item = probe_tag(
        r#"{id:shulker_box,components:{"minecraft:container":[{slot:0,item:{id:diamond}}]}}"#,
    );
    item.compound_mut("components").unwrap().insert(
        "minecraft:custom_data",
        Compound::new().with("big", Tag::byte_array(vec![0; 2 * 1024 * 1024])),
    );
    let stack = ItemStack::from_nbt(&item).unwrap();
    assert!(!crate::block::placed::safe(&stack));
    r.game.players[1]
        .inventory
        .set_slot(HOTBAR.start, stack.clone());
    r.step("Bob use 8 79 8 up 0.5 1 0.5");
    assert!(r.game.world.block(AT).data().is_air());
    let kept = |item: &ItemStack| {
        assert_eq!(item.count(), 1);
        assert!(std::sync::Arc::ptr_eq(
            item.patch().unwrap(),
            stack.patch().unwrap()
        ));
    };
    kept(r.game.players[1].inventory.slot(HOTBAR.start));
    r.step("cmd setblock 8 80 9 dispenser[facing=north]{Items:[{Slot:0b,id:stone}]}");
    let dispenser = BlockPos::new(8, 80, 9);
    r.game
        .world
        .block_entity_mut(dispenser)
        .unwrap()
        .as_storage_mut()
        .unwrap()
        .items[0] = stack.clone();
    r.step("cmd setblock 8 80 10 redstone_block");
    r.step("tick 6");
    assert!(r.game.world.block(AT).data().is_air());
    kept(
        &r.game
            .world
            .block_entity(dispenser)
            .unwrap()
            .as_storage()
            .unwrap()
            .items[0],
    );
}

#[test]
fn saved_comparator_output_requires_power() {
    output_after_placement(
        r#"{id:comparator,components:{"minecraft:block_entity_data":{id:comparator,OutputSignal:9}}}"#,
        0,
    );
    output_after_placement(
        r#"{id:comparator,components:{"minecraft:block_entity_data":{id:comparator,OutputSignal:9},"minecraft:block_state":{powered:"true"}}}"#,
        9,
    );
}

#[test]
fn shelf_output_tracks_occupied_slots() {
    output_after_placement(
        r#"{id:oak_shelf,components:{"minecraft:container":[{slot:0,item:{id:stone}},{slot:2,item:{id:stone}}]}}"#,
        5,
    );
}

#[test]
fn plain_blocks_go_down_as_in_vanilla() {
    let mut r = plot();
    // Looking north at the west side of a block, the shelf still faces south.
    r.game.players[0].yaw = 180.;
    let base = crate::block::relative(AT, Direction::East);
    for (name, before, expected) in [
        ("oak_shelf", "air", ("facing", "south")),
        ("light", "water", ("waterlogged", "false")),
    ] {
        r.game.world.set_block(base, glowberry_data::block::STONE);
        let before = glowberry_data::BlockId::from_name(&format!("minecraft:{before}")).unwrap();
        r.game.world.set_block(AT, before.default_state());
        r.game.players[0]
            .inventory
            .set_slot(HOTBAR.start, crate::loot::farm_stack(name, 1));
        r.game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Main,
                sequence: 1,
                hit: BlockHit {
                    pos: base,
                    face: Direction::West,
                    cursor: [0.5; 3],
                    inside: false,
                    world_border: false,
                },
            },
        );
        let state = r.game.world.block(AT);
        assert_eq!(state.block().name(), format!("minecraft:{name}"));
        assert_eq!(state.get_str(expected.0), Some(expected.1), "{name}");
        r.game.world.set_block(base, glowberry_data::block::AIR);
    }
    place(&mut r, 0, "{id:vault}");
    let vault = r.game.world.block_entity(AT).unwrap().data.view_nbt(AT, 0);
    let key = vault
        .compound("config")
        .and_then(|c| c.compound("key_item"));
    assert_eq!(key.and_then(|k| k.str("id")), Some("minecraft:trial_key"));
}

#[test]
fn placement_clicks_match_vanilla() {
    use crate::block::DirectionExt;
    let Some(path) = std::env::var_os("GLOWBERRY_PLACEMENT_CLICKS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut r = plot();
    let mut pitch = None;
    let mut expected_pitch = None;
    for line in trace.lines() {
        if let Some(expected) = line.strip_prefix("vault ") {
            let mut actual = r.game.world.block_entity(AT).unwrap().data.view_nbt(AT, 0);
            for key in ["x", "y", "z", "id"] {
                actual.remove(key);
            }
            assert_eq!(actual, probe_tag(expected));
            continue;
        }
        if let Some(value) = line.strip_prefix("pitch ") {
            expected_pitch = Some(value.parse::<f32>().unwrap());
            continue;
        }
        let mut fields = line.split_whitespace();
        assert_eq!(fields.next(), Some("place"));
        let name = fields.next().unwrap();
        let face = DIRECTIONS_3D[fields.next().unwrap().parse::<usize>().unwrap()];
        let base = crate::block::relative(AT, face.opposite());
        r.game.players[0].yaw = fields.next().unwrap().parse().unwrap();
        r.game.world.set_block(base, glowberry_data::block::STONE);
        r.game.world.set_block(
            AT,
            if name == "light" {
                glowberry_data::block::WATER
            } else {
                glowberry_data::block::AIR
            },
        );
        r.game.players[0]
            .inventory
            .set_slot(HOTBAR.start, crate::loot::farm_stack(name, 1));
        r.game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Main,
                sequence: 1,
                hit: BlockHit {
                    pos: base,
                    face,
                    cursor: [0.5; 3],
                    inside: false,
                    world_border: false,
                },
            },
        );
        assert_eq!(
            r.game.world.block(AT).0,
            fields.next().unwrap().parse::<u16>().unwrap(),
            "{line}"
        );
        r.game.world.set_block(base, glowberry_data::block::AIR);
        while let Ok(body) = r.clients[1].packets.try_recv() {
            let mut reader = Reader::new(&body);
            if reader.varint().unwrap() == clientbound::SOUND {
                let id = reader.varint().unwrap();
                if id > 0
                    && StaticRegistry::get("minecraft:sound_event")
                        .unwrap()
                        .entries[id as usize - 1]
                        == "minecraft:item.bucket.empty_powder_snow"
                {
                    pitch = Some(f32::from_be_bytes(
                        body[body.len() - 12..body.len() - 8].try_into().unwrap(),
                    ));
                }
            }
        }
    }
    assert_eq!(pitch, Some(expected_pitch.unwrap()));
}
