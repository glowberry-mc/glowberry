use super::*;
use crate::{
    entity::{FANGS, SPLASH_POTIONS, mob::test_type},
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
};
use glowberry_anvil::Difficulty;
use glowberry_data::block;

fn vector(s: &str) -> [f64; 3] {
    let mut fields = s.split(',');
    std::array::from_fn(|_| {
        fields
            .next()
            .unwrap()
            .trim_end_matches('d')
            .parse()
            .unwrap()
    })
}

fn arena() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for x in 0..16 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
        }
    }
    (dir, game)
}

#[test]
fn illagers_replay_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_ILLAGER_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = arena();
    let pos = [3.5, 80., 8.5];
    let mut saved_count = 0;
    for row in trace.lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        match fields[..] {
            ["type", name, h, w, y, eyes, speed, range, tracking, hand] => {
                let slot = game.summon(name, pos, Compound::new()).unwrap();
                let mob = game.entities.mob(slot);
                let [width, height, eye] = mob.dimensions();
                for (value, reference) in [
                    f64::from(mob.health),
                    width,
                    height,
                    eye,
                    mob.speed(),
                    mob.follow_range(),
                    mob.ty.tracking_range,
                ]
                .into_iter()
                .zip([h, w, y, eyes, speed, range, tracking])
                {
                    assert!(
                        (value - reference.parse::<f64>().unwrap()).abs() < 0.00001,
                        "{row}: {value}"
                    );
                }
                assert_eq!(mob.equipment("mainhand").item().name(), hand);
                if matches!(name, "minecraft:giant" | "minecraft:illusioner") {
                    assert!(mob.ty.natural_spawn.is_none());
                }
            }
            ["save", name, hex] => {
                let bytes: Vec<_> = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect();
                let data = glowberry_nbt::read_disk_compound_slice(
                    &mut &bytes[..],
                    glowberry_nbt::Limits::unlimited(),
                )
                .unwrap();
                let StoredEntity::Mob(mob) = StoredEntity::read_counting(
                    data.clone(),
                    game.world.mob_registry(),
                    &mut Default::default(),
                )
                .unwrap() else {
                    panic!("{name} stayed dormant")
                };
                assert_eq!(mob.type_id.name(), name);
                let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
                for key in [
                    "equipment",
                    "owner",
                    "bound_pos",
                    "life_ticks",
                    "PatrolLeader",
                    "CanJoinRaid",
                    "Wave",
                    "SpellTicks",
                    "Health",
                    "UUID",
                ] {
                    assert_eq!(saved.get(key), data.get(key), "{name} {key}");
                }
                saved_count += 1;
            }
            _ => {}
        }
    }
    assert_eq!(saved_count, 8);
    game.entities.remove_where(|_, _| true);
    let beast = game
        .summon(
            "minecraft:ravager",
            pos,
            Compound::new().with("StunTick", 40_i32),
        )
        .unwrap();
    let dummy = game
        .summon("minecraft:giant", [5.5, 80., 8.5], Compound::new())
        .unwrap();
    let rider = Mob::new(test_type(illager::PILLAGER), 1, pos);
    let seat = crate::entity::riding::seat(
        game.entities.mob(beast),
        (rider.ty.riding.rider_offset)(&rider),
    );
    let expected = trace
        .lines()
        .find_map(|l| l.strip_prefix("seat "))
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!((seat[1] - 80. - expected).abs() < 1e-6);
    for row in trace.lines().filter(|l| l.starts_with("stun ")) {
        let mut fields = row.split_whitespace().skip(2);
        illager::ravager_speed(game.entities.mob_mut(beast));
        game.ravager_busy(beast);
        let state = game.entities.mob(beast).state;
        assert_eq!(game.entities.mob(beast).speed(), 0.);
        for ticks in &state[1..=2] {
            assert_eq!(
                *ticks,
                fields.next().unwrap().parse::<u8>().unwrap(),
                "{row}"
            );
        }
        assert_eq!(
            game.entities.mob(dummy).health,
            fields.next().unwrap().parse::<f32>().unwrap(),
            "{row}"
        );
    }
    let vex = game
        .summon(
            illager::VEX,
            pos,
            Compound::new().with("NoAI", true).with("life_ticks", 3_i32),
        )
        .unwrap();
    for row in trace.lines().filter(|l| l.starts_with("life ")) {
        game.tick_mob(vex, 0);
        let mob = game.entities.mob(vex);
        assert!(
            row.ends_with(&format!(" {:.1} {}", mob.health, illager::life(mob))),
            "{row}"
        );
    }
    game.entities.remove_where(|_, _| true);
    let _packets = join_probe(&mut game, [11.5, 80., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    let victim = Some(Living::Player(0));
    let evoker = game
        .summon("minecraft:evoker", pos, Compound::new())
        .unwrap();
    let mut shots = trace
        .lines()
        .filter(|l| l.starts_with("shot minecraft:evoker "));
    for t in 1..=150 {
        let before = game.entities.len();
        game.evoker_goal(evoker, victim);
        let prefix = format!("xspell {} ", t - 1);
        if let Some(row) = trace.lines().find_map(|l| l.strip_prefix(&prefix)) {
            let mob = game.entities.mob(evoker);
            let mut values = crate::entity::mob::Metadata::new();
            (mob.ty.hooks.metadata.unwrap())(mob, &mut values);
            let [
                (16, play::EntityData::Bool(false)),
                (17, play::EntityData::Byte(id)),
            ] = values.as_slice()
            else {
                panic!("expected the idle celebration flag and spell metadata")
            };
            assert_eq!(
                *id,
                row.split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u8>()
                    .unwrap(),
                "{row}"
            );
        }
        for i in before..game.entities.len() {
            let s = game.entities.at(i);
            let line = shots.next().unwrap();
            assert!(
                line.starts_with(&format!(
                    "shot minecraft:evoker {t} {} ",
                    game.entities.description(s).0
                )),
                "{line}"
            );
            if s.pool() == FANGS {
                let fang = game.entities.fangs(s);
                assert!(line.contains(&format!(" {:.3} {:.3} ", fang.pos[0], fang.pos[2])));
                assert!(line.contains(&format!("Warmup:{}", fang.warmup)));
            } else {
                let mob = game.entities.mob(s);
                assert_eq!(
                    saved::read_uuid(mob.extra.as_ref().unwrap(), "owner"),
                    Some(game.entities.mob(evoker).uuid.as_u128())
                );
                assert!((600..2400).contains(&illager::life(mob)));
            }
        }
    }
    assert!(shots.next().is_none());
    game.entities.remove_where(|_, _| true);
    let witch = game.summon(storm::WITCH, pos, Compound::new()).unwrap();
    let golem = game
        .summon("minecraft:iron_golem", [9.5, 80., 8.5], Compound::new())
        .unwrap();
    let victim = Some(Living::Mob(golem));
    game.rng = crate::rng::Rng::seeded(42);
    for _ in 0..61 {
        game.witch_goal(witch, victim);
    }
    assert_eq!(game.entities.len(), 3);
    let slot = game.entities.at(2);
    assert_eq!(slot.pool(), SPLASH_POTIONS);
    let shot = game.entities.fireball(slot);
    let stack = shot.stack(projectile::Thrown::Splash);
    let name = crate::potion::name(&stack).unwrap();
    let row = trace
        .lines()
        .find(|l| l.starts_with("shot minecraft:witch 61 ") && l.contains(name))
        .unwrap();
    let motion = row
        .split_once("Motion:[")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0;
    let [vx, vy, vz] = vector(motion);
    let [x, y, z] = shot.velocity;
    assert!(
        (y / x.hypot(z) - vy / vx.hypot(vz)).abs() < 0.19,
        "{row} {:?}",
        shot.velocity
    );
    for range in [1.5, 6.] {
        let rows = trace
            .lines()
            .filter_map(|l| l.strip_prefix(&format!("aim {range:.1} ")));
        let mut sum = [0.; 3];
        let mut count = 0;
        game.entities.mob_mut(golem).pos[0] = pos[0] + range;
        game.entities.mob_mut(golem).vel = [0., 0., 0.8];
        for row in rows {
            let mut state = game.entities.mob(witch).goals.hostile();
            state.attack_cooldown = 1;
            game.entities.mob_mut(witch).goals.set_hostile(state);
            let next = game.entities.len();
            game.witch_goal(witch, victim);
            let velocity = game.entities.fireball(game.entities.at(next)).velocity;
            for ((s, v), reference) in sum.iter_mut().zip(velocity).zip(vector(row)) {
                *s += v - reference;
            }
            count += 1;
        }
        if count > 0 {
            assert_eq!(count, 64);
            assert!(
                sum.iter().all(|d| d.abs() / 64. < 0.035),
                "{range}: {sum:?}"
            );
        }
    }
    game.players[0].position = [pos[0] + 6., pos[1], pos[2]];
    for row in trace
        .lines()
        .filter(|l| l.starts_with("xlead ") || l.starts_with("spread "))
    {
        let fields: Vec<_> = row.split_whitespace().collect();
        let mode = fields[1];
        game.world.set_difficulty(match mode {
            "easy" => Difficulty::Easy,
            "hard" => Difficulty::Hard,
            _ => Difficulty::Normal,
        });
        game.players[0].known_movement = [0., 0., if mode == "known" { 0.8 } else { 0. }];
        game.players[0].set_motion([0., 0., if mode == "delta" { 0.8 } else { 0. }]);
        let count = fields[2].parse::<usize>().unwrap();
        let mut sum = 0.;
        for _ in 0..count {
            let mut state = game.entities.mob(witch).goals.hostile();
            state.attack_cooldown = 1;
            game.entities.mob_mut(witch).goals.set_hostile(state);
            let next = game.entities.len();
            game.witch_goal(witch, Some(Living::Player(0)));
            let [x, _, z] = game.entities.fireball(game.entities.at(next)).velocity;
            sum += if fields[0] == "spread" { z * z } else { z / x };
        }
        let mean = sum / count as f64;
        let expected = fields[3].parse::<f64>().unwrap();
        if fields[0] == "spread" {
            assert!(
                (mean.sqrt() / expected - 1.).abs() < 0.2,
                "{row}: {}",
                mean.sqrt()
            );
        } else {
            assert!((mean - expected).abs() < 0.035, "{row}: {mean}");
        }
    }
    game.entities.mob_mut(witch).health = 8.;
    for _ in 0..400 {
        game.witch_goal(witch, None);
        if game.entities.mob(witch).health > 8. {
            break;
        }
    }
    assert_eq!(game.entities.mob(witch).health, 12.);
    game.world.shutdown();
}

#[test]
fn illager_pursuit_and_crossbow_volleys() {
    let (_dir, mut game) = arena();
    let _packets = join_probe(&mut game, [11.5, 80., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    let pos = [3.5, 80., 8.5];
    let guard = game
        .summon("minecraft:vindicator", pos, Compound::new())
        .unwrap();
    game.entities.mob_mut(guard).goal_target = game.players[0].entity_id;
    game.entities.mob_mut(guard).on_ground = true;
    for _ in 0..40 {
        game.tick_mob(guard, 0);
    }
    let health = Living::Player(0).health(&game);
    assert_eq!(health, 7.);
    let archer = game
        .summon(illager::PILLAGER, pos, Compound::new())
        .unwrap();
    game.entities.mob_mut(archer).goal_target = game.players[0].entity_id;
    game.entities.mob_mut(archer).on_ground = true;
    let mut volleys = Vec::new();
    for t in 1..=200 {
        let before = game.entities.len();
        game.tick_mob(archer, 0);
        if game.entities.len() > before {
            assert_eq!(game.entities.at(before).pool(), ARROWS);
            volleys.push(t);
        }
    }
    assert!(volleys.len() >= 3, "{volleys:?}");
    if let Ok(path) = std::env::var("GLOWBERRY_ILLAGER_TRACE") {
        let trace = std::fs::read_to_string(path).unwrap();
        assert!(
            trace
                .lines()
                .any(|l| l.starts_with("combat minecraft:vindicator ")
                    && l.contains(&format!(" {:.1} ", 80. + health)))
        );
        let observed: Vec<i32> = trace
            .lines()
            .filter_map(|l| l.strip_prefix("shot minecraft:pillager "))
            .map(|s| s.split_whitespace().next().unwrap().parse().unwrap())
            .collect();
        for ticks in [observed, volleys] {
            assert!((49..=71).contains(&ticks[0]));
            assert!(
                ticks
                    .windows(2)
                    .all(|pair| (45..=67).contains(&(pair[1] - pair[0])))
            );
        }
    }
    game.world.shutdown();
}

#[test]
fn mansion_occupants_promote_without_motion_and_fangs_survive_reload() {
    let (_dir, mut game) = arena();
    for (i, name) in ["minecraft:vindicator", "minecraft:evoker"]
        .into_iter()
        .enumerate()
    {
        let data = Compound::new()
            .with("id", name)
            .with("UUID", saved::uuid_words(i as u128 + 1))
            .with("Pos", [3.5, 80., 8.5].map(Tag::Double).to_vec())
            .with("Rotation", vec![Tag::Float(0.); 2])
            .with("PersistenceRequired", true);
        let entity =
            StoredEntity::read_counting(data, game.world.mob_registry(), &mut Default::default())
                .unwrap();
        let StoredEntity::Mob(mob) = entity else {
            panic!("dormant mansion occupant")
        };
        assert!(mob.excluded_from_spawn_caps());
        assert_eq!(mob.vel, [0.; 3]);
    }
    let evoker = game
        .summon("minecraft:evoker", [3.5, 80., 8.5], Compound::new())
        .unwrap();
    let owner = game.entities.mob(evoker).uuid.as_u128();
    let pig = game
        .summon("minecraft:pig", [4.75, 80., 8.5], Compound::new())
        .unwrap();
    game.cast_fangs(owner, [3.5, 80., 8.5], [11.5, 80., 8.5]);
    let slot = game
        .entities
        .all_slots()
        .find(|s| s.pool() == FANGS)
        .unwrap();
    for _ in 0..7 {
        game.tick_fangs(slot);
    }
    assert_eq!(game.entities.mob(pig).health, 10.);
    let data = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    assert_eq!(saved::read_uuid(&data, "Owner"), Some(owner));
    let StoredEntity::Fangs(restored) =
        StoredEntity::read_counting(data, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!("dormant fangs")
    };
    let id = game.entities.fangs(slot).id;
    *game.entities.fangs_mut(slot) = restored;
    game.entities.fangs_mut(slot).id = id;
    game.tick_fangs(slot);
    assert_eq!(game.entities.mob(pig).health, 4.);
    for _ in 0..15 {
        game.tick_fangs(slot);
    }
    assert!(game.entities.removed(slot));
    game.world.shutdown();
}

#[test]
fn illager_encounters_replay_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_ILLAGER_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = arena();
    game.rng = crate::rng::Rng::seeded(17);
    let pos = [4., 80., 8.];
    for row in trace.lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        game.entities.remove_where(|_, _| true);
        match fields[..] {
            ["resist", kind, expected] => {
                let mob = Mob::new(test_type(kind), 42, pos);
                assert_eq!(1. - mob.knockback_scale(), expected.parse::<f64>().unwrap());
            }
            ["target", kind, prey, expected] | [kind @ "xjohnny", prey, expected] => {
                let mut data = Compound::new();
                if kind == "xjohnny" || prey == "minecraft:pig" {
                    data.insert("CustomName", "Johnny");
                }
                let kind = if kind == "xjohnny" {
                    "minecraft:vindicator"
                } else {
                    kind
                };
                let hunter = game.summon(kind, pos, data).unwrap();
                let other = game
                    .summon(prey, [10., 80., 8.], Compound::new().with("Age", -200_i32))
                    .unwrap();
                let hostile = game.entities.mob(hunter).ty.hostile.as_ref().unwrap();
                for _ in 0..100 {
                    game.hostile_goal(hunter, hostile);
                    if game.entities.mob(hunter).goal_target != 0 {
                        break;
                    }
                }
                assert_eq!(
                    game.entities.mob(hunter).goal_target == game.entities.mob(other).id,
                    expected == "true",
                    "{row}"
                );
            }
            ["gear", kind, expected] => {
                let s = game.summon(kind, pos, Compound::new()).unwrap();
                let base = game.entities.mob(s);
                let mut count = 0_i32;
                for _ in 0..300 {
                    let mut mob = base.clone();
                    enchant_weapon(&mut mob, 1., &mut game.rng);
                    count +=
                        i32::from(!enchanting::list(&mob.equipment("mainhand"), false).is_empty());
                }
                let expected = expected.parse::<i32>().unwrap();
                assert_eq!(count == 0, expected == 0, "{row}");
                assert!((count - expected).abs() < 42, "{row}: {count}");
            }
            ["raid", storm::WITCH, expected] => {
                let slot = game.summon(storm::WITCH, pos, Compound::new()).unwrap();
                let summoned = StoredEntity::Mob(game.entities.mob(slot).clone())
                    .into_nbt()
                    .unwrap();
                assert_eq!(summoned.bool("CanJoinRaid"), Some(true));
                let mut witch = Mob::new(test_type(storm::WITCH), 42, pos);
                witch.set_generated(
                    &glowberry_data::spawns::Spot::of(0),
                    0,
                    Difficulty::Normal,
                    &mut glowberry_features::random::FeatureRandom::new(42),
                );
                let nbt = StoredEntity::Mob(witch).into_nbt().unwrap();
                assert_eq!(nbt.bool("CanJoinRaid"), Some(expected == "true"));
            }
            ["captain", leader, empty] => {
                let s = game
                    .summon(
                        illager::PILLAGER,
                        pos,
                        Compound::new().with("PatrolLeader", true),
                    )
                    .unwrap();
                let mob = game.entities.mob(s);
                assert_eq!(mob.equipment("head").is_empty(), empty == "true");
                assert_eq!(
                    mob.extra.as_ref().unwrap().bool("PatrolLeader"),
                    Some(leader == "true")
                );
            }
            ["fang", kind, expected] => {
                let caster = game
                    .summon("minecraft:evoker", pos, Compound::new())
                    .unwrap();
                let victim = game.summon(kind, [5.25, 80., 8.], Compound::new()).unwrap();
                game.cast_fangs(
                    game.entities.mob(caster).uuid.as_u128(),
                    pos,
                    [12., 80., 8.],
                );
                let fang = game.entities.at(2);
                for _ in 0..8 {
                    game.tick_fangs(fang);
                }
                assert_eq!(
                    game.entities.mob(victim).health,
                    expected.parse::<f32>().unwrap(),
                    "{row}"
                );
            }
            _ => {}
        }
    }
    game.entities.remove_where(|_, _| true);
    let caster = game
        .summon("minecraft:evoker", pos, Compound::new())
        .unwrap();
    let sheep = game
        .summon(
            "minecraft:sheep",
            [7., 80., 8.],
            Compound::new().with("Color", 11_i8),
        )
        .unwrap();
    for row in trace.lines().filter(|l| l.starts_with("wool ")) {
        game.evoker_goal(caster, None);
        let fields: Vec<_> = row.split_whitespace().collect();
        assert_eq!(
            game.entities.mob(caster).state[0],
            fields[2].parse::<u8>().unwrap(),
            "{row}"
        );
        // Alternate goal updates put the colour change on tick 38 or 39.
        if fields[1] != "38" {
            assert_eq!(
                game.entities.mob(sheep).state[0],
                if fields[3] == "red" { 14 } else { 11 },
                "{row}"
            );
        }
    }
    let mut packets = join_probe(&mut game, [4., 80., 10.]);
    game.players[0].game_mode = GameMode::Survival;
    let casts: Vec<_> = trace
        .lines()
        .filter_map(|l| l.strip_prefix("flee "))
        .map(|r| r.split_once(' ').unwrap().1.parse::<u8>().unwrap())
        .collect();
    if !casts.is_empty() {
        assert!(casts.iter().any(|&ticks| ticks > 0));
        game.players[0].position[2] = pos[2] + 3.;
        for ticks in casts.into_iter().filter(|&t| t != 0) {
            game.entities.mob_mut(caster).state = [0; 5];
            // Start at target acquisition to factor out the random search delay.
            for _ in ticks..=100 {
                let goal = game.evoker_goal(caster, Some(Living::Player(0))).unwrap();
                assert!(matches!(goal.pursuit, Some(Pursuit::Hold)));
            }
            assert_eq!(game.entities.mob(caster).state[0], ticks);
        }
        for (distance, expected) in [(3., 1.), (7.5, 0.6)] {
            game.players[0].position[2] = pos[2] + distance;
            game.entities.mob_mut(caster).state = [0, 0, 10, 10, 10];
            let target = game.evoker_goal(caster, Some(Living::Player(0))).unwrap();
            assert!(target.feet[2] < pos[2]);
            assert!(
                matches!(target.pursuit, Some(Pursuit::Visit { speed, .. }) if speed == expected)
            );
        }
        game.players[0].position[2] = pos[2] + 2.;
    }
    let beast = game
        .summon("minecraft:ravager", pos, Compound::new())
        .unwrap();
    let id = game.entities.mob(beast).id;
    game.players[0].tracking.insert(id);
    for row in trace.lines().filter(|l| l.starts_with("block ")) {
        let fields: Vec<_> = row.split_whitespace().collect();
        let stun = fields[1].parse::<u8>().unwrap();
        let expected = encode(&play::AddEntityMotion {
            entity_id: game.players[0].entity_id,
            impulse: vector(fields[2]),
        });
        for _ in 0..64 {
            while packets.try_recv().is_ok() {}
            game.entities.mob_mut(beast).state[1] = 0;
            game.ravager_blocked(id, 0);
            if game.entities.mob(beast).state[1] == stun {
                break;
            }
        }
        assert_eq!(game.entities.mob(beast).state[1], stun);
        assert!(
            std::iter::from_fn(|| packets.try_recv().ok()).any(|p| p == expected),
            "{row}"
        );
    }
    if trace
        .lines()
        .any(|l| l.starts_with("roar ") && l.contains("event:69"))
    {
        while packets.try_recv().is_ok() {}
        game.entities.mob_mut(beast).state = [0, 0, 11, 0, 0];
        game.ravager_blocked(id, 0);
        assert!(packets.try_recv().is_err());
        illager::ravager_speed(game.entities.mob_mut(beast));
        game.ravager_busy(beast);
        let event = encode(&play::EntityEvent {
            entity_id: id,
            event: 69,
        });
        let push = encode(&play::AddEntityMotion {
            entity_id: game.players[0].entity_id,
            impulse: strong_push(0., 2.),
        });
        let sent: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok()).collect();
        assert!(sent.contains(&event));
        assert!(!sent.contains(&push));
    }
    for row in trace.lines().filter(|l| l.starts_with("xspeed ")) {
        let fields: Vec<_> = row.split_whitespace().collect();
        if fields[1] == "1" {
            let mob = game.entities.mob_mut(beast);
            mob.state = mob.ty.initial_state;
            mob.state[0] = 10;
            mob.goal_target = game.players[0].entity_id;
        }
        illager::ravager_speed(game.entities.mob_mut(beast));
        game.ravager_busy(beast);
        let mob = game.entities.mob(beast);
        assert_eq!(mob.state[0], fields[2].parse::<u8>().unwrap());
        assert!(
            (mob.speed() - fields[3].parse::<f64>().unwrap()).abs() < 0.00002,
            "{row}: {}",
            mob.speed()
        );
    }
    for row in trace.lines().filter(|l| l.starts_with("leaves ")) {
        let fields: Vec<_> = row.split_whitespace().collect();
        let leaf = BlockPos::new(4, 81, 9);
        if fields[2] == "1" {
            game.world.set_game_rule(
                glowberry_anvil::gamerules::find_rule("mob_griefing").unwrap(),
                glowberry_anvil::gamerules::RuleValue::Bool(fields[1] == "true"),
            );
            game.world.set_block(leaf, block::OAK_LEAVES);
            // The probe starts six blocks from its target, outside bite range.
            game.players[0].position[2] = pos[2] + 6.;
            let mob = game.entities.mob_mut(beast);
            mob.pos = pos;
            mob.state = mob.ty.initial_state;
            mob.set_attribute("minecraft:movement_speed", mob.ty.speed);
            mob.goal_target = game.players[0].entity_id;
            mob.on_ground = true;
            mob.vel = [0., -0.1, 0.3];
        }
        game.tick_mob(beast, 0);
        assert_eq!(
            game.world.block(leaf).data().is_air(),
            fields[3] == "true",
            "{row}"
        );
        assert!(
            (game.entities.mob(beast).speed() - fields[4].parse::<f64>().unwrap()).abs() < 0.00001,
            "{row}"
        );
    }
    game.world.shutdown();
}

