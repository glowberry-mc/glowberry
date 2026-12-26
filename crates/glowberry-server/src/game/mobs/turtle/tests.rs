use super::*;
use crate::{
    entity::{mob::vanilla::turtle::NAME, saved::StoredEntity},
    game::entity_chunks::tests::join_probe,
    game::mobs::{
        aquatic::tests::{Sample, recording},
        frog::tests::{CENTRE, arena, flat, rule, run, xyz},
    },
};
use std::collections::BTreeMap;

fn beach(game: &mut Game, from: i32, to: i32, floor: BlockState) {
    for x in from..=to {
        for z in -14..=29 {
            for y in 77..80 {
                let wet = floor == block::WATER;
                let state = if y == 79 || wet { floor } else { block::STONE };
                game.world.set_block(BlockPos::new(x, y, z), state);
            }
            game.world.set_block(BlockPos::new(x, 80, z), block::AIR);
        }
    }
}

fn turtle(game: &mut Game, at: [f64; 3], home: [i32; 3], eggs: bool) -> Slot {
    game.entities.remove_where(|_, _| true);
    let nbt = Compound::new()
        .with("home_pos", glowberry_nbt::Tag::IntArray(Box::new(home)))
        .with("has_egg", eggs);
    game.summon(NAME, at, nbt).unwrap()
}

type Paths = BTreeMap<(String, u32), Vec<(u32, [f64; 3])>>;

fn paths(text: &str) -> Paths {
    let mut paths = Paths::new();
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        if matches!(f[0], "land" | "panic" | "tempt" | "swim") {
            let path = paths.entry((f[0].into(), f[1].parse().unwrap()));
            path.or_default().push((f[2].parse().unwrap(), xyz(f[3])));
        }
    }
    paths
}

fn length(path: &[(u32, [f64; 3])]) -> f64 {
    path.windows(2).map(|w| flat(w[0].1, w[1].1)).sum()
}

#[test]
fn turtles_shuffle_and_swim_as_far_as_vanilla() {
    let Some(text) = recording("turtles") else {
        return;
    };
    let paths = paths(&text);
    let (_dir, mut game) = arena();
    let _packets = join_probe(&mut game, [8.5, 93., 8.5]);
    let mut samples = BTreeMap::<&str, Sample>::new();
    for ((kind, _), path) in paths.iter().filter(|((kind, _), _)| kind != "swim") {
        let held = if kind == "tempt" { "seagrass" } else { "stone" };
        game.players[0].position = if kind == "tempt" {
            [18.5, 80., 8.5]
        } else {
            [8.5, 93., 8.5]
        };
        let hand = crate::inventory::HOTBAR.start;
        let stack = crate::loot::farm_stack(held, 1);
        game.players[0].inventory.set_slot(hand, stack);
        let slot = turtle(&mut game, CENTRE, [8, 80, 8], false);
        run(&mut game, slot);
        if kind == "panic" {
            game.entities.mob_mut(slot).flee();
        }
        samples
            .entry(kind)
            .or_default()
            .record(length(&follow(&mut game, slot, path)), length(path));
    }
    game.players[0].position = [8.5, 93., 8.5];
    beach(&mut game, -14, 29, block::WATER);
    for ((_, _), path) in paths.iter().filter(|((kind, _), _)| kind == "swim") {
        let slot = turtle(&mut game, [16.5, 78., 8.5], [-8, 80, 8], false);
        samples
            .entry("swim")
            .or_default()
            .record(length(&follow(&mut game, slot, path)), length(path));
    }
    samples["land"].compare("blocks strolled on land", 0.3, 2.);
    samples["panic"].compare("blocks fled", 0.2, 1.);
    samples["tempt"].compare("blocks after seagrass", 0.2, 1.);
    samples["swim"].compare("blocks swum", 3., 14.);
}

fn follow(game: &mut Game, slot: Slot, path: &[(u32, [f64; 3])]) -> Vec<(u32, [f64; 3])> {
    let mut ours = Vec::new();
    let mut at = path.iter().map(|&(t, _)| t).peekable();
    for t in 1..=path.last().unwrap().0 {
        run(game, slot);
        if at.next_if_eq(&t).is_some() {
            ours.push((t, game.entities.mob(slot).pos));
        }
    }
    ours
}

