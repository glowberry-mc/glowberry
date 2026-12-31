use super::*;
use crate::entity::{ITEMS, SPLASH_POTIONS, mob::villager::Errand, projectile::Thrown};
use glowberry_block_updates::block::vanilla::ring_bell;

fn recording() -> Option<String> {
    std::env::var_os("GLOWBERRY_RAID_LIFE").map(|p| std::fs::read_to_string(p).unwrap())
}

fn plot(radius: i32) -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game) = village(radius);
    game.world.set_day_time(6000);
    game.world
        .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
    let packets = join_probe(&mut game, HERO);
    game.players[0].game_mode = GameMode::Creative;
    (dir, game, packets)
}

fn ring(game: &mut Game) {
    let mut level = blocks!(game);
    ring_bell(&mut level, HOME, block::BELL);
    let effects = level.effects;
    game.apply_effects(effects);
    game.run_block_events();
}

fn sounds(packets: &mut OutboundReceiver, name: &str) -> usize {
    let id = SoundEventId::from_name(name).unwrap();
    let mut count = 0;
    while let Ok(body) = packets.try_recv() {
        let mut packet = Reader::new(&body);
        if packet.varint().unwrap() == clientbound::SOUND
            && packet.varint().unwrap() == i32::from(id.0) + 1
        {
            count += 1;
        }
    }
    count
}

#[test]
fn bells_follow_the_original_listeners() {
    let trace = recording();
    let (_dir, mut game, mut packets) = plot(4);
    game.world.set_block(HOME, block::BELL);
    for d in [-1, 0, 31, 32, 33, 34, 35, 36] {
        game.entities.remove_where(|_, _| true);
        let mut targets = vec![];
        if d >= 0 {
            let x = if d == 36 { 18.5 } else { 8.5 + f64::from(d) };
            targets.push(
                game.summon("minecraft:pillager", [x, -60., 8.5], Default::default())
                    .unwrap(),
            );
        }
        for z in [41.5, 55.5, 56.5, 57.5] {
            targets.push(
                game.summon("minecraft:witch", [8.5, -60., z], Default::default())
                    .unwrap(),
            );
        }
        targets.push(
            game.summon("minecraft:zombie", [6.5, -60., 8.5], Default::default())
                .unwrap(),
        );
        let mut chimes = vec![];
        let mut glows = vec![];
        for t in 1..=120 {
            if t == 1 || (d == 36 && t == 11) {
                ring(&mut game);
            }
            if t == 20 && d == 34 {
                game.entities.mob_mut(targets[0]).pos[0] = 18.5;
            }
            if t == 20 && d == 35 {
                game.summon("minecraft:pillager", [18.5, -60., 8.5], Default::default())
                    .unwrap();
            }
            for &s in &targets {
                let mob = game.entities.mob_mut(s);
                let _ = mob.effects.tick(mob.id);
            }
            game.tick_bells();
            if sounds(&mut packets, "minecraft:block.bell.resonate") != 0 {
                chimes.push(t);
            }
            for (i, &slot) in targets.iter().enumerate() {
                let mob = game.entities.mob(slot);
                if let Some(e) = mob
                    .effects
                    .iter()
                    .find(|e| e.id.name() == "minecraft:glowing")
                    && matches!(e.duration, 60 | 1)
                {
                    assert!(e.visible() && !e.ambient());
                    glows.push(format!(
                        "glow {d} {t} {i} {} {} false true true",
                        mob.type_id.name().trim_start_matches("minecraft:"),
                        e.duration
                    ));
                }
            }
        }
        if d == 31 {
            assert_eq!(chimes, [5]);
            assert_eq!(glows.len(), 6);
            assert!(glows[0].starts_with("glow 31 45 0 pillager 60 "));
        }
        assert!(game.world.raids.bells.is_empty());
        if let Some(trace) = &trace {
            let expected: Vec<i32> = trace
                .lines()
                .filter(|r| r.starts_with(&format!("bell {d} ")) && r.contains("bell.resonate"))
                .map(|r| r.split_whitespace().nth(2).unwrap().parse().unwrap())
                .collect();
            assert_eq!(chimes, expected, "trigger at {d}");
            assert_eq!(
                glows,
                trace
                    .lines()
                    .filter(|r| r.starts_with(&format!("glow {d} ")))
                    .collect::<Vec<_>>()
            );
        }
    }
}

const DONOR: [f64; 3] = [8.5, -60., 8.5];

/// Pin the villager as in the probe, including while it tries to approach.
fn donor_tick(game: &mut Game, slot: Slot) {
    let mob = game.entities.mob_mut(slot);
    mob.pos = DONOR;
    mob.vel = [0.; 3];
    game.tick_mob(slot, 0);
}

