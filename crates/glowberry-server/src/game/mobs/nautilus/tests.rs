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
        let id = game.entities.mob(slot).id;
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
