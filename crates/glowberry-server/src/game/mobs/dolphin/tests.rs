use super::*;
use crate::{
    entity::saved::StoredEntity,
    game::{
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        mobs::{
            aquatic::tests::{Sample, recording},
            frog::tests::{flat, run, xyz},
        },
    },
    rng::Rng,
};
use std::collections::BTreeMap;

/// Thirteen blocks of water, a hundred or so across.
pub(in crate::game::mobs) fn sea() -> (TestWorld, Game) {
    pool(-48, 63)
}

fn pool(from: i32, to: i32) -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    let chunks = from.div_euclid(16)..=to.div_euclid(16);
    for x in chunks.clone() {
        for z in chunks.clone() {
            load(&mut game, ChunkPos { x, z });
        }
    }
    for x in from..=to {
        for z in from..=to {
            for y in 66..80 {
                let state = if y == 66 { block::STONE } else { block::WATER };
                game.world.set_block(BlockPos::new(x, y, z), state);
            }
            for y in 80..=84 {
                game.world.set_block(BlockPos::new(x, y, z), block::AIR);
            }
        }
    }
    game.rng = Rng::seeded(42);
    (dir, game)
}

fn dolphin(game: &mut Game, at: [f64; 3], nbt: Compound) -> Slot {
    game.entities.remove_where(|_, _| true);
    game.summon("minecraft:dolphin", at, nbt).unwrap()
}

pub(in crate::game::mobs) type Lines<'a> = BTreeMap<(&'a str, &'a str), Vec<Vec<&'a str>>>;

/// Lines grouped by their first `keys` columns after the kind.
pub(in crate::game::mobs) fn group<'a>(text: &'a str, kind: &str, keys: usize) -> Lines<'a> {
    let mut groups = Lines::new();
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        if f[0] == kind {
            let key = (f[1], if keys == 2 { f[2] } else { "" });
            groups.entry(key).or_default().push(f);
        }
    }
    groups
}

#[test]
fn dolphins_roam_and_rest_as_far_as_vanilla() {
    let Some(text) = recording("dolphins") else {
        return;
    };
    let (_dir, mut game) = sea();
    let mut swum = Sample::default();
    let mut climbed = Sample::default();
    let mut depth = Sample::default();
    for lines in group(&text, "idle", 1).values() {
        let slot = dolphin(&mut game, [8.5, 74., 8.5], Compound::new());
        let mut last = [[8.5, 74., 8.5]; 2];
        let mut totals = [[0.; 3]; 2];
        for f in lines.iter().filter(|f| f[2].ends_with('0')) {
            for _ in 0..10 {
                run(&mut game, slot);
            }
            let now = [game.entities.mob(slot).pos, xyz(f[3])];
            for i in 0..2 {
                totals[i][0] += flat(last[i], now[i]);
                totals[i][1] += (last[i][1] - now[i][1]).abs();
                totals[i][2] += now[i][1] / 60.;
            }
            last = now;
        }
        swum.record(totals[0][0], totals[1][0]);
        climbed.record(totals[0][1], totals[1][1]);
        depth.record(totals[0][2], totals[1][2]);
    }
    // Ours cover 10.0 blocks more, against 2,432 of vanilla's.
    assert_eq!(swum.n, 512);
    swum.compare("blocks swum", 9.5, 14.);
    climbed.compare("blocks up and down", 2., 12.);
    depth.compare("mean height", 0.3, 2.);
}

#[test]
fn short_of_breath_it_surfaces_as_fast_as_vanilla() {
    let Some(text) = recording("dolphins") else {
        return;
    };
    let (_dir, mut game) = sea();
    let mut surfaced = Sample::default();
    for ((air, _), lines) in group(&text, "breath", 2) {
        if air == "4800" {
            continue;
        }
        let nbt = Compound::new().with("Air", air.parse::<i16>().unwrap());
        let slot = dolphin(&mut game, [8.5, 68., 8.5], nbt);
        let full = |air: i16| air > 4000;
        let ours = (1..=200).find(|_| {
            run(&mut game, slot);
            full(game.entities.mob(slot).air)
        });
        let theirs = lines
            .iter()
            .find(|f| full(f[5].parse().unwrap()))
            .map_or(200., |f| f[3].parse::<f64>().unwrap() - 2.);
        surfaced.record(ours.map_or(200., f64::from), theirs);
    }
    surfaced.compare("ticks to fresh air", 5., 25.);
}