fn hero_plot() -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = plot(2);
    game.entities.remove_where(|_, _| true);
    game.world.set_block(HOME, block::AIR);
    game.add_effect(
        Living::Player(0),
        Effect::omen("minecraft:hero_of_the_village", 1000000, 1),
    );
    game.tick_entities();
    (dir, game, packets)
}

#[test]
fn a_gift_and_a_golem_have_independent_clocks() {
    let (_dir, mut game, _packets) = hero_plot();
    let v = game
        .summon("minecraft:villager", DONOR, Default::default())
        .unwrap();
    for _ in 0..500 {
        donor_tick(&mut game, v);
    }
    assert_eq!(game.entities.mob(v).golem_memory(), 0);
    game.entities.mob_mut(v).remember_golem(600);
    let delivered = (1..=150)
        .find(|_| {
            donor_tick(&mut game, v);
            game.entities.len() > 1
        })
        .expect("golem memory must not postpone the gift");
    assert!((122..=141).contains(&delivered));
    assert_eq!(game.entities.mob(v).golem_memory(), 600 - delivered);
    assert_eq!(
        game.entities.item(game.entities.at(1)).stack.item().name(),
        "minecraft:wheat_seeds"
    );
    let (_, _, infected) = game.convert_mob(v, "minecraft:zombie_villager", false);
    let (_, _, cured) = game.convert_mob(infected, "minecraft:villager", true);
    let mob = game.entities.mob(cured);
    assert_eq!(mob.golem_memory(), 0);
    assert_eq!(mob.villager().unwrap().brain.gift_delay, 0);
}

#[test]
fn losing_the_last_hero_interrupts_an_approach() {
    let (_dir, mut game, _packets) = hero_plot();
    let v = game
        .summon("minecraft:villager", DONOR, Default::default())
        .unwrap();
    let brain = &mut game.entities.mob_mut(v).villager_mut().unwrap().brain;
    brain.gift_delay = 1;
    for _ in 0..20 {
        donor_tick(&mut game, v);
    }
    game.players[0].game_mode = GameMode::Spectator;
    game.tick_entities();
    assert!(!game.world.raids.has_hero);
    game.players[0].game_mode = GameMode::Creative;
    game.tick_entities();
    donor_tick(&mut game, v);
    assert_eq!(
        game.entities.len(),
        1,
        "the returning Hero needs a fresh approach"
    );
    game.players.clear();
    game.tick_entities();
    assert_eq!(
        game.entities.mob(v).villager().unwrap().brain.gift_approach,
        0
    );
}

#[test]
fn heroes_must_be_visible_and_present() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, _packets) = hero_plot();
    for row in trace.lines().filter(|s| s.starts_with("sight ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        game.entities.remove_where(|_, _| true);
        game.players[0].position[0] = DONOR[0] + f[2].parse::<f64>().unwrap();
        game.set_sneaking(0, f[1] == "sneak");
        if f[1] == "invisible" {
            game.add_effect(
                Living::Player(0),
                Effect::new(
                    EffectId::named("minecraft:invisibility").unwrap(),
                    1000,
                    0,
                    true,
                ),
            );
        }
        let v = game
            .summon("minecraft:villager", DONOR, Default::default())
            .unwrap();
        for _ in 0..700 {
            donor_tick(&mut game, v);
        }
        let noticed = game.entities.mob(v).villager().unwrap().brain.gift_delay > 0;
        assert_eq!(noticed, f[3] == "true", "{row}");
        assert_eq!(game.entities.len() > 1, f[4] == "true", "{row}");
    }
}

#[test]
fn gaining_hero_and_reloading_start_a_fresh_wait() {
    use crate::entity::saved::StoredEntity;
    let Some(trace) = recording() else { return };
    for (scene, before) in [("late", 900), ("reloaded", 500)] {
        let (_dir, mut game, _packets) = hero_plot();
        if scene == "late" {
            game.clear_effects(Living::Player(0), None);
            game.tick_entities();
        }
        let v = game
            .summon("minecraft:villager", DONOR, Default::default())
            .unwrap();
        for _ in 0..before {
            donor_tick(&mut game, v);
        }
        if scene == "reloaded" {
            let mob = game.entities.mob_mut(v);
            mob.remember_golem(73);
            let nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
            let StoredEntity::Mob(mut copy) = StoredEntity::read_counting(
                nbt,
                game.world.mob_registry(),
                &mut Default::default(),
            )
            .unwrap() else {
                panic!()
            };
            assert_eq!(copy.golem_memory(), 73);
            copy.id = mob.id;
            *mob = copy;
        } else {
            assert!(!game.world.raids.has_hero);
            game.add_effect(
                Living::Player(0),
                Effect::omen("minecraft:hero_of_the_village", 1200, 0),
            );
        }
        game.tick_entities();
        let t = (2..=700)
            .find(|_| {
                donor_tick(&mut game, v);
                game.entities.len() > 1
            })
            .unwrap();
        let row = trace.lines().find(|s| s.starts_with(scene)).unwrap();
        let expected = row
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<i32>()
            .unwrap();
        assert!(
            (622..=641).contains(&t) && (622..=641).contains(&expected),
            "{scene}: {t} {expected}"
        );
        assert!(row.ends_with(game.entities.item(game.entities.at(1)).stack.item().name()));
    }
}

