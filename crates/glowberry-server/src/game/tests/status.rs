use super::*;
use crate::effects::EffectId;
use glowberry_data::packets::play::clientbound as out;
use glowberry_nbt::Compound;
use glowberry_protocol::{Reader, item::StackCodec};

fn recording(file: &str) -> Option<String> {
    let dir = std::env::var_os("GLOWBERRY_STATUS_TRACE")?;
    Some(std::fs::read_to_string(std::path::Path::new(&dir).join(file)).unwrap())
}

#[test]
fn status_resends_follow_remaining_duration() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    commands::console(&mut game, "gamerule spawn_mobs false");
    entity_chunks::tests::load(&mut game, ChunkPos { x: 0, z: 0 });
    let pig = game
        .summon("minecraft:pig", [8.5, 80., 8.5], Compound::new())
        .unwrap();
    for player in &mut game.players {
        player.tracking.insert(game.entities.mob(pig).id);
    }
    for effect in [
        "speed 61",
        "luck infinite",
        "haste 31",
        "haste 1 1",
        "jump_boost 1",
        "strength 2",
        "strength 1 1",
    ] {
        commands::console(&mut game, &format!("effect give @e[name=!bob] {effect}"));
    }
    assert_eq!(game.entities.mob(pig).effects.iter().count(), 5);
    while alice.try_recv().is_ok() {}
    while bob.try_recv().is_ok() {}
    let mut updates = Vec::new();
    let mut removals = Vec::new();
    for tick in 1..=1221 {
        game.tick_player_effects(0);
        game.tick_mob_effects(pig);
        for (name, rx) in [("Alice", &mut alice), ("Bob", &mut bob)] {
            while let Ok(body) = rx.try_recv() {
                let mut reader = Reader::new(&body);
                let id = reader.varint().unwrap();
                if matches!(id, out::UPDATE_MOB_EFFECT | out::REMOVE_MOB_EFFECT) {
                    assert_eq!(name, "Alice");
                    assert_eq!(reader.varint().unwrap(), game.players[0].entity_id);
                    let effect = EffectId(reader.varint().unwrap() as u8).name();
                    if id == out::REMOVE_MOB_EFFECT {
                        removals.push((tick, effect));
                    } else {
                        assert_eq!(reader.varint().unwrap(), 0);
                        let left = reader.varint().unwrap();
                        assert_eq!(reader.u8().unwrap(), 6);
                        updates.push(format!(
                            "Alice {tick} effect Alice {} 0 {left} false true true false",
                            &effect[10..]
                        ));
                    }
                }
            }
        }
    }
    updates.sort();
    assert_eq!(
        updates,
        [
            "Alice 20 effect Alice haste 0 600 false true true false",
            "Alice 20 effect Alice haste 0 600 false true true false",
            "Alice 20 effect Alice speed 0 1200 false true true false",
            "Alice 20 effect Alice strength 0 20 false true true false",
            "Alice 620 effect Alice speed 0 600 false true true false",
        ]
    );
    assert_eq!(
        removals,
        [
            (20, "minecraft:jump_boost"),
            (40, "minecraft:strength"),
            (620, "minecraft:haste"),
            (1220, "minecraft:speed")
        ]
    );
    if let Some(trace) = recording("status.txt") {
        let mut expected: Vec<_> = trace
            .split_once("> tick 1221")
            .unwrap()
            .1
            .lines()
            .filter(|line| line.contains(" effect "))
            .collect();
        expected.sort();
        assert_eq!(updates, expected);
    }
    game.shutdown();
}

