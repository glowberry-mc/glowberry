//! Replay the mob probe's contact plots with Alice and a second observer.
use super::*;
use crate::entity::{BOATS, CARTS, TNT};
use glowberry_data::block;

fn hazard_sound(name: &str) -> bool {
    matches!(
        name,
        "entity.generic.burn"
            | "entity.generic.extinguish_fire"
            | "entity.tnt.primed"
            | "entity.arrow.hit"
            | "entity.armor_stand.break"
    )
}

fn viewer(
    tick: &[&str],
    packets: &mut OutboundReceiver,
    id: i32,
    burning: &mut bool,
) -> (Vec<String>, Vec<String>) {
    let mut expected = Vec::new();
    for line in tick {
        let words: Vec<_> = line.split_whitespace().collect();
        match words.as_slice() {
            ["Bob", _, "sound", _, "#", name, ..] if hazard_sound(name) => {
                expected.push(name.to_string())
            }
            ["Bob", _, "event", "e1", event] => expected.push(format!("event {event}")),
            ["Bob", _, "data", "e1", bytes, ..] if bytes.starts_with("0000") => {
                expected.push(format!("fire {}", &bytes[4..6] == "01"))
            }
            _ => {}
        }
    }
    let mut got = Vec::new();
    while let Ok(bytes) = packets.try_recv() {
        let mut r = Reader::new(&bytes);
        match r.varint().unwrap() {
            clientbound::SOUND => {
                let sound = r.varint().unwrap();
                if sound > 0 {
                    let name = StaticRegistry::get("minecraft:sound_event")
                        .unwrap()
                        .entries[sound as usize - 1]
                        .trim_start_matches("minecraft:");
                    if hazard_sound(name) {
                        got.push(name.to_owned());
                    }
                }
            }
            clientbound::ENTITY_EVENT if r.bytes(4).unwrap() == id.to_be_bytes() => {
                got.push(format!("event {}", r.u8().unwrap()));
            }
            clientbound::SET_ENTITY_DATA if r.varint().unwrap() == id && r.u8().unwrap() == 0 => {
                assert_eq!(r.varint().unwrap(), 0);
                let now = r.u8().unwrap() & 1 != 0;
                if now != *burning {
                    got.push(format!("fire {now}"));
                    *burning = now;
                }
            }
            _ => {}
        }
    }
    (expected, got)
}