#[test]
fn stranded_and_laying_turtles_match_vanilla() {
    let Some(text) = recording("turtle-home") else {
        return;
    };
    // The tick each seed laid at, and when each stranded one first got wet.
    let mut laid = BTreeMap::<u32, f64>::new();
    let mut soaked = BTreeMap::<(i32, bool), Vec<f64>>::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut clutches = [0_u32; 4];
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        match f[0] {
            "lay" => {
                let ticks = f[2].parse().unwrap();
                laid.insert(f[1].parse().unwrap(), ticks);
            }
            "clutch" => {
                let eggs = f[3].split("eggs=").nth(1).unwrap()[..1].parse::<usize>();
                clutches[eggs.unwrap() - 1] += 1;
            }
            kind if kind.starts_with("water") => {
                let gap = kind[5..].trim_end_matches("baby");
                let key = (gap.parse().unwrap(), kind.ends_with("baby"));
                if seen.insert((kind.to_owned(), f[1].to_owned())) {
                    soaked.entry(key).or_default().push(800.);
                }
                let last = soaked.get_mut(&key).unwrap().last_mut().unwrap();
                if f[6] == "true" && *last == 800. {
                    *last = f[2].parse().unwrap();
                }
            }
            _ => {}
        }
    }
    let (_dir, mut game) = arena();
    let _packets = join_probe(&mut game, [8.5, 93., 8.5]);
    beach(&mut game, -14, 29, block::SAND);
    let mut dug = Sample::default();
    let mut times = Vec::new();
    let mut ours = [0_u32; 4];
    let mut late = 0;
    for &reference in laid.values() {
        let slot = turtle(&mut game, CENTRE, [8, 80, 8], true);
        let ticks = (1..=3000)
            .find(|_| {
                run(&mut game, slot);
                !has(game.entities.mob(slot), EGGS)
            })
            .unwrap_or(3000);
        // Vanilla's recording stops there too, with a few still at it.
        late += u32::from(has(game.entities.mob(slot), EGGS));
        // One in fifty gets stuck beside its nest for ages. Capping those
        // keeps them from drowning out the rest.
        dug.record(f64::from(ticks).min(800.), reference.min(800.));
        times.push(f64::from(ticks));
        for x in -14..=29 {
            for z in -14..=29 {
                let at = BlockPos::new(x, 80, z);
                if let Some(eggs) = game.world.block(at).get(property::EGGS) {
                    ours[usize::from(eggs) - 1] += 1;
                    game.world.set_block(at, block::AIR);
                }
            }
        }
    }
    dug.compare("ticks to lay", 5., 45.);
    // Most lay on their second way back over the nest, within a few ticks of
    // one another, so the middle time says more than the mean.
    let middle = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    };
    let (ours_middle, theirs) = (middle(times), middle(laid.values().copied().collect()));
    assert!(
        (ours_middle - theirs).abs() <= 8.,
        "half laid by {ours_middle}, vanilla {theirs}"
    );
    assert_eq!(ours.iter().sum::<u32>() + late, laid.len() as u32);
    assert!(late < 12, "{late} never laid");
    for (ours, theirs) in ours.into_iter().zip(clutches) {
        assert!(
            ours.abs_diff(theirs) < 30,
            "{ours} clutches, vanilla {theirs}"
        );
    }
    for ((gap, baby), reference) in soaked {
        beach(&mut game, -14, 29, block::SAND);
        let from = if gap > 20 { 0 } else { 8 };
        beach(&mut game, from + gap, 29, block::WATER);
        let mut wet = Sample::default();
        // The first one can drop through sand still settling over the last
        // pool, so take the middle time.
        let middle = middle(reference.clone());
        for _ in reference {
            let start = [f64::from(from) + 0.5, 80., 8.5];
            let slot = turtle(&mut game, start, [from, 80, 8], false);
            if baby {
                game.entities.mob_mut(slot).age = -24000;
            }
            let ticks = (1..=800)
                .find(|_| {
                    run(&mut game, slot);
                    game.entities.mob(slot).travel_fluid(&game.world).is_some()
                })
                .unwrap_or(800);
            wet.record(f64::from(ticks), middle);
        }
        wet.compare(
            &format!("ticks to water {gap} blocks off, baby {baby}"),
            40.,
            90.,
        );
    }
}

#[test]
fn shore_hops_home_vary_in_length_even_far_out_at_sea() {
    let Some(text) = super::super::aquatic::tests::shore() else {
        return;
    };
    let (_dir, mut game) = super::super::dolphin::tests::sea();
    let start = [8.5, 74., 8.5];
    for ((away, _), rows) in super::super::dolphin::tests::group(&text, "hop", 1) {
        let home = [8 + away.parse::<i32>().unwrap(), 74, 8];
        let mut lengths = Sample::default();
        let mut short = Sample::default();
        for row in rows {
            let slot = turtle(&mut game, start, home, true);
            let aim = game.turtle_goal(slot, None).unwrap().feet;
            let ours = flat(start, aim);
            let theirs = flat([8., 74., 8.], xyz(row[3]));
            lengths.record(ours, theirs);
            short.record(f64::from(ours < 8.), f64::from(theirs < 8.));
        }
        lengths.compare("hop home", 0., 1.);
        short.compare("share under eight blocks", 0., 0.1);
    }
}