#[test]
fn gifts_match_profession_range_and_delay() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, _packets) = hero_plot();
    let mut first = vec![];
    let mut waits = vec![];
    let mut seen = std::collections::HashSet::new();
    for row in trace.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        if !matches!(f[0], "gift" | "miss") || !seen.insert((f[1], f[2])) {
            continue;
        }
        game.entities.remove_where(|_, _| true);
        let distance = f[2].parse::<f64>().unwrap();
        game.players[0].position = [8.5 + distance, -60., 8.5];
        let slot = game
            .summon("minecraft:villager", [8.5, -60., 8.5], Default::default())
            .unwrap();
        let mob = game.entities.mob_mut(slot);
        if f[1] == "baby" {
            mob.age = -24000;
        } else {
            let v = mob.villager_mut().unwrap();
            v.set_profession(&format!("minecraft:{}", f[1]));
            v.xp = 10;
        }
        let repeated = f[1] == "none" && distance == 2.;
        let mut previous = 0;
        let mut approached = false;
        for t in 1..=if repeated { 180000 } else { 1300 } {
            let before = game.entities.len();
            donor_tick(&mut game, slot);
            approached |= game
                .entities
                .mob(slot)
                .villager()
                .unwrap()
                .brain
                .gift_approach
                > 0;
            if game.entities.len() == before {
                continue;
            }
            let item = game.entities.at(before);
            assert_eq!(item.pool(), ITEMS);
            let gift = game.entities.item(item);
            assert_eq!(f[0], "gift", "{row}");
            assert_eq!(gift.stack.item().name(), f[5], "{row}");
            assert_eq!(gift.vel, [0.3, 0., 0.]);
            if previous == 0 {
                first.push((t, f[3].parse::<i32>().unwrap()));
                assert!((622..=641).contains(&t));
            } else {
                waits.push(t - previous);
            }
            previous = t;
            if !repeated {
                break;
            }
        }
        assert_eq!(previous > 0, f[0] == "gift", "{row}");
        if f[0] == "miss" {
            assert!(
                trace.contains(&format!("near {} {approached}", f[2])),
                "{row}"
            );
        }
    }
    assert_eq!(first.len(), 17);
    let delta = first.iter().map(|(a, b)| a - b).sum::<i32>().abs();
    assert!(delta < 7 * first.len() as i32, "{first:?}");
    let vanilla: Vec<i32> = trace
        .lines()
        .filter_map(|r| r.strip_prefix("gift none 2 "))
        .map(|r| r.split_whitespace().next().unwrap().parse().unwrap())
        .collect();
    let gaps: Vec<_> = vanilla.windows(2).map(|w| w[1] - w[0]).collect();
    let mean = |values: &[i32]| values.iter().sum::<i32>() / values.len() as i32;
    assert!(
        (mean(&waits) - mean(&gaps)).abs() < 1200,
        "{waits:?} {gaps:?}"
    );
}

fn volunteer(game: &mut Game, name: &str) -> Slot {
    let slot = game
        .summon(name, [11.5, -60., 8.5], Default::default())
        .unwrap();
    illager::join_raid(game.entities.mob_mut(slot), 2, 1);
    slot
}