#[test]
fn hazards_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_HAZARD_TRACE") else {
        return;
    };
    let mut faults = Vec::new();
    for file in ["contact.txt", "extra.txt"] {
        let trace = std::fs::read_to_string(std::path::Path::new(&dir).join(file)).unwrap();
        let mut replay = Replay::new();
        // The Java scripts share a world and the second inherits this rule.
        replay.step("cmd gamerule fire_spread_radius_around_player 0");
        let mut plot = "";
        let mut target = None;
        let mut creative = true;
        let mut ticks = 0;
        let mut destroyed = false;
        let mut burning = false;
        let lines: Vec<_> = trace.lines().collect();
        for step in lines.chunk_by(|_, next| !next.starts_with("> ")) {
            let action = &step[0][2..];
            if let Some(name) = action.strip_prefix("plot ") {
                plot = name;
                replay.step("plot");
                replay.game.set_game_mode(1, GameMode::Creative);
                if creative {
                    replay.game.set_game_mode(0, GameMode::Creative);
                }
                target = None;
                destroyed = false;
                burning = false;
            } else if let Some(spec) = action.strip_prefix("put ") {
                let (kind, coords) = spec.split_once(' ').unwrap();
                let (kind, tag) = kind.find('{').map_or((kind, ""), |at| kind.split_at(at));
                replay.step(&format!("cmd summon {kind} {coords} {tag}"));
                if target.is_none() {
                    target = replay
                        .game
                        .entities
                        .all_slots()
                        .map(|slot| replay.game.entities.identity(slot).0)
                        .max();
                    assert!(target.is_some(), "{action}");
                }
            } else if action.starts_with("hazards ") {
                let game = &mut replay.game;
                let id =
                    *target.get_or_insert_with(|| game.entities.identity(game.entities.at(0)).0);
                game.sync_entities();
                for client in &mut replay.clients {
                    while client.packets.try_recv().is_ok() {}
                }
                for tick in step[1..].split_inclusive(|line| line.starts_with("end ")) {
                    let Some(number) = tick.last().and_then(|line| line.strip_prefix("end "))
                    else {
                        continue;
                    };
                    ticks += 1;
                    game.tick();
                    while replay.clients[0].packets.try_recv().is_ok() {}
                    let (sent, got) =
                        viewer(tick, &mut replay.clients[1].packets, id, &mut burning);
                    let expected = tick.iter().find_map(|line| {
                        let mut fields = line.strip_prefix("D ")?.split_whitespace();
                        fields.next()?;
                        (fields.next()? == "e1").then_some(fields)
                    });
                    let live = game
                        .entities
                        .by_id(id)
                        .filter(|&s| !game.entities.removed(s));
                    let at = format!("{plot} tick {number}");
                    let priming = plot.ends_with(" tnt_minecart")
                        && matches!(
                            plot.split_whitespace().next(),
                            Some("fire" | "soul_fire" | "lava")
                        );
                    if !destroyed && (!priming || number == "1") && sent != got {
                        faults.push(format!("{at} Bob expected {sent:?}, got {got:?}"));
                    }
                    // The short fuse is random. Compare ignition rather than its duration.
                    if priming {
                        if let Some(slot) = live {
                            assert!(game.entities.cart(slot).fuse >= 0, "{at}");
                        }
                        continue;
                    }
                    if expected.is_some() != live.is_some() && !destroyed {
                        faults.push(format!(
                            "{at} expected alive {}, got {}",
                            expected.is_some(),
                            live.is_some()
                        ));
                    }
                    if let (Some(mut fields), Some(slot)) = (expected, live) {
                        let kind = fields.next().unwrap();
                        let health = fields.next().unwrap();
                        let fire = fields
                            .next()
                            .unwrap()
                            .trim_end_matches('s')
                            .parse::<i16>()
                            .unwrap();
                        let data = game.entities.snapshot_data(slot).unwrap();
                        let actual = data.short("Fire").unwrap_or_default();
                        let hp = data.float("Health");
                        if actual != fire
                            || health != "null"
                                && hp != Some(health.trim_end_matches(['s', 'f']).parse().unwrap())
                        {
                            faults.push(format!(
                                "{at} {kind} expected {health}/{fire}, got {hp:?}/{actual}"
                            ));
                        }
                    }
                    if !destroyed && live.is_none() {
                        destroyed = true;
                        if !plot.contains("end_crystal") {
                            let drops: Vec<_> = tick
                                .iter()
                                .filter(|line| line.starts_with("D ") && line.contains(" item "))
                                .map(|line| {
                                    let tag = probe_tag(line.split_whitespace().last().unwrap());
                                    (tag.str("id").unwrap().to_owned(), tag.int("count").unwrap())
                                })
                                .collect();
                            let mut items: Vec<_> = game
                                .entities
                                .all_slots()
                                .filter(|slot| slot.pool() == ITEMS)
                                .map(|slot| {
                                    let stack = &game.entities.item(slot).stack;
                                    (
                                        game.entities.identity(slot).0,
                                        (stack.item().name().to_owned(), stack.count()),
                                    )
                                })
                                .collect();
                            items.sort();
                            let got: Vec<_> = items.into_iter().map(|(_, stack)| stack).collect();
                            if got != drops {
                                faults.push(format!("{at} expected drops {drops:?}, got {got:?}"));
                            }
                        }
                    }
                    if plot.starts_with("shot ") {
                        let primed = tick
                            .iter()
                            .any(|line| line.starts_with("D ") && line.contains(" tnt "));
                        if game.entities.all_slots().any(|slot| slot.pool() == TNT) != primed {
                            faults.push(format!("{at} primed {primed}"));
                        }
                    }
                    if matches!(plot, "rule" | "powered") {
                        assert_eq!(
                            game.world.block(BlockPos::new(8, 79, 8)),
                            block::STONE,
                            "{at}"
                        );
                    }
                    if plot.starts_with("ride ")
                        && let Some(slot) = live
                    {
                        assert!(matches!(slot.pool(), BOATS | CARTS));
                        assert_eq!(game.players[0].controls.vehicle, id, "{at}");
                    }
                }
            } else if action.starts_with("cmd gamemode ") {
                creative = action.contains("creative");
            } else if action != "affected" && !action.starts_with("watch ") {
                replay.step(action);
            }
        }
        assert!(ticks > 100);
        eprintln!("{file}: checked {ticks} ticks");
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn burning_drop_keeps_health_and_fire_across_restart() {
    let mut r = Replay::new();
    r.step("plot");
    r.step("cmd setblock 8 80 8 fire");
    r.step("cmd summon item 8.5 80 8.5 {Item:{id:diamond,count:1}}");
    r.step("tick 1");
    r.game.shutdown();
    let mut game = open_game(&r._dir.0);
    entity_chunks::tests::load(&mut game, ChunkPos { x: 0, z: 0 });
    let slot = game.entities.at(0);
    let data = game.entities.snapshot_data(slot).unwrap();
    assert_eq!(
        (data.short("Health"), data.short("Fire")),
        (Some(4), Some(160))
    );
    game.tick_entities();
    assert_eq!(
        game.entities.snapshot_data(slot).unwrap().short("Health"),
        Some(2)
    );
    game.tick_entities();
    assert!(game.entities.removed(slot));
}

#[test]
fn a_cart_spills_its_cargo_and_a_crystal_blasts_on_contact() {
    let mut r = Replay::new();
    r.step("plot");
    r.step("cmd setblock 8 80 8 lava");
    r.step("cmd summon chest_minecart 8.5 80 8.5 {Items:[{Slot:0b,id:gold_ingot,count:3}]}");
    r.step("tick 1");
    let drops: Vec<_> = r
        .game
        .entities
        .all_slots()
        .map(|slot| {
            let stack = &r.game.entities.item(slot).stack;
            (stack.item().name(), stack.count())
        })
        .collect();
    assert_eq!(
        drops,
        [("minecraft:gold_ingot", 3), ("minecraft:chest_minecart", 1)]
    );

    r.step("plot");
    r.step("cmd setblock 8 78 8 stone");
    r.step("cmd setblock 8 79 8 sand");
    r.step("cmd setblock 8 80 8 cactus");
    r.step("cmd summon end_crystal 9.5 80 8.5");
    r.game.tick();
    assert!(
        r.game
            .world
            .trace
            .as_ref()
            .unwrap()
            .iter()
            .any(|e| matches!(e, Traced::Explosion([9.5, 80., 8.5], 6.)))
    );
}

#[test]
fn an_arrow_can_cross_fire_and_prime_tnt_in_one_tick() {
    let mut r = Replay::new();
    r.step("plot");
    r.step("cmd setblock 8 79 8 netherrack");
    r.step("cmd setblock 8 80 8 fire");
    r.step("cmd setblock 9 80 8 tnt");
    r.step("cmd summon arrow 6.5 80.5 8.5 {Motion:[3d,0d,0d],NoGravity:1b}");
    r.step("tick 1");
    assert!(r.game.entities.all_slots().any(|slot| slot.pool() == TNT));
}