#[test]
fn far_turtles_turn_for_home_as_often_as_vanilla() {
    let Some(text) = recording("turtle-homing") else {
        return;
    };
    // Held in place, one bound for home plans every hop eastwards. Half of
    // the others go west, so their share tells how often it sets off and how
    // soon it loses interest.
    let mut hops = BTreeMap::<&str, [f64; 2]>::new();
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        if f[1] == "200" && f[2] == "false" {
            let [west, all] = hops.entry(f[3]).or_default();
            *west += f64::from(u8::from(f[5].len() > 1 && f[5].starts_with('-')));
            *all += 1.;
        }
    }
    let (_dir, mut game) = arena();
    let mut share = Sample::default();
    beach(&mut game, -14, 29, block::WATER);
    let _packets = join_probe(&mut game, [8.5, 93., 8.5]);
    for [west, all] in hops.values().take(150) {
        let start = [8.5, 78., 8.5];
        let slot = turtle(&mut game, start, [208, 78, 8], false);
        let mut ours = 0.;
        for t in 1..=6000 {
            run(&mut game, slot);
            if t % 60 == 59 {
                let mob = game.entities.mob_mut(slot);
                ours += f64::from(u8::from(mob.path_target().is_some_and(|to| to.x < 8)));
                mob.reset_navigation();
                mob.pos = start;
                mob.vel = [0.; 3];
            }
        }
        share.record(100. * ours / all, 100. * west / all);
    }
    // Setting off half or twice as often is out by more than five points.
    share.compare("percentage of hops away from home", 1., 5.);
}

#[test]
fn a_young_turtle_leaves_one_scute_unless_drops_are_off() {
    let (_dir, mut game) = arena();
    for drops in [true, false] {
        rule(&mut game, "minecraft:mob_drops", drops);
        let slot = turtle(&mut game, CENTRE, [8, 80, 8], false);
        game.entities.mob_mut(slot).age = -3;
        for _ in 0..5 {
            run(&mut game, slot);
        }
        let around = game.entities.mob(slot).bbox();
        let scutes = game.entities.items_in(&around);
        assert_eq!(scutes.len(), usize::from(drops));
    }
}

#[test]
fn one_loaded_on_the_eve_of_adulthood_still_leaves_its_scute() {
    let (_dir, mut game) = arena();
    // The tick vanilla's drops on.
    for (age, drops) in [(-1, Some(1)), (-2, Some(2)), (0, None)] {
        game.entities.remove_where(|_, _| true);
        let nbt = Compound::new().with("Age", age);
        let slot = game.summon(NAME, CENTRE, nbt).unwrap();
        let ours = (1..=4).find(|_| {
            run(&mut game, slot);
            let around = game.entities.mob(slot).bbox();
            !game.entities.items_in(&around).is_empty()
        });
        assert_eq!(ours, drops, "Age {age}");
    }
}

#[test]
fn seagrass_tempts_no_love_from_one_carrying_eggs() {
    let (_dir, mut game) = arena();
    let _packets = join_probe(&mut game, CENTRE);
    game.players[0].game_mode = GameMode::Survival;
    let hand = crate::inventory::HOTBAR.start;
    for (eggs, age, left, love, grown) in [
        (true, 0, 4, 0, 0),
        (false, 0, 3, 600, 0),
        (true, -24_000, 3, 0, -21_600),
        (true, 6_000, 4, 0, 6_000),
    ] {
        let slot = turtle(&mut game, CENTRE, [8, 80, 8], eggs);
        game.entities.mob_mut(slot).age = age;
        let stack = crate::loot::farm_stack("seagrass", 4);
        game.players[0].inventory.set_slot(hand, stack);
        let id = game.entities.mob(slot).id;
        game.players[0].tracking.insert(id);
        game.interact_mob(0, id, Hand::Main);
        let mob = game.entities.mob(slot);
        assert_eq!(mob.goals.in_love().max(0), love, "eggs {eggs}, age {age}");
        assert_eq!(mob.age, grown);
        assert_eq!(game.players[0].inventory.slot(hand).count(), left);
    }
}

#[test]
fn a_turtle_keeps_its_home_and_eggs_on_disk() {
    let (_dir, mut game) = arena();
    let slot = turtle(&mut game, CENTRE, [-40, 63, 700], true);
    game.entities.mob_mut(slot).age = -500;
    let mob = game.entities.mob(slot).clone();
    let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
    assert_eq!(saved.int_array("home_pos"), Some(&[-40, 63, 700][..]));
    assert_eq!(saved.bool("has_egg"), Some(true));
    assert_eq!(saved.int("Age"), Some(-500));
    // One summoned with no home takes the block it appears on.
    game.entities.remove_where(|_, _| true);
    let slot = game.summon(NAME, CENTRE, Compound::new()).unwrap();
    run(&mut game, slot);
    assert_eq!(
        turtle::home(game.entities.mob(slot)),
        Some(BlockPos::new(8, 80, 8))
    );
}
