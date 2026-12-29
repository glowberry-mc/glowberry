use super::*;
use crate::{
    entity::saved::StoredEntity,
    game::{
        entity_chunks::tests::join_probe,
        mobs::{
            aquatic::tests::{Sample, recording},
            dolphin::tests::{group, sea},
            frog::tests::{flat, run, xyz},
        },
    },
    loot::farm_stack,
};
use glowberry_data::block;
use glowberry_nbt::Compound;

const MIDDLE: [f64; 3] = [8.5, 74., 8.5];

fn nautilus(game: &mut Game, at: [f64; 3]) -> Slot {
    game.entities.remove_where(|_, _| true);
    game.summon(nautilus::NAME, at, Compound::new()).unwrap()
}

fn tame(game: &mut Game, slot: Slot) {
    let uuid = game.players[0].uuid;
    companions::tame(game.entities.mob_mut(slot), uuid);
}

fn hold(game: &mut Game, item: &str, count: u8) {
    let hand = crate::inventory::HOTBAR.start;
    let stack = if count == 0 {
        ItemStack::EMPTY
    } else {
        farm_stack(item, count.into())
    };
    game.players[0].inventory.set_slot(hand, stack);
}

fn offer(game: &mut Game, slot: Slot, item: &str, count: u8) -> String {
    hold(game, item, count);
    let id = game.entities.mob(slot).id;
    game.players[0].tracking.insert(id);
    game.interact_mob(0, id, Hand::Main);
    let hand = crate::inventory::HOTBAR.start;
    game.players[0]
        .inventory
        .slot(hand)
        .item()
        .name()
        .to_owned()
}

#[test]
fn without_ai_air_recovers_gradually_even_on_land() {
    let (_dir, mut game) = sea();
    for at in [MIDDLE, [8.5, 85., 8.5]] {
        let slot = nautilus(&mut game, at);
        let mob = game.entities.mob_mut(slot);
        mob.no_ai = true;
        mob.air = 120;
        for air in [124, 128] {
            game.tick_dimension();
            assert_eq!(game.entities.mob(slot).air, air);
        }
    }
}

#[test]
fn nautiluses_roam_as_far_as_vanilla() {
    let Some(text) = recording("nautiluses") else {
        return;
    };
    let (_dir, mut game) = sea();
    let mut swum = Sample::default();
    let mut climbed = Sample::default();
    for lines in group(&text, "idle", 1).values() {
        let slot = nautilus(&mut game, MIDDLE);
        let mut last = [MIDDLE; 2];
        let mut totals = [[0.; 2]; 2];
        for f in lines.iter().filter(|f| f[2].ends_with('0')) {
            for _ in 0..10 {
                run(&mut game, slot);
            }
            let now = [game.entities.mob(slot).pos, xyz(f[3])];
            for i in 0..2 {
                totals[i][0] += flat(last[i], now[i]);
                totals[i][1] += (last[i][1] - now[i][1]).abs();
            }
            last = now;
        }
        swum.record(totals[0][0], totals[1][0]);
        climbed.record(totals[0][1], totals[1][1]);
    }
    swum.compare("blocks swum", 2., 8.);
    climbed.compare("blocks up and down", 1.5, 6.);
}