#[test]
fn a_witch_heals_a_critical_ally_and_leaves_a_hidden_one() {
    let (_dir, mut game, _packets) = plot(2);
    game.entities.remove_where(|_, _| true);
    game.world.raids.list.push(Raid::new(2, HOME, 5));
    let witch = volunteer(&mut game, "minecraft:witch");
    let ally = game
        .summon("minecraft:ravager", [15.5, -60., 8.5], Default::default())
        .unwrap();
    game.entities.mob_mut(ally).health = 4.;
    let id = game.entities.mob(ally).id;
    for _ in 0..100 {
        game.tick_mob(witch, 0);
        if game.entities.len() > 2 {
            break;
        }
    }
    let shot = game.entities.at(2);
    assert_eq!(shot.pool(), SPLASH_POTIONS);
    let item = game.entities.fireball(shot).stack(Thrown::Splash);
    assert_eq!(crate::potion::name(&item), Some("minecraft:healing"));
    let trace = recording();
    for phase in 0..=1 {
        for _ in 0..100 {
            game.tick_mob(witch, 0);
            if game.entities.mob(witch).goal_target == id {
                break;
            }
        }
        let mob = game.entities.mob(witch);
        assert_eq!(mob.goal_target, id);
        if (mob.ticks + mob.id as u32) % 2 != phase {
            game.tick_mob(witch, 0);
        }
        for y in -60..=-57 {
            game.world.set_block(BlockPos::new(13, y, 8), block::STONE);
        }
        let mut held = 0;
        for t in 1..=200 {
            let mob = game.entities.mob_mut(witch);
            mob.pos = [11.5, -60., 8.5];
            mob.vel = [0.; 3];
            game.tick_mob(witch, 0);
            if game.entities.mob(witch).goal_target == id {
                held = t;
            }
        }
        assert_eq!(game.entities.len(), 3);
        assert!((60..=61).contains(&held));
        if let Some(trace) = &trace {
            assert!(
                trace.contains(&format!("behind {phase} {held}")),
                "phase {phase} held {held}"
            );
        }
        for y in -60..=-57 {
            game.world.set_block(BlockPos::new(13, y, 8), block::AIR);
        }
    }
}

#[test]
fn a_witch_can_help_an_outsider_but_not_another_witch() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, _packets) = plot(2);
    game.world.raids.list.push(Raid::new(2, HOME, 5));
    for kind in ["witch", "pillager"] {
        let prefix = format!("outsider {kind} ");
        let mut observations = 0;
        let mut actual = 0;
        let mut expected = 0;
        for row in trace.lines().filter_map(|s| s.strip_prefix(&prefix)) {
            game.entities.remove_where(|_, _| true);
            game.rng = Rng::seeded(10007 * observations);
            let witch = volunteer(&mut game, "minecraft:witch");
            let other = game
                .summon(
                    &format!("minecraft:{kind}"),
                    [15.5, -60., 8.5],
                    Default::default(),
                )
                .unwrap();
            let id = game.entities.mob(other).id;
            let mut targeted = 0;
            for _ in 0..300 {
                game.entities.mob_mut(witch).pos = [11.5, -60., 8.5];
                game.tick_mob(witch, 0);
                targeted += i32::from(game.entities.mob(witch).goal_target == id);
            }
            let recorded = row.parse::<i32>().unwrap();
            assert_eq!(targeted > 0, recorded > 0, "{kind} {row}");
            observations += 1;
            actual += targeted;
            expected += recorded;
        }
        assert_eq!(observations, 12);
        assert!(
            (actual - expected).abs() <= 61 * observations as i32,
            "{kind} {actual} {expected}"
        );
    }
}

#[test]
fn witches_support_nearby_raiders() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, _packets) = plot(2);
    game.entities.remove_where(|_, _| true);
    let witch = game
        .summon("minecraft:witch", [11.5, -60., 8.5], Default::default())
        .unwrap();
    let ally = game
        .summon("minecraft:ravager", [15.5, -60., 8.5], Default::default())
        .unwrap();
    game.world.raids.list.push(Raid::new(2, HOME, 5));
    illager::join_raid(game.entities.mob_mut(witch), 2, 1);
    for d in [20, 17, 16, 15, 11, 10, 9, 4] {
        game.entities.mob_mut(ally).pos[0] = 11.5 + f64::from(d);
        let mut shots = 0;
        for t in 0..600 {
            let hp = [100, 5, 4, 3][t / 150];
            game.entities.mob_mut(ally).health = hp as f32;
            let mob = game.entities.mob_mut(witch);
            mob.pos = [11.5, -60., 8.5];
            mob.vel = [0.; 3];
            let n = game.entities.len();
            game.tick_mob(witch, 0);
            if game.entities.len() == n {
                continue;
            }
            let s = game.entities.at(n);
            assert_eq!(s.pool(), SPLASH_POTIONS);
            let stack = game.entities.fireball(s).stack(Thrown::Splash);
            let potion = crate::potion::name(&stack).unwrap();
            assert!(
                trace
                    .lines()
                    .any(|r| r.starts_with(&format!("aid {hp} ")) && r.contains(potion)),
                "{hp} {potion}"
            );
            shots += 1;
        }
        let expected: i32 = trace
            .lines()
            .find(|r| r.starts_with(&format!("medic {d} ")))
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(shots == 0, expected == 0, "distance {d}");
        assert!(
            (shots - expected).abs() <= 1,
            "distance {d}: {shots} vs {expected}"
        );
    }
}

