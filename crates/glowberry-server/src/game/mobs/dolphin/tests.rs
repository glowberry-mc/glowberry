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
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    for x in -3..=3 {
        for z in -3..=3 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    for x in -48..64 {
        for z in -48..64 {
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
    swum.compare("blocks swum", 3., 14.);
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
    gap.compare("blocks from the swimmer", 0.4, 1.5);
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