#[test]
fn a_stranded_dolphin_springs_up_on_each_landing() {
    let (_dir, mut game) = pool(0, 15);
    for x in 0..16 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 90, z), block::STONE);
        }
    }
    let slot = dolphin(&mut game, [8.5, 91., 8.5], Compound::new());
    // The dry deck plot starts at rest. Gravity takes one tick to act.
    for tick in 1..=15 {
        run(&mut game, slot);
        let mob = game.entities.mob(slot);
        match tick {
            1 => assert!(mob.vel[1] < 0.),
            2 | 14 => {
                assert_eq!(mob.pos[1], 91.);
                assert!((mob.vel[1] - 0.4216).abs() < 1e-5);
                assert!(!mob.on_ground);
            }
            _ => assert!(mob.pos[1] > 91., "tick {tick}"),
        }
    }
}

#[test]
fn it_dries_out_on_deck_but_not_in_the_rain() {
    let Some(text) = recording("dolphins") else {
        return;
    };
    let (_dir, mut game) = sea();
    for x in 0..=20 {
        for z in 0..=20 {
            game.world.set_block(BlockPos::new(x, 90, z), block::STONE);
        }
    }
    let mut checks = 0;
    for ((weather, seed), lines) in group(&text, "deck", 2) {
        if weather != "dry" {
            continue;
        }
        let moisture = if seed == "0" { 2400 } else { 30 };
        let nbt = Compound::new().with("Moistness", moisture);
        let slot = dolphin(&mut game, [10.5, 91., 10.5], nbt);
        for f in lines {
            run(&mut game, slot);
            let mob = game.entities.mob(slot);
            let left: i16 = f[6].parse().unwrap();
            assert_eq!(dolphin::moisture(mob), left, "{f:?}");
            assert_eq!(mob.health, f[8].parse::<f32>().unwrap(), "{f:?}");
            assert!(
                (mob.pos[1] - xyz(f[4])[1]).abs() < 1e-4,
                "{f:?} got {:?}",
                mob.pos
            );
            checks += 1;
        }
    }
    assert!(checks >= 300, "{checks}");
}

#[test]
fn shore_dolphins_join_swimmers_and_renew_grace_in_a_pod() {
    let Some(text) = super::super::aquatic::tests::shore() else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [8.5, 74., 17.5]);
    game.players[0].motion.start_swimming();
    let grace = EffectId::named("minecraft:dolphins_grace").unwrap();
    for count in ["1", "3"] {
        let mut gifts = Sample::default();
        let mut approach = Sample::default();
        for ((number, _), rows) in group(&text, "company", 2) {
            if number != count {
                continue;
            }
            let start = [8.5, 74., 8.5];
            let lead = dolphin(&mut game, start, Compound::new());
            game.entities.mob_mut(lead).yaw = 0.;
            let mut pod = vec![lead];
            if count == "3" {
                for x in [7.5, 9.5] {
                    pod.push(
                        game.summon("minecraft:dolphin", [x, 74., 10.5], Compound::new())
                            .unwrap(),
                    );
                }
            }
            let mut given = 0.;
            for t in 1..=400 {
                for &slot in &pod {
                    run(&mut game, slot);
                }
                if t == 10 {
                    let at = rows.iter().find(|r| r[3] == "10").unwrap();
                    approach.record(
                        flat(start, game.entities.mob(lead).pos),
                        flat(start, xyz(at[4])),
                    );
                }
                let effects = &mut game.players[0].effects;
                if let Some(effect) = effects.iter().find(|e| e.id == grace) {
                    assert_eq!(effect.duration, 100);
                    given += 1.;
                }
                effects.clear(None);
            }
            gifts.record(
                given,
                rows.iter().filter(|r| r[6].starts_with("100/")).count() as f64,
            );
        }
        approach.compare("first ten ticks towards a swimmer", 0.35, 0.5);
        gifts.compare("ticks granting grace", 2., 10.);
    }
}