#[test]
fn villagers_hear_a_bell_and_resume_their_day() {
    let (_dir, mut game, _packets) = plot(3);
    game.entities.remove_where(|_, _| true);
    game.world.set_block(HOME, block::BELL);
    let bed = BlockPos::new(-10, -60, 8);
    game.world.set_block(
        bed,
        block::RED_BED
            .with(property::PART, property::Part::Head)
            .unwrap(),
    );
    let villagers = [12., 31., 32., 33.].map(|d| {
        game.summon(
            "minecraft:villager",
            [8.5 - d, -60., 8.5],
            Default::default(),
        )
        .unwrap()
    });
    ring(&mut game);
    let heard = villagers.map(|s| {
        matches!(
            game.entities.mob(s).villager().unwrap().brain.errand,
            Errand::Alarm { .. }
        )
    });
    assert_eq!(heard, [true, true, false, false]);
    let v = villagers[0];
    for t in 1..=300 {
        game.tick_mob(v, 0);
        let mob = game.entities.mob(v);
        if t == 15 {
            assert_eq!(mob.path_target(), Some(bed));
            assert!(mob.pos[0] < -4.);
        }
    }
    assert!(game.entities.mob(v).pos[0] < -6.);
    assert!(matches!(
        game.entities.mob(v).villager().unwrap().brain.errand,
        Errand::None
    ));
    if let Some(trace) = recording() {
        assert!(trace.contains("hide -1 1 1100 Optional[hide]"));
        assert!(trace.contains("hide -1 301 0000 Optional[idle]"));
        assert!(
            trace
                .lines()
                .any(|s| s.starts_with("hide -1 15 ") && s.contains("speed=0.625"))
        );
    }
}

#[test]
fn a_broken_or_foreign_bed_is_no_longer_a_hiding_place() {
    let (_dir, mut game, _packets) = plot(2);
    game.entities.remove_where(|_, _| true);
    let v = game
        .summon("minecraft:villager", [5.5, -60., 8.5], Default::default())
        .unwrap();
    game.world.set_block(HOME, block::BELL);
    let bed = BlockPos::new(-5, -60, 8);
    let backup = BlockPos::new(-8, -60, 8);
    for at in [bed, backup] {
        game.world.set_block(
            at,
            block::RED_BED
                .with(property::PART, property::Part::Head)
                .unwrap(),
        );
    }
    ring(&mut game);
    game.tick_mob(v, 0);
    game.world.set_block(bed, block::AIR);
    game.tick_mob(v, 0);
    let Errand::Alarm {
        bed: Some(place), ..
    } = &mut game
        .entities
        .mob_mut(v)
        .villager_mut()
        .unwrap()
        .brain
        .errand
    else {
        panic!()
    };
    assert_eq!(place.pos, backup);
    place.dimension = 1;
    game.tick_mob(v, 0);
    assert!(matches!(
        game.entities.mob(v).villager().unwrap().brain.errand,
        Errand::Alarm {
            bed: Some(Place { dimension: 0, .. }),
            ..
        }
    ));
}

#[test]
fn villagers_without_shelter_follow_the_recorded_walks() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, _packets) = plot(4);
    for (scene, trials, tolerance) in [("warn", 24, 6.), ("raid", 192, 2.), ("alarm", 24, 0.01)] {
        let prefix = format!("wander {scene} ");
        let mut total = 0.;
        let mut observed = 0.;
        let mut n = 0;
        for row in trace.lines().filter_map(|s| s.strip_prefix(&prefix)) {
            game.entities.remove_where(|_, _| true);
            game.world.raids.list.clear();
            game.rng = Rng::seeded(2137 * n + 1);
            let v = game
                .summon("minecraft:villager", [12.5, -60., 8.5], Default::default())
                .unwrap();
            game.world.set_block(HOME, block::AIR);
            if scene == "alarm" {
                game.world.set_block(HOME, block::BELL);
                ring(&mut game);
            } else {
                let mut raid = Raid::new(2, HOME, 5);
                raid.wave = if scene == "raid" { 1 } else { 0 };
                game.world.raids.list.push(raid);
            }
            let mut far = 0_f64;
            for _ in 0..200 {
                game.tick_mob(v, 0);
                let [x, _, z] = game.entities.mob(v).pos;
                far = far.max((x - 12.5).hypot(z - 8.5));
            }
            observed += far;
            total += row
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<f64>()
                .unwrap();
            n += 1;
        }
        assert_eq!(n, trials);
        assert!(
            (observed - total).abs() < tolerance * n as f64,
            "{scene}: {observed} vs {total}"
        );
    }
}