#[test]
fn projectile_punches_sound_for_both_players() {
    let (_dir, mut game, mut alice) = joined_game();
    let mut bob = join_reader(&mut game, 2, "bob");
    let pos = [8.5, 80., 5.5];
    game.players[0].position = pos;
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    game.players[1].position = [10., 80., 6.];
    let mut sounds = Vec::new();
    for plot_name in ["fireball", "small_fireball", "wind_charge", "new_charge"] {
        let kind = if plot_name == "new_charge" {
            "wind_charge"
        } else {
            plot_name
        };
        let slot = game
            .summon(
                &format!("minecraft:{kind}"),
                [8.5, 81., 7.5],
                Compound::new(),
            )
            .unwrap();
        let id = game.entities.identity(slot).0;
        game.entities.fireball_mut(slot).flight_ticks =
            if plot_name == "new_charge" { 0 } else { 8 };
        game.players[0].tracking.insert(id);
        game.attack(0, id);
        for (name, rx) in [("Alice", &mut alice), ("Bob", &mut bob)] {
            while let Ok(packet) = rx.try_recv() {
                let mut reader = Reader::new(&packet);
                if reader.varint().unwrap() == out::SOUND {
                    let bytes = reader.bytes(reader.remaining() - 8).unwrap();
                    let sound = Reader::new(bytes).varint().unwrap();
                    assert_eq!(
                        StaticRegistry::get("minecraft:sound_event")
                            .unwrap()
                            .entries[sound as usize - 1],
                        "minecraft:entity.player.attack.nodamage"
                    );
                    sounds.push(format!("{name} 0 sound {}", stands::hex(bytes)));
                }
            }
        }
        assert_eq!(sounds.len(), 2, "{kind}");
        if let Some(trace) = recording("punch.txt") {
            let plot = trace
                .split_once(&format!("> plot {plot_name}\n"))
                .unwrap()
                .1
                .split("> plot")
                .next()
                .unwrap();
            let expected: Vec<_> = plot
                .lines()
                .filter(|line| line.contains(" sound "))
                .map(|line| line.split_once(" #").unwrap().0)
                .collect();
            assert_eq!(sounds, expected);
        }
        sounds.clear();
    }
    game.shutdown();
}

#[test]
fn short_item_ids_in_chests_and_summoned_items() {
    let (_dir, mut game, _alice) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos { x: 0, z: 0 });
    commands::console(
        &mut game,
        r#"setblock 8 80 8 chest{Items:[{Slot:0b,id:"diamond"},{Slot:1b,id:"bundle",components:{bundle_contents:[{id:"stick",count:2,components:{custom_name:"Twig"}}]}}]}"#,
    );
    commands::console(&mut game, r#"summon item 8 82 8 {Item:{id:"diamond"}}"#);
    commands::console(
        &mut game,
        r#"summon item 8 82 8 {Item:{id:"iron_sword",components:{damage:5}}}"#,
    );
    let dropped: Vec<_> = game
        .entities
        .all_slots()
        .filter(|s| s.pool() == crate::entity::ITEMS)
        .map(|s| &game.entities.item(s).stack)
        .collect();
    assert_eq!(dropped.len(), 2);
    let chest = game
        .world
        .block_entity(BlockPos::new(8, 80, 8))
        .unwrap()
        .as_storage()
        .unwrap();
    assert_eq!(chest.items[0].item().name(), "minecraft:diamond");
    assert_eq!(chest.items[0].item(), dropped[0].item());
    assert_eq!(
        dropped[1].integer_component("minecraft:damage", None),
        Some(5)
    );
    let bundle = chest.items[1].to_nbt(|_| panic!()).unwrap();
    let expected = commands::probe_tag(
        r#"{id:"minecraft:bundle",count:1,components:{"minecraft:bundle_contents":[{id:"minecraft:stick",count:2,components:{"minecraft:custom_name":"Twig"}}]}}"#,
    );
    assert_eq!(bundle, expected);
    if let Some(trace) = recording("short-ids.txt") {
        let items = trace
            .lines()
            .find_map(|l| l.strip_prefix("N 0 8 80 8 "))
            .unwrap();
        let contents = commands::probe_tag(items);
        let mut entry = contents.list("Items").unwrap()[1]
            .as_compound()
            .unwrap()
            .clone();
        entry.remove("Slot");
        assert_eq!(bundle, entry);
        for (i, stack) in dropped.iter().enumerate() {
            let mut bytes = Vec::new();
            stack.encode_optional(&mut bytes, StackCodec::Trusted);
            assert!(trace.contains(&format!("E 0 e{} item {}\n", i + 1, stands::hex(&bytes))));
        }
    }
    game.shutdown();
}
