use super::*;
use crate::{
    game::{
        Joining,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    },
    net::{OutboundReceiver, play_channel},
    world::chunk::ChunkPos,
};
use glowberry_data::packets::play::clientbound as ids;
use glowberry_nbt::Compound;
use glowberry_protocol::{Reader, item::ItemStack, packets::block::Hand};

const PLAYER: Living = Living::Player(0);
const POS: [f64; 3] = [8.5, 100., 8.5];

fn fixture() -> (TestWorld, Game, OutboundReceiver) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-effects-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let packets = join_probe(&mut game, POS);
    game.players[0].game_mode = play::GameMode::Survival;
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.rng = crate::rng::Rng::seeded(42);
    (dir, game, packets)
}

fn dose(name: &str, duration: i32, amplifier: u8) -> Effect {
    Effect::new(EffectId::named(name).unwrap(), duration, amplifier, true)
}

fn packets(rx: &mut OutboundReceiver) -> Vec<String> {
    let mut events = Vec::new();
    while let Ok(body) = rx.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if matches!(id, ids::UPDATE_MOB_EFFECT | ids::REMOVE_MOB_EFFECT) {
            reader.varint().unwrap();
            let name = EffectId(reader.varint().unwrap() as u8).name();
            events.push(if id == ids::UPDATE_MOB_EFFECT {
                format!(
                    "update {name} {} {}",
                    reader.varint().unwrap(),
                    reader.varint().unwrap()
                )
            } else {
                format!("remove {name}")
            });
        }
    }
    events
}

#[test]
fn boost_rejoins_with_hidden_doses_then_milk_clamps_health() {
    let (_dir, mut game, mut rx) = fixture();
    let boost = "minecraft:health_boost";
    for (duration, amplifier) in [(40, 0), (60, 0), (2, 2), (10, 1)] {
        game.add_effect(PLAYER, dose(boost, duration, amplifier));
    }
    game.apply_action(PLAYER, Action::Heal(20.), Default::default());
    assert_eq!(PLAYER.health(&game), 32.);
    let mut updates = packets(&mut rx);
    let mut player = game.players.pop().unwrap();
    game.save_player(&mut player);
    let (out, mut rx) = play_channel();
    game.join(
        Joining {
            conn: 2,
            ip: player.ip,
            uuid: player.uuid,
            name: player.name,
            properties: vec![],
            client: Default::default(),
            out,
        },
        Ok(player.data),
    );
    assert_eq!(packets(&mut rx), ["update minecraft:health_boost 2 2"]);
    let mut clock = Vec::new();
    for tick in 0..=10 {
        let cap = game.players[0].effects.player_max_health();
        clock.push(format!("clock {tick} {:.1} {cap:.1}", PLAYER.health(&game)));
        game.tick_player_effects(0);
    }
    assert_eq!(PLAYER.health(&game), 24.);
    let milk = ItemStack::from_nbt(&Compound::new().with("id", "minecraft:milk_bucket")).unwrap();
    game.players[0].inventory.set_slot(36, milk.clone());
    game.finish_eating(0, Hand::Main, 36, &milk);
    assert_eq!(PLAYER.health(&game), 20.);
    updates.extend(packets(&mut rx));
    assert_eq!(updates.len(), 6);
    if let Ok(path) = std::env::var("GLOWBERRY_EFFECT_TRACE") {
        let trace = std::fs::read_to_string(path).unwrap();
        let lifecycle = &trace[trace.find("update minecraft:health_boost 0 40").unwrap()..];
        assert_eq!(
            updates,
            lifecycle
                .lines()
                .filter(|s| s.contains(boost))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            clock,
            lifecycle
                .lines()
                .filter(|s| s.starts_with("clock "))
                .collect::<Vec<_>>()
        );
        assert!(lifecycle.contains(&format!(
            "milk {:.1} {:.1}",
            PLAYER.health(&game),
            game.players[0].effects.player_max_health()
        )));
    }
}