#[test]
fn a_bedless_villager_can_finish_its_stroll_after_the_bell() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, _packets) = plot(3);
    game.world.set_block(HOME, block::BELL);
    let mut count = 0;
    let mut distance = 0.;
    for trial in 1..=48 {
        game.entities.remove_where(|_, _| true);
        game.rng = Rng::seeded(2137 * trial);
        let x = if trial <= 24 { 12.5 } else { 28.5 };
        let v = game
            .summon("minecraft:villager", [x, -60., 8.5], Default::default())
            .unwrap();
        for _ in 0..150 {
            game.tick_mob(v, 0);
            if game.entities.mob(v).has_path() {
                break;
            }
        }
        let mob = game.entities.mob(v);
        if !mob.has_path() {
            continue;
        }
        let start = mob.pos;
        ring(&mut game);
        let mut far = 0_f64;
        for _ in 0..300 {
            game.tick_mob(v, 0);
            far = far
                .max(crate::game::mobs::distance_squared(start, game.entities.mob(v).pos).sqrt());
        }
        count += 1;
        distance += far;
    }
    let walks: Vec<_> = trace
        .lines()
        .filter(|s| s.starts_with("walk ") && s.contains(" true "))
        .map(|s| s.split_whitespace().last().unwrap().parse::<f64>().unwrap())
        .collect();
    assert!(count >= 12 && !walks.is_empty());
    let ours = distance / f64::from(count);
    let expected = walks.iter().sum::<f64>() / walks.len() as f64;
    assert!((ours - expected).abs() < 3., "walk {ours} vs {expected}");
}

#[test]
fn villagers_warn_then_hide_until_the_raid_ends() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, mut packets) = plot(2);
    game.world.set_block(
        HOME,
        block::RED_BED
            .with(property::PART, property::Part::Head)
            .unwrap(),
    );
    let bell = BlockPos::new(8, -60, 10);
    game.world.set_block(bell, block::BELL);
    let mut observed = [0; 4];
    let mut expected = [0; 4];
    for trial in 0..32 {
        game.rng = Rng::seeded(3919 * trial + 1);
        game.entities.remove_where(|_, _| true);
        game.world.raids.list.push(Raid::new(2, HOME, 5));
        let v = game
            .summon("minecraft:villager", [8.5, -60., 11.5], Default::default())
            .unwrap();
        let person = game.entities.mob_mut(v).villager_mut().unwrap();
        person.memories.home = Some(Place {
            dimension: 0,
            pos: HOME,
        });
        person.memories.meeting_point = Some(Place {
            dimension: 0,
            pos: bell,
        });
        let mut times = [300, 200, 250];
        for t in 1..=750 {
            if t <= 300 {
                game.entities.mob_mut(v).pos = [8.5, -60., 11.5];
            }
            if t == 301 {
                game.world.raids.list[0].wave = 1;
                game.entities.mob_mut(v).pos = [14.5, -60., 8.5];
            }
            if t == 501 {
                game.world.raids.list.clear();
            }
            game.tick_mob(v, 0);
            match game.entities.mob(v).villager().unwrap().brain.errand {
                Errand::Warn if t <= 300 => times[0] = times[0].min(t),
                Errand::Shelter { bed } if t <= 500 => {
                    assert_eq!(bed.map(|p| p.pos), Some(HOME));
                    if t == 500 {
                        assert!(block_distance(block_at(game.entities.mob(v).pos), HOME) <= 2);
                    }
                    times[1] = times[1].min(t - 300);
                }
                Errand::None if t > 500 => times[2] = times[2].min(t - 500),
                _ => {}
            }
            game.run_block_events();
            if t <= 300 {
                observed[3] += sounds(&mut packets, "minecraft:block.bell.use") as i32;
            }
        }
        let mut recorded = [300, 200, 250];
        let prefix = format!("shelter {trial} ");
        for line in trace.lines().filter_map(|r| r.strip_prefix(&prefix)) {
            let (tick, state) = line.split_once(' ').unwrap();
            let t: i32 = tick.parse().unwrap();
            if state.starts_with("Optional[pre_raid]") {
                recorded[0] = recorded[0].min(t);
            }
            if state.starts_with("Optional[raid]") && t >= 300 {
                recorded[1] = recorded[1].min(t - 300);
            }
            if state.starts_with("Optional[idle]") && t > 500 {
                recorded[2] = recorded[2].min(t - 500);
            }
        }
        for i in 0..3 {
            observed[i] += times[i];
            expected[i] += recorded[i];
        }
    }
    // Half the reference plots have no bell.
    expected[3] = 2 * trace
        .lines()
        .filter(|s| s.starts_with("alarm ") && s.contains("bell.use"))
        .count() as i32;
    for (i, allowed) in [18, 18, 55, 6].into_iter().enumerate() {
        assert!(
            (observed[i] - expected[i]).abs() < 32 * allowed,
            "{observed:?} {expected:?}"
        );
    }
}