#[test]
fn a_struck_nautilus_rams_on_vanillas_clock() {
    let Some(text) = recording("nautiluses") else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [12.5, 74., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let mut first = Sample::default();
    let mut hits = Sample::default();
    for ((seed, _), lines) in group(&text, "fight", 1) {
        let slot = nautilus(&mut game, MIDDLE);
        let owned = seed >= "6";
        if owned {
            tame(&mut game, slot);
        }
        let attacker = (game.players[0].entity_id, game.players[0].position);
        game.damage_mob(
            slot,
            1.,
            "minecraft:player_attack",
            Some(attacker),
            0,
            false,
        );
        let (mut landed, mut opening) = (0., 0.);
        for t in 1..=300 {
            game.players[0].vitals.health = 20.;
            game.players[0].vitals.invulnerable_ticks = 0;
            game.players[0].position = [12.5, 74., 8.5];
            run(&mut game, slot);
            if game.players[0].vitals.health < 20. {
                assert_eq!(game.players[0].vitals.health, 17.);
                landed += 1.;
                if opening == 0. {
                    opening = f64::from(t);
                }
            }
        }
        let theirs: Vec<f64> = lines
            .iter()
            .filter(|f| f[6] == "17.0")
            .map(|f| f[2].parse().unwrap())
            .collect();
        if owned {
            assert_eq!((landed, theirs.len()), (0., 0));
            continue;
        }
        first.record(opening, theirs[0]);
        hits.record(landed, theirs.len() as f64);
    }
    first.compare("ticks to the first hit", 1., 4.);
    hits.compare("hits in 300 ticks", 0.3, 1.);
}

#[test]
fn it_dries_out_where_it_lies() {
    let Some(text) = recording("nautiluses") else {
        return;
    };
    let (_dir, mut game) = sea();
    for x in 0..=20 {
        for z in 0..=20 {
            game.world.set_block(BlockPos::new(x, 90, z), block::STONE);
        }
    }
    let deck = [10.5, 91., 10.5];
    for lines in group(&text, "deck", 1).values() {
        let slot = nautilus(&mut game, deck);
        let mut now = 0;
        for f in lines {
            let t: i32 = f[2].parse().unwrap();
            while now < t {
                run(&mut game, slot);
                now += 1;
            }
            let mob = game.entities.mob(slot);
            let theirs = (f[5].parse::<i16>().unwrap(), f[6].parse::<f32>().unwrap());
            assert_eq!((mob.air, mob.health), theirs, "{f:?}");
            assert!(flat(mob.pos, deck) < 0.1, "{f:?} got {:?}", mob.pos);
        }
    }
}

#[test]
fn a_rider_steers_and_dashes_as_in_vanilla() {
    let Some(text) = recording("nautilus-rides") else {
        return;
    };
    let (_dir, mut game) = sea();
    for x in -40..60 {
        for z in 0..=16 {
            game.world.set_block(BlockPos::new(x, 80, z), block::STONE);
        }
    }
    let _packets = join_probe(&mut game, MIDDLE);
    for ((how, _), lines) in group(&text, "ride", 1) {
        // Vanilla's sea bed is far below ours, and its deck a different one.
        if matches!(how, "down" | "dash-down" | "up" | "breach") {
            continue;
        }
        let dry = how.starts_with("deck");
        let start = if dry {
            [8.5, 81., 8.5]
        } else {
            [8.5, 70., 8.5]
        };
        let slot = nautilus(&mut game, start);
        tame(&mut game, slot);
        let saddle = farm_stack("saddle", 1);
        game.entities.mob_mut(slot).equip_loot("saddle", &saddle);
        // Each tick halves the turn left to its rider's heading. It starts at
        // whatever angle it spawned with, which takes a while to wear off.
        let turned = lines[0][5].parse::<f32>().unwrap();
        let mob = game.entities.mob_mut(slot);
        mob.yaw = turned - ((-90. - turned + 180.).rem_euclid(360.) - 180.);
        let id = mob.id;
        game.board_player(0, id);
        let mut dashes = 0;
        for f in lines.iter().take(100) {
            let t: u32 = f[2].parse().unwrap();
            let player = &mut game.players[0];
            player.yaw = -90.;
            player.pitch = 0.;
            player.controls.input.0 = match how {
                "idle" | "dash-idle" => 0,
                "back" => 2,
                "left" => 4,
                _ => 1,
            };
            if (how.starts_with("dash") || how == "deck-dash") && matches!(t, 30 | 40 | 90) {
                game.charge_jump(0, if how == "dash-half" { 30 } else { 100 });
            }
            run(&mut game, slot);
            let mob = game.entities.mob(slot);
            assert_eq!(nautilus::dashing(mob), f[7] == "true", "{f:?}");
            dashes += u32::from(nautilus::dashing(mob));
            // The probe's rider drifts to one side, so compare speeds.
            let speed = |v: [f64; 3]| v[0].hypot(v[2]);
            let (ours, theirs) = (speed(mob.vel), speed(xyz(f[4])));
            if t > 12 {
                assert!(
                    (ours - theirs).abs() < 0.012,
                    "{f:?} got {ours} for {theirs}"
                );
                assert!(
                    (mob.vel[1] - xyz(f[4])[1]).abs() < 0.002,
                    "{f:?} got {:?}",
                    mob.vel
                );
            }
        }
        assert_eq!(dashes, if how.contains("dash") { 12 } else { 0 }, "{how}");
        game.dismount(0);
    }
    let breath = game.players[0]
        .effects
        .level("minecraft:breath_of_the_nautilus");
    assert_eq!(breath, 1);
}

#[test]
fn the_undead_kind_carries_a_rider_a_tenth_faster() {
    let Some(text) = recording("zombie-nautiluses") else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, MIDDLE);
    let compound = Compound::new();
    let slot = game
        .summon("minecraft:zombie_nautilus", MIDDLE, compound)
        .unwrap();
    tame(&mut game, slot);
    let saddle = farm_stack("saddle", 1);
    game.entities.mob_mut(slot).equip_loot("saddle", &saddle);
    let id = game.entities.mob(slot).id;
    game.board_player(0, id);
    let mut now = 0;
    for f in &group(&text, "ride", 1)[&("undead0", "")] {
        let t: u32 = f[2].parse().unwrap();
        while now < t {
            now += 1;
            let player = &mut game.players[0];
            (player.yaw, player.pitch) = (-90., 0.);
            player.controls.input.0 = 1;
            if now == 40 {
                game.charge_jump(0, 100);
            }
            run(&mut game, slot);
        }
        let mob = game.entities.mob(slot);
        assert_eq!(nautilus::dashing(mob), f[5] == "true", "{f:?}");
        let speed = |v: [f64; 3]| v[0].hypot(v[2]);
        let (ours, theirs) = (speed(mob.vel), speed(xyz(f[4])));
        if t > 12 {
            assert!(
                (ours - theirs).abs() < 0.012,
                "{f:?} got {ours} for {theirs}"
            );
        }
    }
}