#[test]
fn effects_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_EFFECT_TRACE") else {
        return;
    };
    let (_dir, mut game, mut rx) = fixture();
    let mut synced = None;
    let pig = game.summon("minecraft:pig", POS, Compound::new()).unwrap();
    let trace = std::fs::read_to_string(path).unwrap();
    let mut checked = 0;
    let mut modifiers = 0;
    for line in trace.lines() {
        let row = line.split_whitespace().collect::<Vec<_>>();
        let name = row[1];
        match row[0] {
            "modifier" => {
                let mut effects = Effects::default();
                effects.add(0, dose(name, 200, 0));
                let id = StaticRegistry::get("minecraft:attribute")
                    .unwrap()
                    .id_of(row[2])
                    .unwrap();
                let modifier = effects.modifiers(id as u16).next().unwrap();
                assert_eq!(modifier.id, row[3]);
                assert_eq!(modifier.amount, row[4].parse::<f64>().unwrap());
                assert_eq!(modifier.operation, row[5].parse::<i32>().unwrap());
                if row[6] == "true" {
                    synced = Some((name, id as i32));
                }
                modifiers += 1;
            }
            "apply" | "reset" => {
                let player = row[2] == "true";
                let target = if player { PLAYER } else { Living::Mob(pig) };
                while rx.try_recv().is_ok() {}
                let values = if row[0] == "apply" {
                    checked += 1;
                    assert_eq!(
                        game.add_effect(target, dose(name, 200, 1)),
                        row[3] == "true",
                        "{line}"
                    );
                    &row[4..]
                } else {
                    game.clear_effects(target, None);
                    &row[3..]
                };
                if player {
                    let mut attributes = Vec::new();
                    while let Ok(body) = rx.try_recv() {
                        let mut r = Reader::new(&body);
                        if r.varint().unwrap() != ids::UPDATE_ATTRIBUTES {
                            continue;
                        }
                        assert_eq!(r.varint().unwrap(), game.players[0].entity_id);
                        assert_eq!(r.varint().unwrap(), 1);
                        attributes.push(r.varint().unwrap());
                        r.f64().unwrap();
                        assert_eq!(r.varint().unwrap(), i32::from(row[0] == "apply"), "{line}");
                    }
                    let expected = synced
                        .filter(|(effect, _)| *effect == name)
                        .map(|(_, id)| id);
                    assert_eq!(attributes, expected.as_slice(), "{line}");
                }
                let (health, speed) = if player {
                    let p = &game.players[0];
                    (
                        p.effects.player_max_health(),
                        f64::from(p.walk_speed) * p.effects.move_multiplier(),
                    )
                } else {
                    let m = game.entities.mob(pig);
                    (m.max_health(), m.speed())
                };
                assert_eq!(health, values[0].parse::<f32>().unwrap(), "{line}");
                assert_eq!(
                    target.effects(&mut game).absorption(),
                    values[1].parse::<f32>().unwrap(),
                    "{line}"
                );
                assert!(
                    (speed - values[2].parse::<f64>().unwrap()).abs() < 1e-7,
                    "{line}"
                );
            }
            "air" => {
                let eye = BlockPos::new(8, 101, 8);
                game.world.set_block(eye, block::WATER);
                game.players[0].air = 120;
                game.tick_player_effects(0);
                assert_eq!(
                    game.players[0].air,
                    row[2].parse::<i16>().unwrap(),
                    "{line}"
                );
                game.world.set_block(eye, block::AIR);
            }
            "other" => {
                game.add_effect(PLAYER, dose(name, 100, 1));
                game.players[0].on_ground = false;
                assert_eq!(
                    game.players[0].effects.luck(),
                    row[2].parse::<f32>().unwrap()
                );
                let speed = game.dig_progress(0, block::STONE) * 150.;
                assert!(
                    (speed - row[3].parse::<f32>().unwrap()).abs() < 1e-6,
                    "{line}"
                );
                game.clear_effects(PLAYER, None);
            }
            "target" => {
                if name == "true" {
                    game.add_effect(PLAYER, dose("minecraft:invisibility", 100, 0));
                }
                let range =
                    crate::game::mobs::hostile::visible_range(&game.players[0], 16., None).max(2.);
                assert_eq!(
                    range >= row[2].parse::<f64>().unwrap(),
                    row[3] == "true",
                    "{line}"
                );
                game.clear_effects(PLAYER, None);
            }
            "shield" => {
                let effect = dose("minecraft:absorption", 100, row[1].parse().unwrap());
                assert_eq!(game.add_effect(Living::Mob(pig), effect), row[2] == "true");
                let effects = &mut game.entities.mob_mut(pig).effects;
                let amount = row[3].parse::<f32>().unwrap();
                assert_eq!(effects.absorption(), amount);
                effects.absorb(amount - 1.);
                game.tick_mob_effects(pig);
            }
            "travel" => {
                let at = BlockPos::new(12, 100, 12);
                let web = name == "minecraft:weaving";
                game.world
                    .set_block(at, if web { block::COBWEB } else { block::WATER });
                let slot = game
                    .summon(
                        "minecraft:pig",
                        [12.5, 100., 12.5],
                        Compound::new().with("NoGravity", true).with("NoAI", true),
                    )
                    .unwrap();
                if row[2] == "true" {
                    game.add_effect(Living::Mob(slot), dose(name, 100, 0));
                }
                game.entities.mob_mut(slot).vel = [0.1, 0.1, 0.];
                game.tick_entities();
                let mob = game.entities.mob(slot);
                assert!(
                    (mob.pos[0] - row[3].parse::<f64>().unwrap()).abs() < 1e-6,
                    "{line}"
                );
                assert!(
                    (mob.vel[0] - row[5].parse::<f64>().unwrap()).abs() < 1e-6,
                    "{line}"
                );
                // A swimming pig may also kick upwards on its own.
                if web {
                    assert!(
                        (mob.pos[1] - row[4].parse::<f64>().unwrap()).abs() < 1e-6,
                        "{line}"
                    );
                    assert_eq!(mob.vel[1], 0.);
                }
                game.world.set_block(at, block::AIR);
            }
            "immune" => {
                let slot = game.summon(name, POS, Compound::new()).unwrap();
                for (effect, expected) in ["minecraft:oozing", "minecraft:infested"]
                    .into_iter()
                    .zip(&row[2..])
                {
                    assert_eq!(
                        game.add_effect(Living::Mob(slot), dose(effect, 100, 0)),
                        *expected == "true",
                        "{line}"
                    );
                }
            }
            _ => {}
        }
    }
    assert_eq!(checked, EffectId::registry().entries.len() * 2);
    assert_eq!(modifiers, glowberry_data::EFFECT_MODIFIERS.len());
}

