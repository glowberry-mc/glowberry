use super::*;
use crate::{
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    net::OutboundReceiver,
    world::chunk::ChunkPos,
};
use glowberry_anvil::gamerules::{RuleValue, find_rule};
use glowberry_data::{ItemId, SyncedRegistry, packets::play::clientbound as ids};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Reader,
    item::{Component, ComponentType},
    packets::block::UseItem,
};
use uuid::Uuid;

fn item(name: &str) -> ItemStack {
    ItemStack::new(
        ItemId::from_name(&format!("minecraft:{name}")).unwrap(),
        1,
        None,
    )
}

fn arena() -> (TestWorld, Game, [OutboundReceiver; 2]) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-combat-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let left = join_probe(&mut game, [8., 100., 4.]);
    let right = join_probe(&mut game, [8., 100., 6.]);
    game.ticks = 100;
    for (p, name) in game.players.iter_mut().zip(["Alice", "Bob"]) {
        p.name = name.into();
        p.game_mode = GameMode::Survival;
        p.awaiting_teleport = None;
        p.spawn_protection = 0;
        p.on_ground = true;
        p.yaw = 0.;
        p.pitch = 0.;
        p.last_tick_position = p.position;
    }
    (dir, game, [left, right])
}

fn use_hand(game: &mut Game, index: usize, hand: Hand) {
    game.use_equipped_item(
        index,
        UseItem {
            hand,
            sequence: 1,
            yaw: game.players[index].yaw,
            pitch: 0.,
        },
    );
}

#[test]
fn axe_disables_both_hands_until_the_cooldown_expires() {
    let (_dir, mut game, _clients) = arena();
    game.players[0].inventory.set_slot(36, item("iron_axe"));
    game.players[1].inventory.set_slot(45, item("shield"));
    game.players[1].inventory.set_slot(36, item("shield"));
    game.players[1].yaw = 180.;
    use_hand(&mut game, 1, Hand::Off);
    game.ticks += 5;
    game.attack(0, game.players[1].entity_id);
    assert_eq!(game.players[1].vitals.health, 20.);
    assert_eq!(game.players[1].combat.disabled, 100);
    for _ in 0..99 {
        game.tick_combat(1);
    }
    use_hand(&mut game, 1, Hand::Main);
    assert!(game.players[1].draw.is_none());
    game.tick_combat(1);
    use_hand(&mut game, 1, Hand::Main);
    assert!(game.players[1].draw.is_some());
}

#[test]
fn team_protection_also_covers_indirect_damage() {
    let (_dir, mut game, _clients) = arena();
    let shooter = &game.players[0];
    game.shared
        .admin
        .write()
        .unwrap()
        .op(shooter.uuid, shooter.name.clone());
    for cmd in [
        "team add red",
        "team join red @a",
        "team modify red friendlyFire false",
    ] {
        crate::game::commands::execute(&mut game, 0, cmd);
    }
    let shoot = |game: &mut Game, pierce| {
        let mut arrow = crate::entity::arrow::Arrow::new(
            Uuid::new_v4().as_u128(),
            [8., 101., 4.5],
            [0., 0., 3.],
        );
        arrow.id = game.next_entity_id;
        game.next_entity_id += 1;
        arrow.owner_id = game.players[0].entity_id;
        arrow.owner = game.players[0].uuid.as_u128();
        arrow.pierce = pierce;
        let slot = game.entities.add_arrow(arrow);
        game.tick_arrow(slot);
    };
    shoot(&mut game, 0);
    assert_eq!(game.players[1].vitals.health, 20.);
    crate::game::commands::execute(&mut game, 0, "team leave Bob");
    game.players[1].inventory.set_slot(45, item("shield"));
    game.players[1].yaw = 180.;
    use_hand(&mut game, 1, Hand::Off);
    game.ticks += 5;
    shoot(&mut game, 0);
    assert_eq!(game.players[1].vitals.health, 20.);
    assert_eq!(damage(game.players[1].inventory.off_hand()), 7);
    shoot(&mut game, 1);
    assert_eq!(game.players[1].vitals.health, 14.);
}