#[test]
fn fish_tame_heal_and_breed_it_but_a_stranger_gets_nowhere() {
    let Some(text) = recording("nautiluses") else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [9.5, 74., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    let tries = text
        .lines()
        .find_map(|l| l.strip_prefix("tries ["))
        .unwrap();
    let theirs: Vec<f64> = tries
        .trim_end_matches(']')
        .split(',')
        .map(|n| n.parse().unwrap())
        .collect();
    let mut taken = Sample::default();
    for (count, &trials) in theirs.iter().enumerate() {
        for _ in 0..trials as usize {
            let slot = nautilus(&mut game, MIDDLE);
            assert_eq!(offer(&mut game, slot, "cod", 3), "minecraft:cod");
            assert!(game.entities.mob(slot).goals.in_love() <= 0);
            let mut fed = 0.;
            while !mounts::tame(game.entities.mob(slot)) {
                let left = offer(&mut game, slot, "pufferfish_bucket", 1);
                assert_eq!(left, "minecraft:water_bucket");
                fed += 1.;
            }
            taken.record(f64::min(fed, 11.), count as f64);
        }
    }
    taken.compare("fish to tame it", 0.1, 1.);

    let slot = nautilus(&mut game, MIDDLE);
    tame(&mut game, slot);
    for (item, health) in [("cod", 9.), ("pufferfish", 7.)] {
        game.entities.mob_mut(slot).health = 5.;
        offer(&mut game, slot, item, 4);
        assert_eq!(game.entities.mob(slot).health, health, "{item}");
        assert_eq!(game.entities.mob(slot).goals.in_love(), 0);
    }
    game.entities.mob_mut(slot).health = 15.;
    offer(&mut game, slot, "cod", 4);
    assert_eq!(game.entities.mob(slot).goals.in_love(), 600);
    offer(&mut game, slot, "saddle", 1);
    offer(&mut game, slot, "copper_nautilus_armor", 1);
    let left = offer(&mut game, slot, "iron_nautilus_armor", 1);
    assert_eq!(left, "minecraft:iron_nautilus_armor");
    let mob = game.entities.mob(slot);
    assert_eq!(mob.equipment("saddle").item().name(), "minecraft:saddle");
    let armour = mob.equipment("body");
    assert_eq!(armour.item().name(), "minecraft:copper_nautilus_armor");
    assert_eq!(game.players[0].controls.vehicle, mob.id);
}

#[test]
fn both_kinds_keep_their_owner_and_coat_on_disk() {
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [9.5, 74., 8.5]);
    for name in [nautilus::NAME, "minecraft:zombie_nautilus"] {
        game.entities.remove_where(|_, _| true);
        let coat = (name != nautilus::NAME).then_some("minecraft:warm");
        let mut nbt = Compound::new();
        if let Some(coat) = coat {
            nbt.insert("variant", coat);
        }
        let slot = game.summon(name, MIDDLE, nbt).unwrap();
        while !mounts::tame(game.entities.mob(slot)) {
            offer(&mut game, slot, "pufferfish", 1);
        }
        let mob = game.entities.mob(slot).clone();
        assert_eq!(companions::owner(&mob), Some(game.players[0].uuid));
        let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
        assert_eq!(saved.bool("PersistenceRequired"), Some(true));
        assert_eq!(saved.str("variant"), coat);
        assert_eq!(saved.int_array("Owner").map(<[i32]>::len), Some(4));
    }
}

