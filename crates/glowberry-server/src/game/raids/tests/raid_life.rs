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

#[test]
fn gifts_match_profession_range_and_delay() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, _packets) = plot(2);
    game.add_effect(
        Living::Player(0),
        Effect::omen("minecraft:hero_of_the_village", 1000000, 1),
    );
    game.tick_entities();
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
            let target = game.villager_goal(slot);
            approached |= target.is_some_and(|target| target.feet == game.players[0].position);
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
    for _ in 1..=300 {
        let target = game.villager_goal(v).unwrap();
        assert_eq!(block_at(target.feet), bed);
        assert!(matches!(
            target.pursuit,
            Some(Pursuit::Visit { speed: 0.625, .. })
        ));
    }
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
            if t == 301 {
                game.world.raids.list[0].wave = 1;
                game.entities.mob_mut(v).pos = [14.5, -60., 8.5];
            }
            if t == 501 {
                game.world.raids.list.clear();
            }
            let target = game.villager_goal(v);
            match game.entities.mob(v).villager().unwrap().brain.errand {
                Errand::Warn if t <= 300 => times[0] = times[0].min(t),
                Errand::Shelter { bed } if t <= 500 => {
                    assert_eq!(bed, Some(HOME));
                    assert!(matches!(
                        target.unwrap().pursuit,
                        Some(Pursuit::Visit { speed: 0.7, .. })
                    ));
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
fn raiders_celebrate_a_loss_until_the_bar_goes() {
    let Some(trace) = recording() else { return };
    let (_dir, mut game, mut packets) = plot(2);
    game.world.set_block(HOME, block::AIR);
    for kind in ["pillager", "vindicator", "evoker", "ravager"] {
        let name = format!("minecraft:entity.{kind}.celebrate");
        let prefix = format!("loss {kind} ");
        let mut actual = [0, 0];
        let mut expected = [0, 0];
        let mut trials = 0;
        for row in trace.lines().filter_map(|r| r.strip_prefix(&prefix)) {
            let counts: Vec<i32> = row.split_whitespace().map(|v| v.parse().unwrap()).collect();
            game.rng = Rng::seeded(1009 * trials + 42);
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
            for t in 1..=602 {
                if t == 601 {
                    game.world.raids.list.clear();
                }
                game.tick_mob(slot, 0);
                let mob = game.entities.mob(slot);
                if (2..=600).contains(&t) {
                    assert!(illager::celebrating(mob), "{kind} {t}");
                }
                if t == 602 {
                    assert!(!illager::celebrating(mob));
                }
                actual[0] += i32::from(mob.vel[1] > 0.3);
                actual[1] += sounds(&mut packets, &name) as i32;
            }
            expected[0] += counts[2];
            expected[1] += counts[3];
            trials += 1;
        }
        assert_eq!(trials, 40);
        assert!(trace.contains(&format!("flag {kind} 16 true")));
        for i in 0..2 {
            assert!(
                (actual[i] - expected[i]).abs() < 3 * trials as i32,
                "{kind} {actual:?} {expected:?}"
            );
        }
    }
}