#[test]
fn charging_uses_the_displacement_of_the_riders_seat() {
    let (_dir, mut game, _clients) = arena();
    let pig = game
        .summon(
            "minecraft:pig",
            [8., 99.4, 3.4],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    game.players[1].position[2] = 7.;
    game.players[0].inventory.set_slot(36, item("iron_spear"));
    assert!(game.mount(0, pig));
    use_hand(&mut game, 0, Hand::Main);
    // The stationary contact on tick 13 also starts the ten tick timer.
    for tick in 1..=23 {
        if matches!(tick, 14 | 23) {
            game.entities.mob_mut(pig).pos[2] += 0.6;
        }
        game.ticks += 1;
        game.tick_combat(0);
        game.tick_player_use(0);
        game.finish_combat_tick();
        let expected = if tick < 23 { 20. } else { 8. };
        assert_eq!(game.players[1].vitals.health, expected, "tick {tick}");
    }
}

fn vector(value: &str) -> [f64; 3] {
    let mut components = value.split(',');
    std::array::from_fn(|_| components.next().unwrap().parse().unwrap())
}

fn damage(stack: &ItemStack) -> i32 {
    stack
        .integer_component("minecraft:damage", Some(0))
        .unwrap_or_default()
}

fn slots(p: &mut Player) {
    p.inventory.send_changes(&mut Player::sink(&p.out));
}

// The probe clients have no chunk subscriptions. Compare their own entity
// packets and the sounds, animations and particles sent directly to them.
fn packets(
    rx: &mut OutboundReceiver,
    own: i32,
    attacker: i32,
    expected: &str,
    arrow_motion: Option<&str>,
) -> String {
    let mut events = Vec::new();
    while let Ok(body) = rx.try_recv() {
        let mut r = Reader::new(&body);
        let event = match r.varint().unwrap() {
            ids::SOUND => SoundEventId((r.varint().unwrap() - 1) as u16)
                .name()
                .trim_start_matches("minecraft:")
                .to_owned(),
            ids::LEVEL_PARTICLES => {
                let registry = StaticRegistry::get("minecraft:particle_type").unwrap();
                let name =
                    registry.entries[r.varint().unwrap() as usize].trim_start_matches("minecraft:");
                r.bytes(50).unwrap();
                format!("particles:{name}:{}", r.varint().unwrap())
            }
            ids::DAMAGE_EVENT if r.varint().unwrap() == own => {
                let registry = SyncedRegistry::get("minecraft:damage_type").unwrap();
                let name =
                    registry.entries[r.varint().unwrap() as usize].trim_start_matches("minecraft:");
                assert_eq!(r.varint().unwrap(), attacker + 1);
                assert_eq!(
                    r.varint().unwrap(),
                    if arrow_motion.is_some() {
                        1000
                    } else {
                        attacker + 1
                    }
                );
                format!(
                    "damage:{}",
                    if name == "player_attack" {
                        "player"
                    } else {
                        name
                    }
                )
            }
            ids::HURT_ANIMATION if r.varint().unwrap() == own => {
                let yaw = r.f32().unwrap();
                let angle = expected
                    .split('/')
                    .find_map(|event| event.strip_prefix("hurt:"))
                    .expect("unexpected hurt animation");
                // The two atan2 implementations differ by a few millionths of a degree.
                assert!(
                    (angle.parse::<f32>().unwrap() - yaw).abs() < 0.0001,
                    "{yaw} != {angle}"
                );
                format!("hurt:{angle}")
            }
            ids::ANIMATE => {
                r.varint().unwrap();
                format!("animate:{}", r.u8().unwrap())
            }
            ids::ENTITY_EVENT => {
                if i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap()) != own {
                    continue;
                }
                format!("event:{}", r.u8().unwrap())
            }
            ids::COOLDOWN => {
                assert_eq!(r.string(128).unwrap(), "minecraft:shield");
                format!("cooldown:{}", r.varint().unwrap())
            }
            ids::SET_ENTITY_MOTION if r.varint().unwrap() == own => {
                // The raw arrow hit has no entity tracking pass. Its impulse
                // appears in the server velocity column instead.
                let v = arrow_motion
                    .or_else(|| expected.split('/').find_map(|s| s.strip_prefix("motion:")))
                    .expect("unexpected velocity update");
                assert_eq!(
                    body,
                    encode(&play::SetEntityMotion {
                        entity_id: own,
                        velocity: vector(v)
                    })
                );
                if arrow_motion.is_some() {
                    continue;
                }
                format!("motion:{v}")
            }
            ids::CONTAINER_SET_SLOT => {
                r.varint().unwrap();
                r.varint().unwrap();
                format!("slot:{}", r.u16().unwrap())
            }
            ids::SET_HEALTH => format!("hp:{:?}", r.f32().unwrap()),
            ids::PLAYER_COMBAT_KILL => {
                assert!(body.windows(19).any(|w| w == b"death.attack.player"));
                for name in [b"Bob".as_slice(), b"Alice"] {
                    assert!(body.windows(name.len()).any(|w| w == name));
                }
                "death:Bob_was_slain_by_Alice".to_owned()
            }
            _ => continue,
        };
        events.push(event);
    }
    if events.is_empty() {
        "-".into()
    } else {
        events.join("/")
    }
}