const KINDS: [&str; 2] = [nautilus::NAME, "minecraft:zombie_nautilus"];

/// One set up as the probe's: `wild`, `tame`, `saddled` or `wild-saddled`.
fn kept(game: &mut Game, kind: &str, at: [f64; 3], how: &str) -> Slot {
    game.entities.remove_where(|_, _| true);
    let slot = game.summon(kind, at, Compound::new()).unwrap();
    if !how.starts_with("wild") {
        companions::tame(game.entities.mob_mut(slot), uuid::Uuid::from_u128(5));
    }
    if how.ends_with("saddled") {
        let saddle = farm_stack("saddle", 1);
        game.entities.mob_mut(slot).equip_loot("saddle", &saddle);
    }
    slot
}

#[test]
fn neither_kind_leaves_on_peaceful() {
    let (_dir, mut game) = sea();
    // A diagonal swim can take the undead one into sunlight.
    game.world.set_day_time(18000);
    game.world.settle_sky();
    let _packets = join_probe(&mut game, [9.5, 74., 8.5]);
    for kind in KINDS {
        for how in ["wild", "tame", "saddled"] {
            game.world
                .set_difficulty(glowberry_anvil::Difficulty::Normal);
            let slot = kept(&mut game, kind, MIDDLE, how);
            run(&mut game, slot);
            game.world
                .set_difficulty(glowberry_anvil::Difficulty::Peaceful);
            for _ in 0..100 {
                run(&mut game, slot);
            }
            let mob = game.entities.mob(slot);
            assert_eq!((mob.death_ticks, mob.health), (0, 15.), "{how} {kind}");
        }
    }
}

#[test]
fn daylight_burns_the_undead_kind_unless_its_body_is_armoured() {
    let (_dir, mut game) = sea();
    for x in 0..=20 {
        for z in 0..=20 {
            game.world.set_block(BlockPos::new(x, 90, z), block::STONE);
        }
    }
    let undead = KINDS[1];
    for (how, burns) in [
        ("wild", true),
        ("saddled", true),
        ("helmet", true),
        ("noai", true),
        ("armoured", false),
        ("night", false),
        ("wet", false),
    ] {
        let at = if how == "wet" {
            MIDDLE
        } else {
            [10.5, 91., 10.5]
        };
        let slot = kept(&mut game, undead, at, how);
        let time = if how == "night" { 18000 } else { 6000 };
        game.world.set_day_time(time);
        let mob = game.entities.mob_mut(slot);
        match how {
            "noai" => mob.no_ai = true,
            "helmet" => mob.equip_loot("head", &farm_stack("iron_helmet", 1)),
            "armoured" => mob.equip_loot("body", &farm_stack("iron_nautilus_armor", 1)),
            _ => {}
        }
        let lit = (1..=400).any(|_| {
            run(&mut game, slot);
            game.entities.mob(slot).fire > 0
        });
        assert_eq!(lit, burns, "{how}");
        let mob = game.entities.mob(slot);
        // Out of the sun, the undead need no water at all.
        assert_eq!(mob.air, 300, "{how}");
        assert!(burns || mob.health == 15., "{how}");
    }
}

