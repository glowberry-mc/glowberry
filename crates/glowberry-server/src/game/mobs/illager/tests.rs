use super::*;
use crate::{
    entity::{FANGS, SPLASH_POTIONS, mob::test_type},
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
};
use glowberry_anvil::Difficulty;
use glowberry_data::block;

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
        game.ravager_busy(beast);
        let state = game.entities.mob(beast).state;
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
    let witch = game.summon(storm::WITCH, pos, Compound::new()).unwrap();
    game.players[0].position[0] = 9.5;
    for t in 1..=61 {
        let before = game.entities.len();
        game.witch_goal(witch, victim);
        if game.entities.len() > before {
            let s = game.entities.at(before);
            assert_eq!(s.pool(), SPLASH_POTIONS);
            let stack = game.entities.fireball(s).stack(projectile::Thrown::Splash);
            let name = crate::potion::name(&stack).unwrap();
            assert!(
                trace
                    .lines()
                    .any(|l| l.starts_with(&format!("shot minecraft:witch {t} "))
                        && l.contains(name))
            );
        }
    }
    assert_eq!(
        game.entities
            .all_slots()
            .filter(|s| s.pool() == SPLASH_POTIONS)
            .count(),
        1
    );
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