#[test]
fn a_villager_answers_for_the_bell_it_rings() {
    let (_dir, mut game, _packets) = plot(2);
    let bell = BlockPos::new(8, -60, 10);
    game.world.set_block(bell, block::BELL);
    game.world
        .set_block(BlockPos::new(8, -60, 6), block::SCULK_SENSOR);
    game.world.raids.list.push(Raid::new(2, HOME, 5));
    let v = game
        .summon("minecraft:villager", [8.5, -60., 11.5], Default::default())
        .unwrap();
    let mob = game.entities.mob_mut(v);
    mob.villager_mut().unwrap().memories.meeting_point = Some(Place {
        dimension: 0,
        pos: bell,
    });
    let uuid = mob.uuid.as_u128();
    game.world.trace = Some(Vec::new());
    for _ in 0..2_000 {
        game.entities.mob_mut(v).pos = [8.5, -60., 11.5];
        game.tick_mob(v, 0);
    }
    let rings: Vec<_> = game
        .world
        .trace
        .take()
        .unwrap()
        .into_iter()
        .filter_map(|traced| match traced {
            crate::world::Traced::Sent(event, _, cause, _)
                if event == glowberry_data::game_event::BLOCK_CHANGE =>
            {
                Some(cause.entity)
            }
            _ => None,
        })
        .collect();
    assert!(!rings.is_empty() && rings.iter().all(|&by| by == uuid));
}

#[test]
fn celebrations_release_combat_poses_and_end_with_the_raid() {
    let (_dir, mut game, mut packets) = plot(2);
    game.entities.remove_where(|_, _| true);
    let mut raid = Raid::new(2, HOME, 5);
    raid.status = Status::Loss;
    game.world.raids.list.push(raid);
    let axe = volunteer(&mut game, "minecraft:vindicator");
    game.entities.mob_mut(axe).set_aggressive(true);
    for _ in 0..2 {
        game.tick_mob(axe, 0);
    }
    assert!(!game.entities.mob(axe).flags.aggressive());
    assert!(illager::celebrating(game.entities.mob(axe)));
    let mage = volunteer(&mut game, "minecraft:evoker");
    game.entities.mob_mut(mage).state = [12, 1, 0, 0, 0];
    game.tick_mob(mage, 0);
    assert!(!illager::celebrating(game.entities.mob(mage)));
    for _ in 0..14 {
        game.tick_mob(mage, 0);
    }
    assert!(illager::celebrating(game.entities.mob(mage)));
    assert_eq!(game.entities.mob(mage).state[1], 0);
    game.entities.remove_where(|_, _| true);
    let witch = volunteer(&mut game, "minecraft:witch");
    game.entities.mob_mut(witch).health = 4.;
    let mut drank = false;
    for _ in 0..600 {
        game.tick_mob(witch, 0);
        let mob = game.entities.mob(witch);
        drank |= !mob.equipment("mainhand").is_empty();
        // A walk may still be in progress when the potion runs out.
        if mob.health > 4. && illager::celebrating(mob) && mob.equipment("mainhand").is_empty() {
            break;
        }
    }
    let mob = game.entities.mob(witch);
    assert!(drank && mob.health > 4. && mob.equipment("mainhand").is_empty());
    assert!(illager::celebrating(mob));
    game.world.raids.list.clear();
    game.tick_mob(witch, 0);
    assert!(!illager::celebrating(game.entities.mob(witch)));
    assert!(sounds(&mut packets, "minecraft:entity.witch.drink") > 0);
    if let Some(trace) = recording() {
        assert!(trace.contains("pose vindicator 0 false true"));
        assert!(trace.contains("pose vindicator 2 true false"));
        assert!(trace.contains("pose evoker 0 false false 0 minecraft:air 17=1"));
        assert!(
            trace
                .lines()
                .any(|s| s.starts_with("pose evoker ") && s.ends_with("air 16=true"))
        );
        assert!(trace.contains("pose witch 0 false false 1 minecraft:potion"));
        assert!(
            trace
                .lines()
                .any(|s| s.starts_with("pose witch ") && s.contains("minecraft:air"))
        );
    }
}