#[test]
fn illusions_match_vanilla() {
    use crate::effects::Effects;
    use glowberry_data::SoundEventId;
    use glowberry_protocol::{Clientbound, Reader, packets::block::Sound};

    let Ok(path) = std::env::var("GLOWBERRY_ILLUSIONS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = arena();
    let pos = [3.5, 80., 8.5];
    let mut viewers = [
        join_probe(&mut game, [11.5, 80., 8.5]),
        join_probe(&mut game, [4., 80., 11.]),
    ];
    game.players[0].game_mode = GameMode::Survival;
    game.players[1].game_mode = GameMode::Spectator;
    let duration = |effects: &Effects, name| {
        effects
            .iter()
            .find(|e| e.id.name() == name)
            .map_or(0, |e| e.duration)
    };
    for case in trace.split("case ").skip(1) {
        let mut rows = case.lines().peekable();
        let header = rows.next().unwrap();
        let mut fields = header.split_whitespace();
        let mode = fields.next().unwrap();
        let parity = fields.next().unwrap().parse::<i32>().unwrap();
        game.entities.remove_where(|_, _| true);
        game.clear_effects(Living::Player(0), None);
        game.world.set_difficulty(match mode {
            "easy" => Difficulty::Easy,
            "normal" | "old" | "below" | "edge" | "above" => Difficulty::Normal,
            _ => Difficulty::Hard,
        });
        game.world.set_test_inhabited(
            ChunkPos { x: 0, z: 0 },
            match mode {
                "old" => 3_600_000,
                "below" => 1_199_901,
                "edge" => 1_200_000,
                "above" => 1_200_101,
                _ => 0,
            },
        );
        let golem = game
            .summon("minecraft:iron_golem", [10., 80., 8.5], Compound::new())
            .unwrap();
        let caster = game
            .summon_command("minecraft:illusioner", pos, Some(Compound::new()))
            .unwrap();
        // Match the phase of the probe's goal selector without changing the entity id.
        let phase = (game.entities.mob(caster).id & 1) ^ parity;
        for player in &mut game.players {
            player.tracking.insert(game.entities.mob(caster).id);
        }
        let mut pose = 0;
        let mut flags = 0;
        let mut reload = false;
        for packets in &mut viewers {
            while packets.try_recv().is_ok() {}
        }
        while let Some(line) = rows.next() {
            if let Some(next) = line.strip_prefix("reload ") {
                let mob = game.entities.mob(caster);
                let id = mob.id;
                let data = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
                let StoredEntity::Mob(mut loaded) = StoredEntity::read_counting(
                    data,
                    game.world.mob_registry(),
                    &mut Default::default(),
                )
                .unwrap() else {
                    panic!()
                };
                loaded.id = id;
                *game.entities.mob_mut(caster) = loaded;
                assert_eq!(next.parse::<i32>().unwrap(), parity);
                pose = 0;
                reload = true;
                continue;
            }
            let ticks: Vec<i32> = line
                .strip_prefix("tick ")
                .unwrap()
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect();
            let t = ticks[0];
            if t == 60 && mode == "clear" {
                game.clear_effects(Living::Mob(caster), None);
            }
            if t == 45 {
                game.damage_mob(caster, 1., "minecraft:generic", None, 0, false);
            }
            let target = if mode == "player" || (100..260).contains(&t) {
                Living::Player(0)
            } else {
                Living::Mob(golem)
            };
            game.players[0].game_mode = if matches!(target, Living::Player(_)) {
                GameMode::Survival
            } else {
                GameMode::Spectator
            };
            let id = target.id(&game);
            let mob = game.entities.mob_mut(caster);
            mob.goal_target = id;
            mob.pos = pos;
            mob.vel = [0.; 3];
            if mob.ticks == 1 {
                mob.ticks += phase as u32;
            }
            if reload {
                game.tick_mob_effects(golem);
            }
            game.tick_mob(caster, 0);
            if !reload {
                game.tick_mob_effects(golem);
            }
            game.tick_player_effects(0);
            let mob = game.entities.mob(caster);
            assert_eq!(
                [
                    i32::from(mob.state[4]),
                    duration(&mob.effects, "minecraft:invisibility"),
                    duration(&game.entities.mob(golem).effects, "minecraft:blindness"),
                    duration(&game.players[0].effects, "minecraft:blindness")
                ],
                ticks[1..],
                "{mode} {line}"
            );
            let mut expected = Vec::new();
            let mut changed = false;
            while let Some(row) =
                rows.next_if(|r| !r.starts_with("tick ") && !r.starts_with("reload "))
            {
                let f: Vec<_> = row.split_whitespace().collect();
                match f[..] {
                    ["meta", "Near", "17", value] => {
                        pose = value.parse().unwrap();
                        changed = true;
                    }
                    ["meta", "Near", "0", value] => {
                        flags = value.parse().unwrap();
                        changed = true;
                    }
                    ["sound", "near", name, "hostile", ..]
                        if name.contains("prepare_") || name.ends_with("cast_spell") =>
                    {
                        expected.push(name)
                    }
                    _ => {}
                }
            }
            assert_eq!(mob.effects.shared_flags(), flags, "{mode} {line}");
            let caster_id = mob.id;
            game.sync_mob(caster, true);
            for packets in &mut viewers {
                let mut synced = false;
                let mut sounds = Vec::new();
                while let Ok(body) = packets.try_recv() {
                    let mut r = Reader::new(&body);
                    let packet = r.varint().unwrap();
                    if packet == play::SetEntityData::ID && r.varint().unwrap() == caster_id {
                        assert!(body.ends_with(&[17, 0, pose, 255]), "{mode} {line}");
                        synced = true;
                    }
                    if packet == Sound::ID {
                        let name = SoundEventId((r.varint().unwrap() - 1) as u16).name();
                        if name.contains("prepare_") || name.ends_with("cast_spell") {
                            assert_eq!(r.varint().unwrap(), 5);
                            sounds.push(name.strip_prefix("minecraft:").unwrap());
                        }
                    }
                }
                assert!(!changed || synced, "{mode} {line}");
                assert_eq!(sounds, expected, "{mode} {line}");
            }
        }
    }
    game.world.shutdown();
}

#[test]
fn mirror_ends_celebration_and_releases_its_cooldown() {
    let (_dir, mut game) = arena();
    let _packets = join_probe(&mut game, [11.5, 80., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    let pos = [3.5, 80., 8.5];
    let slot = game
        .summon_command("minecraft:illusioner", pos, Some(Compound::new()))
        .unwrap();
    let mob = game.entities.mob_mut(slot);
    mob.goal_target = game.players[0].entity_id;
    illager::celebrate(mob, true);
    game.tick_mob(slot, 0);
    assert!(!illager::celebrating(game.entities.mob(slot)));
    assert!(metadata(game.entities.mob(slot), false).ends_with(&[17, 0, 4, 255]));
    for _ in 1..341 {
        // Strafing can carry it out of the only loaded chunk, where it and
        // its cooldown stop ticking.
        let mob = game.entities.mob_mut(slot);
        (mob.pos, mob.vel) = (pos, [0.; 3]);
        game.tick_mob(slot, 0);
    }
    let mob = game.entities.mob(slot);
    assert_eq!(mob.effects.level("minecraft:invisibility"), 1);
    assert!(mob.data.is_none());
    game.world.shutdown();
}

// Record the first target, step towards the player and hit. Charge the
// full observation window for a mob that wanders out of range.
fn approaches(count: u64) -> Vec<[u32; 3]> {
    let (_dir, mut game) = arena();
    // Keep random block ticks in the same five by five plot as the seeded trials.
    game.shared.config.view_distance.set(2);
    game.shared.config.simulation_distance.set(2);
    crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
    let mut packets = join_probe(&mut game, [8.5, -60., 8.5]);
    let player = &mut game.players[0];
    player.game_mode = GameMode::Survival;
    player.spawn_protection = 0;
    player.awaiting_teleport = None;
    let data =
        crate::game::commands::saved_compound("{equipment:{mainhand:{id:iron_axe}},Health:4.0f}")
            .unwrap();
    let mut samples = Vec::new();
    for seed in 1..=count {
        game.rng = crate::rng::Rng::seeded(seed);
        let player = &mut game.players[0];
        player.position = [8.5, -60., 8.5];
        player.vitals = Default::default();
        let guard = game
            .summon_command(
                "minecraft:vindicator",
                [8.5, -60., 15.5],
                Some(data.clone()),
            )
            .unwrap();
        let mut times = [240; 3];
        for tick in 1..=240 {
            game.players[0].keep_alive_pending = None;
            game.tick();
            while packets.try_recv().is_ok() {}
            let mob = game.entities.mob(guard);
            let player = &game.players[0];
            if mob.goal_target == player.entity_id {
                times[0] = times[0].min(tick);
            }
            if mob.pos[2] < 15.5 {
                times[1] = times[1].min(tick);
            }
            if player.vitals.health < 20. {
                times[2] = tick;
                break;
            }
        }
        samples.push(times);
        game.entities.remove_where(|_, s| s == guard);
    }
    game.world.shutdown();
    samples
}

#[test]
fn vindicator_waits_for_the_next_melee_check() {
    let samples = approaches(4);
    // A target picked after landing must still wait for the check that
    // started without prey. The two goal phases differ by one tick.
    assert!(
        samples.iter().any(|[target, ..]| (4..20).contains(target)),
        "{samples:?}"
    );
    for [target, step, hit] in samples {
        assert!(
            target <= 20 && (21..=23).contains(&step) && step < hit && hit < 240,
            "{target} {step} {hit}"
        );
    }
}

#[test]
fn vindicator_approach() {
    let Some(path) = std::env::var_os("GLOWBERRY_VINDICATOR_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut vanilla = Vec::new();
    for (i, row) in trace.lines().enumerate() {
        let fields = row.split_whitespace().collect::<Vec<_>>();
        let ["guard", seed, target, step, hit, "0"] = fields[..] else {
            panic!("{row}");
        };
        assert_eq!(seed.parse::<usize>().unwrap(), i + 1);
        vanilla.push(
            [target, step, hit].map(|time| match time.parse::<u32>().unwrap() {
                0 => 240,
                tick => tick,
            }),
        );
    }
    assert_eq!(vanilla.len(), 2048);
    let ours = approaches(2048);
    for (i, name) in ["target", "step", "hit"].into_iter().enumerate() {
        let [got, want] = [&ours, &vanilla]
            .map(|rows| f64::from(rows.iter().map(|row| row[i]).sum::<u32>()) / rows.len() as f64);
        println!("{name}: {got:.2} against {want:.2}");
        assert!((got - want).abs() < 2., "{name}: {got} against {want}");
    }
}