#[test]
fn shore_even_refused_offers_keep_a_nautilus() {
    let Some(text) = super::super::aquatic::tests::shore() else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [9.5, 74., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    let mut checked = 0;
    for ((kind, age), rows) in group(&text, "offer", 2) {
        for f in rows {
            let slot = kept(&mut game, &format!("minecraft:{kind}"), MIDDLE, "wild");
            if age == "young" && kind == "nautilus" {
                game.entities.mob_mut(slot).set_age(-24_000);
            }
            assert!(!game.entities.mob(slot).excluded_from_spawn_caps());
            offer(&mut game, slot, f[3], if f[3] == "air" { 0 } else { 4 });
            let mob = game.entities.mob(slot);
            let saved = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
            assert_eq!(
                saved.bool("PersistenceRequired") == Some(true),
                f[9] == "persistent=1b",
                "{f:?}"
            );
            assert!(mob.excluded_from_spawn_caps());
            checked += 1;
        }
    }
    assert_eq!(checked, 24);
}

#[test]
fn shore_beached_zombie_nautilus_does_not_plan_a_walk() {
    let Some(text) = super::super::aquatic::tests::shore() else {
        return;
    };
    let (_dir, mut game) = super::super::frog::tests::arena();
    for x in -14..=5 {
        for z in -14..=29 {
            for y in 77..80 {
                game.world.set_block(BlockPos::new(x, y, z), block::WATER);
            }
        }
    }
    game.world.set_day_time(18000);
    game.world.settle_sky();
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    let start = [8.5, 80., 8.5];
    let shore = [8.5, 80., 18.5];
    let _packets = join_probe(&mut game, shore);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    let trials = group(&text, "beached", 2);
    assert_eq!(trials.len(), 72);
    for ((how, _), rows) in trials {
        let slot = kept(&mut game, KINDS[1], start, "wild");
        game.entities.mob_mut(slot).on_ground = true;
        if how == "ridden" {
            let rider = game
                .summon("minecraft:drowned", start, Compound::new())
                .unwrap();
            game.entities.mount(slot, rider);
            game.entities.mob_mut(rider).goal_target = game.players[0].entity_id;
        }
        let mut far = 0_f64;
        let mut routes = 0;
        let mut chasing = 0;
        for _ in 0..400 {
            if how == "walk" {
                let mob = game.entities.mob_mut(slot);
                let target = Target {
                    feet: shore,
                    eyes: None,
                    pursuit: Some(Pursuit::Walk { speed: 1. }),
                };
                let step = mob.navigate(
                    &game.world,
                    &mut game.pathfinder,
                    Some(&target),
                    &mut game.rng,
                );
                mob.tick_motion(&game.world, Some(&target), step, None, &mut game.rng);
            } else {
                game.tick_tree(slot, game.world.sky_darken(), None);
            }
            let mob = game.entities.mob(slot);
            far = far.max(flat(start, mob.pos));
            routes += i32::from(mob.has_path());
            chasing += i32::from(game.jockey_target(slot).is_some());
        }
        let last = rows.last().unwrap();
        assert_eq!(last[3], "400");
        assert_eq!(far, last[5].parse::<f64>().unwrap(), "{how}");
        assert_eq!(routes, last[6].parse::<i32>().unwrap(), "{how}");
        assert_eq!(chasing, last[7].parse::<i32>().unwrap(), "{how}");
    }
}

#[test]
fn shore_riderless_zombie_nautilus_pace() {
    let Some(text) = super::super::aquatic::tests::shore() else {
        return;
    };
    let (_dir, mut game) = sea();
    let mut distance = Sample::default();
    for ((kind, _), lines) in group(&text, "pace", 2) {
        if kind != "zombie_nautilus" {
            continue;
        }
        let slot = kept(&mut game, KINDS[1], MIDDLE, "wild");
        let mob = game.entities.mob_mut(slot);
        mob.yaw = 0.;
        let target = Target {
            feet: [8.5, 74., 20.5],
            eyes: None,
            pursuit: Some(Pursuit::Walk { speed: 1. }),
        };
        for _ in 0..40 {
            let step = mob.navigate(
                &game.world,
                &mut game.pathfinder,
                Some(&target),
                &mut game.rng,
            );
            mob.tick_motion(&game.world, Some(&target), step, None, &mut game.rng);
        }
        let last = lines.last().unwrap();
        assert_eq!(last[3], "40");
        distance.record(flat(MIDDLE, mob.pos), flat(MIDDLE, xyz(last[4])));
    }
    distance.compare("blocks in forty ticks", 0.2, 0.25);
}

#[test]
fn a_tame_one_moors_as_close_as_vanillas() {
    let Some(text) = recording("undead-shells") else {
        return;
    };
    let (_dir, mut game) = sea();
    game.world.set_day_time(18000);
    for ((kind, how), lines) in group(&text, "moor", 2) {
        let kind = format!("minecraft:{kind}");
        let mut strayed = Sample::default();
        for f in lines {
            let slot = kept(&mut game, &kind, MIDDLE, how);
            let far = (0..1200).fold(0_f64, |far, _| {
                run(&mut game, slot);
                let pos = game.entities.mob(slot).pos;
                far.max(distance_squared(pos, MIDDLE).sqrt())
            });
            strayed.record(far, f[4].parse().unwrap());
        }
        let limit = if how == "saddled" { 3. } else { 12. };
        strayed.compare(
            &format!("furthest from its mooring, {how} {kind}"),
            1.,
            limit,
        );
    }
}

#[test]
fn both_kinds_turn_back_at_the_end_of_their_leash() {
    let (_dir, mut game) = sea();
    for kind in KINDS {
        for (how, stay) in [
            ("wild", None),
            ("tame", Some(LOOSE)),
            ("saddled", Some(MOORED)),
        ] {
            let slot = kept(&mut game, kind, MIDDLE, how);
            assert!(game.nautilus_goal(slot, None).is_none(), "{how} {kind}");
            for (away, back) in [(-1., false), (1., stay.is_some())] {
                let x = MIDDLE[0] - stay.unwrap_or(LOOSE) - away;
                game.entities.mob_mut(slot).pos[0] = x;
                let goal = game.nautilus_goal(slot, None);
                assert_eq!(goal.is_some(), back, "{how} {kind} {away}");
                if let Some(goal) = goal {
                    assert_eq!(goal.feet, [8.5, 74.5, 8.5]);
                }
            }
        }
    }
}

#[test]
fn a_wild_young_one_grows_on_fish_and_is_not_tamed() {
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [9.5, 74., 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    let grown = [
        -21_600, -19_440, -17_500, -15_760, -14_200, -12_780, -11_520,
    ];
    let slot = nautilus(&mut game, MIDDLE);
    game.entities.mob_mut(slot).age = -24_000;
    for age in grown {
        offer(&mut game, slot, "pufferfish", 4);
        assert_eq!(game.entities.mob(slot).age, age);
        assert!(!mounts::tame(game.entities.mob(slot)));
        let hand = crate::inventory::HOTBAR.start;
        assert_eq!(game.players[0].inventory.slot(hand).count(), 3);
    }
    let left = offer(&mut game, slot, "pufferfish_bucket", 1);
    assert_eq!(left, "minecraft:water_bucket");
    assert_eq!(game.entities.mob(slot).age, -10_380);
    offer(&mut game, slot, "cod", 4);
    assert_eq!(game.entities.mob(slot).age, -9_360);
    assert_eq!(offer(&mut game, slot, "saddle", 1), "minecraft:saddle");
    let mob = game.entities.mob(slot).clone();
    assert!(mob.equipment("saddle").is_empty() && !mounts::tame(&mob));
    let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
    assert_eq!(saved.bool("PersistenceRequired"), Some(true));
}

#[test]
fn nautilus_hunt_matches_vanilla() {
    let Some(text) = recording("nautilus-hunt") else {
        return;
    };
    let (_dir, mut game) = sea();
    let _packets = join_probe(&mut game, [8.5, 96., 8.5]);
    for row in text.lines() {
        let fields: Vec<_> = row.split_whitespace().collect();
        let ["hunt", mode, _, _, hit, health, _, targeted, _] = fields[..] else {
            panic!("{row}")
        };
        let kind = KINDS[usize::from(mode.starts_with("undead"))];
        let difficulty = if mode == "peaceful" {
            glowberry_anvil::Difficulty::Peaceful
        } else {
            glowberry_anvil::Difficulty::Normal
        };
        game.world.set_difficulty(difficulty);
        let shell = kept(&mut game, kind, MIDDLE, "wild");
        if mode == "tame" {
            tame(&mut game, shell);
        } else if mode == "young" {
            game.entities.mob_mut(shell).set_age(-5000);
        }
        let species = if mode == "cod" {
            "minecraft:cod"
        } else {
            "minecraft:pufferfish"
        };
        let x = if mode == "near" { 10.5 } else { 14.5 };
        let mut data = Compound::new();
        if mode.ends_with("inflated") {
            data.insert("PuffState", 2_i32);
        }
        let fish = game.summon(species, [x, 74., 8.5], data).unwrap();
        let id = game.entities.mob(fish).id;
        let initial = game.entities.mob(fish).health;
        let mut first = 0;
        let mut hurt = 0;
        for tick in 1..=600 {
            run(&mut game, shell);
            run(&mut game, fish);
            if game.entities.mob(shell).goal_target == id && first == 0 {
                first = tick;
            }
            if game.entities.mob(fish).health < initial {
                hurt = tick;
                break;
            }
        }
        assert_eq!(first, targeted.parse::<i32>().unwrap(), "{row}");
        assert_eq!(hurt, hit.parse::<i32>().unwrap(), "{row}");
        assert_eq!(
            game.entities.mob(fish).health,
            health.parse::<f32>().unwrap(),
            "{row}"
        );
    }
}