#[test]
fn swimmers_get_grace_as_often_as_vanilla() {
    let Some(text) = recording("dolphin-company") else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [8.5, 90., 8.5]);
    let grace = EffectId::named("minecraft:dolphins_grace").unwrap();
    let mut gifts = Sample::default();
    let mut gap = Sample::default();
    for how in ["swim", "wade"] {
        for lines in group(&text, how, 1).values() {
            let slot = dolphin(&mut game, [8.5, 74., 8.5], Compound::new());
            game.players[0].motion = Default::default();
            if how == "swim" {
                game.players[0].motion.start_swimming();
            }
            let (mut ours, mut near) = (0., 0.);
            for t in 1..=400 {
                let turn = f64::from(t) * 0.03;
                let at = [14.5 + 6. * turn.sin(), 74., 8.5 + 6. * turn.cos()];
                game.players[0].position = at;
                run(&mut game, slot);
                let effects = &mut game.players[0].effects;
                ours += f64::from(u8::from(effects.iter().any(|e| e.id == grace)));
                effects.clear(None);
                if t % 10 == 0 {
                    near += distance_squared(game.entities.mob(slot).pos, at).sqrt() / 40.;
                }
            }
            let theirs = lines.iter().filter(|f| f[5].starts_with("100/")).count() as f64;
            if how == "wade" {
                assert_eq!([ours, theirs], [0.; 2]);
                continue;
            }
            gifts.record(ours, theirs);
            let sampled = lines.iter().filter(|f| f[2].ends_with('0'));
            let away = sampled.map(|f| f[4].parse::<f64>().unwrap() / 40.).sum();
            gap.record(near, away);
        }
    }
    gifts.compare("gifts of grace", 2., 10.);
    // Ours keep 1.01 blocks closer, against 2,432 of vanilla's.
    assert_eq!(gap.n, 512);
    gap.compare("blocks from the swimmer", 0.95, 1.5);
}

#[test]
fn it_throws_a_stick_about_as_vanilla_does() {
    let Some(text) = recording("dolphin-company") else {
        return;
    };
    let (_dir, mut game) = sea();
    let mut throws = Sample::default();
    for lines in group(&text, "toy", 1).values() {
        let slot = dolphin(&mut game, [8.5, 74., 8.5], Compound::new());
        let stick = crate::loot::farm_stack("stick", 3);
        game.spawn_item([13.5, 74., 8.5], [0.; 3], stick, 0, None);
        let mut ours = 0.;
        for _ in 0..500 {
            run(&mut game, slot);
            for slot in game.entities.items_in(&Aabb {
                min: [-8., 60., -8.],
                max: [25., 90., 25.],
            }) {
                game.tick_item(slot);
            }
            let held = game.entities.mob(slot).equipment("mainhand");
            ours += f64::from(u8::from(!held.is_empty()));
        }
        let held = lines.iter().filter(|f| !f[4].starts_with("0_"));
        throws.record(ours, held.count() as f64);
    }
    throws.compare("throws", 0.3, 2.);
}

#[test]
fn a_fed_dolphin_leads_to_the_landmark_as_fast_as_vanilla() {
    let Some(text) = recording("dolphin-treasure") else {
        return;
    };
    let (_dir, mut game) = sea();
    let mut trip = Sample::default();
    for ((start, _), lines) in group(&text, "guide", 2) {
        if start != "48,100" {
            continue;
        }
        let nbt = Compound::new().with("GotFish", true);
        let slot = dolphin(&mut game, [0.5, 74., -39.5], nbt);
        let id = game.entities.mob(slot).id;
        let wreck = BlockPos::new(0, 0, 20);
        game.entities.guides.insert(id, Guide::Leading(wreck));
        let ours = (1..=600).find(|_| {
            run(&mut game, slot);
            !has(game.entities.mob(slot), FED)
        });
        assert!(!game.entities.guides.contains_key(&id));
        let theirs = lines.last().unwrap()[3].parse().unwrap();
        trip.record(f64::from(ours.expect("it arrived")), theirs);
    }
    trip.compare("ticks to the wreck", 8., 20.);
}