#[test]
fn reaction_timing_and_counts_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_EFFECT_TRACE") else {
        return;
    };
    let (_dir, mut game, _rx) = fixture();
    let trace = std::fs::read_to_string(path).unwrap();
    let floor = || (7..=9).flat_map(|x| (7..=9).map(move |z| BlockPos::new(x, 100, z)));
    for pos in floor() {
        game.world
            .set_block(BlockPos::new(pos.x, 99, pos.z), block::STONE);
    }
    let mut expected = [0_i32; 3];
    let mut actual = [0_i32; 3];
    for line in trace.lines().filter(|s| s.starts_with("reaction ")) {
        game.entities.remove_where(|_, _| true);
        for pos in floor() {
            game.world.set_block(pos, block::AIR);
        }
        let row = line.split_whitespace().collect::<Vec<_>>();
        let name = row[1];
        let pig = game
            .summon(
                "minecraft:pig",
                POS,
                Compound::new().with("NoGravity", true).with("NoAI", true),
            )
            .unwrap();
        game.add_effect(Living::Mob(pig), dose(name, 100, 0));
        let infested = name == "minecraft:infested";
        game.damage_mob(
            pig,
            if infested { 1. } else { 50. },
            "minecraft:generic",
            None,
            0,
            false,
        );
        let children = || game.entities.mob_slots().filter(|&slot| slot != pig);
        if infested {
            expected[row[3].parse::<usize>().unwrap()] += 1;
            actual[children().count()] += 1;
            for slot in children() {
                let child = game.entities.mob(slot);
                assert_eq!(child.type_id.name(), "minecraft:silverfish");
                assert_eq!(child.health, 8.);
                assert!((child.pos[1] - 100.45).abs() < 1e-6);
            }
            continue;
        }
        assert_eq!(children().count(), row[3].parse::<usize>().unwrap());
        for _ in 0..19 {
            game.tick_entities();
        }
        assert_eq!(game.entities.mob_slots().count(), 1);
        assert!(floor().all(|p| game.world.block(p) == block::AIR));
        game.tick_entities();
        let children: Vec<_> = game
            .entities
            .mob_slots()
            .filter(|&slot| slot != pig)
            .collect();
        assert_eq!(children.len(), row[4].parse::<usize>().unwrap(), "{line}");
        for slot in children {
            let child = game.entities.mob(slot);
            assert_eq!(child.type_id.name(), "minecraft:slime");
            assert_eq!(child.health, 4.);
            assert_eq!(child.pos[1], 100.5);
        }
        let webs = floor()
            .filter(|&p| game.world.block(p) == block::COBWEB)
            .count();
        if name == "minecraft:weaving" {
            assert!((2..=3).contains(&webs) && (2..=3).contains(&(row.len() - 5)));
        } else {
            assert_eq!(webs, 0);
        }
    }
    // The world random streams differ. Compare the distribution of releases.
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() <= 12, "{actual:?} vs {expected:?}");
    }
    use glowberry_anvil::gamerules::{RuleValue, find_rule};
    let cramming = find_rule("max_entity_cramming").unwrap();
    let griefing = find_rule("mob_griefing").unwrap();
    game.world.set_game_rule(griefing, RuleValue::Bool(false));
    for line in trace.lines().filter(|s| s.starts_with("limit ")) {
        game.entities.remove_where(|_, _| true);
        let row = line.split_whitespace().collect::<Vec<_>>();
        game.world
            .set_game_rule(cramming, RuleValue::Int(row[1].parse().unwrap()));
        let pig = game.summon("minecraft:pig", POS, Compound::new()).unwrap();
        for name in ["minecraft:weaving", "minecraft:oozing"] {
            game.add_effect(Living::Mob(pig), dose(name, 100, 0));
        }
        game.damage_mob(pig, 50., "minecraft:generic", None, 0, false);
        for _ in 0..20 {
            game.tick_entities();
        }
        game.sweep_entities();
        assert_eq!(
            game.entities.mob_slots().count(),
            row[2].parse::<usize>().unwrap(),
            "{line}"
        );
        assert_eq!(
            floor()
                .filter(|&p| game.world.block(p) == block::COBWEB)
                .count(),
            row[3].parse::<usize>().unwrap(),
            "{line}"
        );
    }
    game.world.set_game_rule(griefing, RuleValue::Bool(true));
    game.world.set_game_rule(cramming, RuleValue::Int(24));
    game.entities.remove_where(|_, _| true);
    for name in [
        "minecraft:oozing",
        "minecraft:weaving",
        "minecraft:wind_charged",
    ] {
        game.add_effect(PLAYER, dose(name, 100, 0));
    }
    game.kill(0);
    let mut tick = 0;
    for line in trace.lines().filter(|s| s.starts_with("death ")) {
        let row = line.split_whitespace().collect::<Vec<_>>();
        while tick < row[1].parse::<i32>().unwrap() {
            game.tick_player_effects(0);
            tick += 1;
        }
        assert_eq!(
            game.players[0].effects.iter().count(),
            row[2].parse::<usize>().unwrap()
        );
        assert_eq!(
            game.entities.mob_slots().count(),
            row[3].parse::<usize>().unwrap()
        );
    }
}

#[test]
fn charged_removal_does_not_hurt_bystanders() {
    let (_dir, mut game, _rx) = fixture();
    game.players[0].position[0] += 2.;
    game.world.trace = Some(Vec::new());
    for charged in [false, true] {
        let pig = game
            .summon(
                "minecraft:pig",
                POS,
                Compound::new().with("NoAI", true).with("NoGravity", true),
            )
            .unwrap();
        if charged {
            game.add_effect(Living::Mob(pig), dose("minecraft:wind_charged", 100, 0));
        }
        game.damage_mob(pig, 50., "minecraft:generic", None, 0, false);
        for _ in 0..20 {
            game.tick_entities();
        }
        let bursts: Vec<_> = game
            .world
            .trace
            .as_ref()
            .unwrap()
            .iter()
            .filter_map(|event| {
                if let crate::world::Traced::Explosion(centre, power) = event {
                    Some((centre, power))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(bursts.len(), usize::from(charged));
        if charged {
            assert!((bursts[0].0[1] - 100.45).abs() < 1e-6);
            assert!((3.0..5.0).contains(bursts[0].1));
            assert_eq!(PLAYER.health(&game), 20.);
        }
        game.sweep_entities();
    }
}