#[test]
fn raiders_celebrate_a_loss_until_the_bar_goes() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, mut packets) = plot(2);
    game.world.set_block(HOME, block::AIR);
    const SAMPLES: i32 = 4;
    let mut seed = 42;
    let mut jumps = [0, 0];
    let mut celebrations = 0;
    for kind in ["pillager", "vindicator", "evoker", "ravager", "witch"] {
        let name = format!("minecraft:entity.{kind}.celebrate");
        let prefix = format!("loss {kind} ");
        let mut actual = [0, 0];
        let mut expected = [0, 0];
        let mut trials = 0;
        let mut aid = [0, 0];
        for row in trace.lines().filter_map(|r| r.strip_prefix(&prefix)) {
            let counts: Vec<i32> = row.split_whitespace().map(|v| v.parse().unwrap()).collect();
            expected[0] += counts[2] * SAMPLES;
            expected[1] += counts[3] * SAMPLES;
            trials += SAMPLES;
        }
        assert_eq!(trials, 40 * SAMPLES);
        for _ in 0..trials {
            game.rng = Rng::seeded(seed);
            seed += 1009;
            game.entities.remove_where(|_, _| true);
            let mut raid = Raid::new(2, HOME, 5);
            raid.status = Status::Loss;
            game.world.raids.list = vec![raid];
            let slot = game
                .summon(
                    &format!("minecraft:{kind}"),
                    [6.5, -60., 8.5],
                    Default::default(),
                )
                .unwrap();
            illager::join_raid(game.entities.mob_mut(slot), 2, 1);
            let witch = kind == "witch";
            if witch {
                game.summon("minecraft:ravager", [10.5, -60., 8.5], Default::default())
                    .unwrap();
            }
            for t in 1..=602 {
                if t == 601 {
                    game.world.raids.list.clear();
                }
                let before = game.entities.len();
                game.tick_mob(slot, 0);
                let mob = game.entities.mob(slot);
                if witch {
                    aid[0] += i32::from(mob.goal_target != 0);
                    aid[1] += (game.entities.len() - before) as i32;
                    if mob.goal_target != 0 {
                        assert!(!illager::celebrating(mob));
                    }
                }
                if !witch && (2..=600).contains(&t) {
                    assert!(illager::celebrating(mob), "{kind} {t}");
                }
                if t == 602 {
                    assert!(!illager::celebrating(mob));
                }
                actual[0] += i32::from(illager::celebrating(mob) && mob.vel[1] > 0.3);
                actual[1] += sounds(&mut packets, &name) as i32;
            }
        }
        if kind == "witch" {
            let mut expected_aid = [0, 0];
            for row in trace.lines().filter_map(|s| s.strip_prefix("lost-aid ")) {
                for (sum, value) in expected_aid.iter_mut().zip(row.split_whitespace().skip(1)) {
                    *sum += value.parse::<i32>().unwrap() * SAMPLES;
                }
            }
            assert!(
                (aid[0] - expected_aid[0]).abs() < 75 * trials,
                "{aid:?} {expected_aid:?}"
            );
            assert!(
                (aid[1] - expected_aid[1]).abs() < trials,
                "{aid:?} {expected_aid:?}"
            );
            assert!(actual[1] > 0);
        } else {
            jumps[0] += actual[0];
            jumps[1] += expected[0];
            celebrations += trials;
        }
        assert!(trace.contains(&format!("flag {kind} 16 true")));
        for i in 0..2 {
            assert!(
                (actual[i] - expected[i]).abs() < 2 * trials,
                "{kind} {actual:?} {expected:?}"
            );
        }
    }
    // Pool the four uninterrupted celebrations. Witches spend part of a
    // loss helping other raiders and have fewer chances to jump.
    assert!(
        (jumps[0] - jumps[1]).abs() * 4 < 3 * celebrations,
        "{jumps:?} jumps over {celebrations} celebrations"
    );
}

#[test]
fn a_celebrating_witch_finishes_its_walk_before_helping_again() {
    let (_dir, mut game, _packets) = plot(2);
    game.world.set_block(HOME, block::AIR);
    game.entities.remove_where(|_, _| true);
    game.rng = Rng::seeded(42);
    let mut raid = Raid::new(2, HOME, 5);
    raid.status = Status::Loss;
    game.world.raids.list.push(raid);
    let witch = game
        .summon("minecraft:witch", [6.5, -60., 8.5], Default::default())
        .unwrap();
    illager::join_raid(game.entities.mob_mut(witch), 2, 1);
    game.summon("minecraft:ravager", [10.5, -60., 8.5], Default::default())
        .unwrap();

    let mut celebrated = false;
    let mut walked = false;
    for _ in 0..600 {
        let before = game.entities.len();
        game.tick_mob(witch, 0);
        let mob = game.entities.mob(witch);
        celebrated |= illager::celebrating(mob);
        if celebrated && mob.strolling() && mob.goal_target != 0 {
            assert!(!illager::celebrating(mob));
            assert_eq!(game.entities.len(), before);
            walked = true;
        } else if walked && game.entities.len() > before {
            return;
        }
    }
    panic!("the witch never finished a walk and threw a potion");
}