#[test]
fn it_only_leaps_from_open_water_along_the_compass() {
    let (_dir, mut game) = sea();
    let slot = dolphin(&mut game, [8.5, 79.2, 8.5], Compound::new());
    for (yaw, along) in [(229., [0.6, 0.]), (200., [0., -0.6]), (76., [-0.6, 0.])] {
        let mob = game.entities.mob_mut(slot);
        mob.yaw = yaw;
        mob.vel = [0.; 3];
        assert!(runway(&game.world, game.entities.mob(slot)));
        game.leap_out(slot);
        assert_eq!(game.entities.mob(slot).vel, [along[0], 0.7, along[1]]);
    }
    let mob = game.entities.mob_mut(slot);
    mob.yaw = 0.;
    game.world.set_block(BlockPos::new(8, 81, 12), block::STONE);
    assert!(!runway(&game.world, game.entities.mob(slot)));
    game.entities.mob_mut(slot).pos[1] = 77.;
    assert!(!runway(&game.world, game.entities.mob(slot)));
}

#[test]
fn a_strike_turns_the_pod_and_fish_feed_it() {
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [11.5, 74., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    let slot = dolphin(&mut game, [8.5, 74., 8.5], Compound::new());
    let friend = game
        .summon("minecraft:dolphin", [5.5, 74., 8.5], Compound::new())
        .unwrap();
    let player = &game.players[0];
    let cause = Some((player.entity_id, player.position));
    game.damage_mob(slot, 1., "minecraft:player_attack", cause, 0, false);
    for slot in [slot, friend] {
        assert!(has(game.entities.mob(slot), GRUDGE));
    }

    let hand = crate::inventory::HOTBAR.start;
    let held = &mut game.players[0].inventory;
    held.set_slot(hand, crate::loot::farm_stack("kelp", 1));
    assert!(!game.feed_dolphin(0, slot, Hand::Main));
    game.players[0]
        .inventory
        .set_slot(hand, crate::loot::farm_stack("cod", 2));
    assert!(game.feed_dolphin(0, slot, Hand::Main));
    game.entities.mob_mut(friend).age = -24_000;
    assert!(game.feed_dolphin(0, friend, Hand::Main));
    assert_eq!(game.entities.mob(friend).age, -21_600);
    assert!(!has(game.entities.mob(friend), FED));
    assert!(game.players[0].inventory.slot(hand).is_empty());

    let mob = game.entities.mob(slot).clone();
    let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
    assert_eq!(saved.bool("GotFish"), Some(true));
    assert_eq!(saved.int("Moistness"), Some(2400));
}

/// Struck by the first player, who is six blocks off.
fn struck(game: &mut Game, pod: bool) -> (Slot, Option<Slot>) {
    let slot = dolphin(game, [8.5, 74., 8.5], Compound::new());
    let friend = pod.then(|| {
        game.summon("minecraft:dolphin", [5.5, 74., 8.5], Compound::new())
            .unwrap()
    });
    let player = &mut game.players[0];
    player.game_mode = GameMode::Survival;
    player.spawn_protection = 0;
    player.position = [14.5, 74., 8.5];
    let cause = Some((player.entity_id, player.position));
    game.damage_mob(slot, 1., "minecraft:player_attack", cause, 0, false);
    (slot, friend)
}

#[test]
fn a_grudge_lasts_as_long_as_in_vanilla() {
    let Some(text) = recording("dolphin-anger") else {
        return;
    };
    // The swimmer circles the dolphin. At full speed the dolphin crosses
    // the edge of the smaller test pool before completing the circle.
    let (_dir, mut game) = pool(-72, 87);
    let _packets = [[14.5, 74., 8.5], [8.5, 96., 8.5]].map(|at| join_probe(&mut game, at));
    game.players[1].game_mode = GameMode::Survival;
    game.players[1].spawn_protection = 0;
    let grace = EffectId::named("minecraft:dolphins_grace").unwrap();
    for ((how, _), lines) in group(&text, "angered", 1) {
        let mut cross = Sample::default();
        let mut gifts = Sample::default();
        for f in lines {
            game.world
                .set_difficulty(glowberry_anvil::Difficulty::Normal);
            let (slot, friend) = struck(&mut game, how.starts_with("pod"));
            let foe = game.players[0].entity_id;
            let around = |game: &Game, t: i32, away: f64| {
                let ([x, y, z], turn) = (game.entities.mob(slot).pos, f64::from(t) * 0.03);
                [x + away * turn.sin(), y, z + away * turn.cos()]
            };
            for player in &mut game.players {
                player.motion = Default::default();
            }
            if how.ends_with("swim") {
                game.players[0].motion.start_swimming();
            }
            game.players[1].position = [8.5, 96., 8.5];
            if how == "bystander" {
                game.players[1].motion.start_swimming();
            }
            let mut ours = [0.; 2];
            for t in 1..=400 {
                if how.ends_with("swim") {
                    game.players[0].position = around(&game, t, 6.);
                }
                if how == "bystander" {
                    game.players[1].position = around(&game, t, 5.);
                }
                match how {
                    "far20" if t > 40 => {
                        let [x, ..] = game.entities.mob(slot).pos;
                        game.players[0].position = [x + 20., 74., 8.5];
                    }
                    "creative" if t == 40 => game.players[0].game_mode = GameMode::Creative,
                    "peaceful" if t == 40 => game
                        .world
                        .set_difficulty(glowberry_anvil::Difficulty::Peaceful),
                    _ => {}
                }
                let angry = has(game.entities.mob(slot), GRUDGE);
                for slot in friend.into_iter().chain([slot]) {
                    run(&mut game, slot);
                }
                let mob = game.entities.mob(slot);
                if angry && has(mob, GRUDGE) {
                    assert_eq!(mob.goal_target, foe, "{how} at {t}");
                    ours[0] += 1.;
                }
                for (i, player) in game.players.iter_mut().enumerate() {
                    let given = player.effects.iter().any(|e| e.id == grace);
                    assert!(!(given && i == 0 && angry), "{how} at {t}");
                    ours[1] += f64::from(u8::from(given && i == 1));
                    player.effects.clear(None);
                    player.vitals.health = 20.;
                }
                assert_eq!(game.players[1].vitals.health, 20.);
            }
            if let Some(friend) = friend {
                assert!(has(game.entities.mob(friend), GRUDGE), "{how}");
            }
            let theirs = |i: usize| {
                let count = f[i].rsplit('=').next().unwrap();
                count.parse::<f64>().unwrap()
            };
            cross.record(ours[0], theirs(3));
            gifts.record(ours[1], theirs(7));
        }
        let limit = if how.ends_with("still") { 130. } else { 5. };
        cross.compare(&format!("ticks cross, {how}"), 3., limit);
        gifts.compare(&format!("gifts to the bystander, {how}"), 2., 10.);
    }
}

#[test]
fn a_struck_dolphin_neither_forgives_nor_blames_a_bystander() {
    let (_dir, mut game) = sea();
    let _packets = [[14.5, 74., 8.5], [8.5, 74., 12.5]].map(|at| join_probe(&mut game, at));
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let grace = EffectId::named("minecraft:dolphins_grace").unwrap();
    let foe = game.players[0].entity_id;
    for swims in [false, true] {
        let (slot, _) = struck(&mut game, false);
        for player in &mut game.players {
            player.motion = Default::default();
            player.motion.start_swimming();
        }
        if !swims {
            game.players[0].motion = Default::default();
        }
        for t in 1..=100 {
            let [x, y, z] = game.entities.mob(slot).pos;
            game.players[0].position = [x + 6., y, z];
            game.players[1].position = [x, y, z + 4.];
            run(&mut game, slot);
            let mob = game.entities.mob(slot);
            assert!(has(mob, GRUDGE), "forgot at {t}");
            assert_eq!(mob.goal_target, foe, "turned on somebody else at {t}");
            let effects = &game.players[0].effects;
            assert!(!effects.iter().any(|e| e.id == grace), "grace at {t}");
        }
        let effects = &mut game.players[1].effects;
        assert!(effects.iter().any(|e| e.id == grace));
        effects.clear(None);
    }
}

#[test]
fn nothing_but_leading_the_way_keeps_a_guide() {
    let (_dir, mut game) = sea();
    let wreck = BlockPos::new(8, 0, 40);
    for how in ["on", "fed", "mind", "land", "seat", "dead", "gone", "save"] {
        let nbt = Compound::new().with("GotFish", true);
        let slot = dolphin(&mut game, [8.5, 74., 8.5], nbt);
        let id = game.entities.mob(slot).id;
        game.entities.guides.insert(id, Guide::Leading(wreck));
        run(&mut game, slot);
        assert!(game.entities.guides.contains_key(&id), "{how}");
        let mob = game.entities.mob_mut(slot);
        match how {
            "fed" => set(mob, FED, false),
            "mind" => mob.no_ai = true,
            "land" => mob.pos[1] = 82.,
            "seat" => mob.vehicle = 1,
            "dead" => mob.health = 0.,
            "gone" => {
                game.entities.remove_where(|_, _| true);
            }
            "save" => game.save(),
            _ => {}
        }
        if !matches!(how, "gone" | "save") {
            run(&mut game, slot);
        }
        assert_eq!(game.entities.guides.contains_key(&id), how == "on", "{how}");
    }
}

#[test]
fn a_shoal_of_fed_dolphins_sends_one_search_and_holds_its_chunks_only_while_it_lasts() {
    let (_dir, mut game) = sea();
    // Somebody has to keep the pod's own chunks loaded.
    let _packets = join_probe(&mut game, [8.5, 96., 8.5]);
    game.entities.remove_where(|_, _| true);
    let pod: Vec<_> = (0..20)
        .map(|i| {
            let at = [f64::from(i) - 1.5, 74., 8.5];
            let nbt = Compound::new().with("GotFish", true);
            game.summon("minecraft:dolphin", at, nbt).unwrap()
        })
        .collect();
    for &slot in &pod {
        run(&mut game, slot);
    }
    assert_eq!(game.entities.guides.len(), 1);
    // One that has got as far as loading its landmark holds the chunks.
    let id = *game.entities.guides.keys().next().unwrap();
    let search = crate::world::MapSearch::loading(ChunkPos { x: 90, z: 90 });
    let search = Guide::Searching(Box::new(search));
    game.entities.guides.insert(id, search);
    game.finish_dimension_tick();
    let target = game.entities.guide_view.unwrap().center;
    assert!(game.world.forced.entities_wait(target));
    assert!(game.world.forced.still(target));
    let slot = game.entities.by_id(id).unwrap();
    game.entities.mob_mut(slot).no_ai = true;
    run(&mut game, slot);
    game.views_changed = false;
    game.finish_dimension_tick();
    assert!(game.entities.guide_view.is_none());
}

#[test]
fn a_mindless_dolphin_keeps_its_toy_and_a_throw_leaves_no_empty_equipment() {
    let (_dir, mut game) = sea();
    for mindless in [true, false] {
        let slot = dolphin(&mut game, [8.5, 74., 8.5], Compound::new());
        let mob = game.entities.mob_mut(slot);
        let stick = crate::loot::farm_stack("stick", 2);
        mob.set_equipment("mainhand", &stick, Some(2.));
        mob.no_ai = mindless;
        // Start just after a goal update, as if it just picked up the stick.
        mob.ticks = 2 + (mob.id as u32 & 1);
        run(&mut game, slot);
        assert_eq!(game.entities.mob(slot).equipment("mainhand"), stick);
        run(&mut game, slot);
        let mob = game.entities.mob(slot).clone();
        assert_eq!(mob.equipment("mainhand").is_empty(), !mindless);
        let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
        assert_eq!(saved.contains("equipment"), mindless);
        // Vanilla's save keeps the chance after the throw too.
        let chances = saved.compound("drop_chances").unwrap();
        assert_eq!(chances.float("mainhand"), Some(2.));
    }
}

#[test]
fn a_dolphin_leaves_the_driver_when_the_boat_stops_or_the_driver_gets_out() {
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [10.5, 80., 8.5]);
    game.set_game_mode(0, GameMode::Survival);
    let slot = dolphin(&mut game, [8.5, 78., 8.5], Compound::new());
    let hull = game
        .summon("minecraft:oak_boat", [10.5, 79.6, 8.5], Compound::new())
        .unwrap();
    game.interact_boat(0, hull, Hand::Main);
    game.players[0].awaiting_teleport = None;
    for (step, following) in [(0.2, true), (0., false), (0.2, true)] {
        for _ in 0..3 {
            let x = game.entities.boat(hull).pos[0] + step;
            game.move_boat(
                0,
                hull,
                play::VehiclePosition {
                    position: [x, 79.6, 8.5],
                    rotation: [-90., 0.],
                },
                false,
            );
            game.tick_entities();
            game.tick_player_use(0);
            game.ticks += 1;
        }
        let mob = game.entities.mob(slot);
        assert_eq!(has(mob, dolphin::BOAT), following);
        assert_eq!(
            mob.goal_target,
            if following {
                game.players[0].entity_id
            } else {
                0
            }
        );
    }
    game.dismount(0);
    game.tick_entities();
    let mob = game.entities.mob(slot);
    assert!(!has(mob, dolphin::BOAT | dolphin::AHEAD));
    assert_eq!(mob.goal_target, 0);
}