#[test]
fn replay_vanilla_combat() {
    let Some(path) = std::env::var_os("GLOWBERRY_COMBAT_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut cases = 0;
    for case in trace.split("setup ").skip(1) {
        let mut lines = case.lines();
        let setup = lines.next().unwrap().split_whitespace().collect::<Vec<_>>();
        let [
            name,
            weapon,
            z,
            yaw,
            hp,
            pig,
            fall,
            movement,
            sprint,
            ground,
            guard,
            main,
            wear,
            chest,
            late,
            swap,
            pvp,
            team,
            friendly,
            charge,
            riding,
            passenger,
        ] = setup[..]
        else {
            panic!("invalid setup {setup:?}")
        };
        let (_dir, mut game, mut clients) = arena();
        game.world
            .set_game_rule(find_rule("pvp").unwrap(), RuleValue::Bool(pvp == "true"));
        if team == "true" {
            game.teams.push(Team {
                name: "test".into(),
                friendly_fire: friendly == "true",
            });
            for p in &mut game.players {
                p.combat.team = Some(0);
            }
        }
        let pig = game
            .summon(
                "minecraft:pig",
                vector(pig),
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        let mob = game.entities.mob_mut(pig);
        mob.on_ground = true;
        let pig_id = mob.id;
        let a = &mut game.players[0];
        a.tracking.insert(pig_id);
        a.inventory.set_slot(36, item(weapon));
        a.update_attack_item(game.ticks - charge.parse::<u64>().unwrap());
        a.sprinting = sprint == "true";
        a.vitals.fall_distance = fall.parse().unwrap();
        a.on_ground = a.vitals.fall_distance == 0.;
        let b = &mut game.players[1];
        b.position[2] = z.parse().unwrap();
        b.yaw = yaw.parse().unwrap();
        b.vitals.health = hp.parse().unwrap();
        b.on_ground = ground == "true";
        let slot = if main == "true" { 36 } else { 45 };
        if chest == "true" {
            b.inventory.set_slot(6, item("iron_chestplate"));
        }
        let defender = b.entity_id;
        if let Ok(ticks) = guard.parse::<u64>() {
            let shield = item("shield").with_component(
                ComponentType::from_name("minecraft:damage").unwrap(),
                Some(Component::Integer(wear.parse().unwrap())),
            );
            b.inventory.set_slot(slot, shield);
            use_hand(
                &mut game,
                1,
                if slot == 36 { Hand::Main } else { Hand::Off },
            );
            game.players[1].draw.as_mut().unwrap().start -= ticks;
        }
        for (i, rx) in clients.iter_mut().enumerate() {
            game.tick_player_use(i);
            let player = &mut game.players[i];
            player.sync_vitals();
            slots(player);
            while rx.try_recv().is_ok() {}
        }
        game.players[0].known_movement = vector(movement);
        if late == "true" {
            game.players[1]
                .inventory
                .set_slot(6, item("iron_chestplate"));
        }
        if swap == "true" {
            game.players[1].inventory.set_slot(slot, ItemStack::EMPTY);
        }
        if riding == "true" {
            assert!(game.mount(0, pig));
            game.entities.mob_mut(pig).vel = [0., 0., 0.6];
        }
        if passenger == "true" {
            assert!(game.mount(1, pig));
        }
        for line in lines {
            let row = line.split_whitespace().collect::<Vec<_>>();
            let [
                scenario,
                tick,
                before,
                after,
                health_a,
                health_b,
                health_pig,
                fall,
                weapon,
                shield,
                armour,
                immunity,
                using,
                disabled,
                sprinting,
                _,
                motion,
                velocity,
                left,
                right,
                mounted,
                ridden,
                action,
                forward,
                target,
                target_z,
            ] = row[..]
            else {
                panic!("{line}")
            };
            assert_eq!(scenario, name);
            let close = |value: f32, expected: &str| {
                assert!(
                    (value - expected.parse::<f32>().unwrap()).abs() < 1e-5,
                    "{name} {tick}: {value} != {expected}"
                )
            };
            close(game.players[0].charge(game.ticks), before);
            let a = &game.players[0];
            let attacker = a.entity_id;
            match action {
                "hit" => game.attack(0, defender),
                "mob" => game.attack(0, pig_id),
                "jab" => game.jab(0),
                "arrow" => {
                    game.hurt_with_source(
                        1,
                        DamageKind::Arrow,
                        6.,
                        HitSource {
                            cause: Some((attacker, a.position)),
                            direct: Some(999),
                            direction: Some([0., 1.]),
                            ..HitSource::default()
                        },
                    );
                }
                "start" => {
                    use_hand(&mut game, 0, Hand::Main);
                    // Vanilla starts use directly, skipping the item's use sound.
                    while clients[1].try_recv().is_ok() {}
                }
                "tick" => {
                    game.ticks += 1;
                    game.players[1].position[2] = target_z.parse().unwrap();
                    for (i, speed) in [forward, target].into_iter().enumerate() {
                        game.tick_combat(i);
                        // The probe fixes both players' feet at y 100 before
                        // each contact, including a passenger on the pig.
                        game.players[i].position[1] = 100.;
                        game.players[i].vitals.tick();
                        game.tick_player_use(i);
                        let p = &mut game.players[i];
                        p.known_movement = vector(speed).map(|v| v / 20.);
                        if p.combat.mount.is_none() {
                            p.on_ground = true;
                        }
                        slots(p);
                    }
                    game.finish_combat_tick();
                }
                _ => panic!("{action}"),
            }
            let a = &game.players[0];
            let b = &game.players[1];
            let mob = game.entities.mob(pig);
            close(a.charge(game.ticks), after);
            close(a.vitals.health, health_a);
            close(b.vitals.health, health_b);
            close(mob.health, health_pig);
            close(a.vitals.fall_distance as f32, fall);
            for (value, expected) in [
                (damage(a.inventory.main_hand()), weapon),
                (damage(b.inventory.slot(slot)), shield),
                (damage(b.inventory.slot(6)), armour),
                (b.vitals.invulnerable_ticks, immunity),
            ] {
                assert_eq!(value, expected.parse::<i32>().unwrap(), "{name} {tick}");
            }
            for (value, expected) in [
                (b.draw.is_some(), using),
                (b.combat.disabled > 0, disabled),
                (a.sprinting, sprinting),
                (a.combat.mount.is_some(), mounted),
                (b.combat.mount.is_some(), ridden),
            ] {
                assert_eq!(value, expected == "true", "{name} {tick}");
            }
            for (actual, expected) in mob.vel.into_iter().zip(vector(velocity)) {
                assert!(
                    (actual - expected).abs() < 1e-5,
                    "{name} {tick}: {actual} != {expected}"
                );
            }
            for ((rx, own), expected) in clients
                .iter_mut()
                .zip([attacker, defender])
                .zip([left, right])
            {
                let actual = packets(
                    rx,
                    own,
                    attacker,
                    expected,
                    (action == "arrow").then_some(motion),
                );
                assert_eq!(actual, expected, "{name} {tick} player {own}");
            }
        }
        game.world.shutdown();
        cases += 1;
    }
    assert!(cases > 0);
}