#[test]
fn dolphin_boats_match_vanilla() {
    use glowberry_protocol::packets::block::PlayerInput;
    let Some(text) = recording("dolphin-boats") else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [8.5, 96., 8.5]);
    game.set_game_mode(0, GameMode::Survival);
    let mut distances = BTreeMap::<_, Sample>::new();
    for ((mode, seed), lines) in group(&text, "boat", 2) {
        let slot = dolphin(&mut game, [8.5, 78., 8.5], Compound::new());
        game.entities.mob_mut(slot).yaw = seed.parse::<f32>().unwrap() * 360. / 48.;
        let start = match mode {
            "far" => 14.5,
            "near" => 13.5,
            _ => 10.5,
        };
        let pos = [start, 79.6, 8.5];
        let hull = game
            .summon("minecraft:oak_boat", pos, Compound::new())
            .unwrap();
        game.entities.boat_mut(hull).rotation[0] = -90.;
        game.players[0].position = [start, 80., 8.5];
        game.players[0].yaw = -90.;
        game.interact_boat(0, hull, Hand::Main);
        game.players[0].awaiting_teleport = None;
        game.players[0].last_tick_position = game.players[0].position;
        for t in 1..=120 {
            if mode == "leave" && t == 61 {
                game.dismount(0);
            }
            if mode != "leave" || t <= 60 {
                let paused =
                    mode == "stop" && t > 60 || mode == "wait" && t <= 40 || mode == "idle";
                let row = mode != "coast" && !paused;
                let speed = match mode {
                    _ if paused => 0.,
                    "slow" => 0.1,
                    "fast" => 0.4,
                    "reverse" => -0.2,
                    _ => 0.2,
                };
                game.players[0].controls.input = PlayerInput(u8::from(row));
                game.paddle_boat(0, [row; 2]);
                let x = game.entities.boat(hull).pos[0] + speed;
                game.move_boat(
                    0,
                    hull,
                    play::VehiclePosition {
                        position: [x, 79.6, 8.5],
                        rotation: [-90., 0.],
                    },
                    false,
                );
            }
            game.tick_entities();
            game.tick_player_use(0);
            game.ticks += 1;
        }
        let last = lines.last().unwrap();
        assert_eq!(last[6] == "true", mode != "leave");
        let distance =
            distance_squared(game.entities.mob(slot).pos, game.entities.boat(hull).pos).sqrt();
        distances
            .entry(mode)
            .or_default()
            .record(distance, last[5].parse().unwrap());
        game.dismount(0);
    }
    for (mode, sample) in distances {
        sample.compare(mode, 1., 5.);
    }
}

#[test]
fn a_dolphin_can_route_to_the_surface_from_underwater_and_from_a_fall() {
    let (_dir, mut game) = pool(5, 12);
    for height in [78., 81.] {
        let slot = dolphin(&mut game, [5.5, height, 5.5], Compound::new());
        let mob = game.entities.mob_mut(slot);
        assert!(mob.set_off(
            &game.world,
            &mut game.pathfinder,
            BlockPos::new(8, 84, 8),
            Errand::Stroll
        ));
        run(&mut game, slot);
        let (nodes, _) = game.entities.mob(slot).route().unwrap();
        assert_eq!(
            BlockPos::from_packed(*nodes.last().unwrap()),
            BlockPos::new(8, 80, 8)
        );
    }
}
