use super::*;
use crate::{
    game::{
        effects::Living,
        mobs::{
            aquatic::tests::{Sample, recording},
            frog::tests::{CENTRE, arena, rule, run},
        },
    },
    rng::Rng,
};
use glowberry_data::{block::*, property};

const NEST: BlockPos = BlockPos { x: 8, y: 80, z: 8 };

/// Both shares within five standard errors of one another.
fn agree(label: &str, ours: [u32; 2], theirs: [u32; 2]) {
    let [a, n, b, m] = [ours[0], ours[1], theirs[0], theirs[1]].map(f64::from);
    let pooled = (a + b) / (n + m);
    let error = (pooled * (1. - pooled) * (1. / n + 1. / m)).sqrt();
    assert!(
        (a / n - b / m).abs() <= 5. * error,
        "{label}: {ours:?}, vanilla {theirs:?}"
    );
}

#[test]
fn eggs_crack_hatch_and_break_as_vanilla() {
    let Some(text) = recording("turtle-eggs") else {
        return;
    };
    let (_dir, mut game) = arena();
    let mut rng = Rng::seeded(7);
    let mut tick = |game: &mut Game| {
        let state = game.world.block(NEST);
        let mut level = blocks!(game);
        (level.behaviour(state).random_tick)(&mut level, NEST, state, &mut rng);
        let effects = level.effects;
        game.apply_effects(effects);
    };
    let eggs = |count: u8| TURTLE_EGG.with(property::EGGS, count).unwrap();
    game.world.set_block(BlockPos::new(8, 79, 8), SAND);
    let mut checks = 0;
    // Only pooled daytime rows can tell one egg in 500 from one in 1,000.
    let mut daytime = [[0; 2]; 2];
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        match f[0] {
            "clock" => {
                game.world.set_day_time(f[1].parse().unwrap());
                let [trials, cracked] = [f[2], f[3]].map(|n| n.parse::<u32>().unwrap());
                let mut ours = 0;
                for _ in 0..trials {
                    game.world.set_block(NEST, eggs(1));
                    tick(&mut game);
                    ours += u32::from(game.world.block(NEST) != eggs(1));
                }
                agree(line, [ours, trials], [cracked, trials]);
                if cracked < trials {
                    for (pool, cracked) in daytime.iter_mut().zip([ours, cracked]) {
                        *pool = [pool[0] + cracked, pool[1] + trials];
                    }
                }
            }
            "under" => {
                game.world.set_day_time(21500);
                let floor = glowberry_data::BlockId::from_name(&format!("minecraft:{}", f[1]));
                game.world
                    .set_block(BlockPos::new(8, 79, 8), floor.unwrap().default_state());
                game.world.set_block(NEST, eggs(1));
                for _ in 0..3 {
                    tick(&mut game);
                }
                let hatched = game.world.block(NEST) == AIR;
                assert_eq!(hatched, f[2].contains("air"), "{line}");
                game.world.set_block(BlockPos::new(8, 79, 8), SAND);
                game.entities.remove_where(|_, _| true);
            }
            "trample" => {
                let griefing = f[1] == "true";
                rule(&mut game, "minecraft:mob_griefing", griefing);
                if f[2] == "player" {
                    continue;
                }
                let kind = format!("minecraft:{}", f[2]);
                game.entities.remove_where(|_, _| true);
                let slot = game.summon(&kind, CENTRE, Compound::new()).unwrap();
                for (landed, theirs) in [(false, f[4]), (true, f[5])] {
                    let mut broken = 0;
                    for _ in 0..4000 {
                        game.world.set_block(NEST, eggs(3));
                        game.tread_on_eggs(NEST, Living::Mob(slot), landed);
                        broken += u32::from(game.world.block(NEST) == eggs(2));
                    }
                    agree(line, [broken, 4000], [theirs.parse().unwrap(), 4000]);
                }
            }
            _ => continue,
        }
        checks += 1;
    }
    assert!(checks > 30, "{checks}");
    agree("all day", daytime[0], daytime[1]);
}

#[test]
fn zombies_stamp_out_a_nest_as_fast_as_vanilla() {
    let Some(text) = recording("turtle-eggs") else {
        return;
    };
    let (_dir, mut game) = arena();
    game.world.set_day_time(18000);
    let mut raids = Sample::default();
    for line in text.lines().filter(|line| line.starts_with("raided true ")) {
        let reference = line.rsplit(' ').next().unwrap().parse().unwrap();
        raids.record(
            f64::from(raid(&mut game).expect("it found the nest")),
            reference,
        );
    }
    raids.compare("ticks to break the nest", 10., 45.);
    rule(&mut game, "minecraft:mob_griefing", false);
    assert_eq!(raid(&mut game), None);
}

fn raid(game: &mut Game) -> Option<u32> {
    game.entities.remove_where(|_, _| true);
    game.world.set_block(NEST, TURTLE_EGG);
    let slot = game
        .summon("minecraft:zombie", [14.5, 80., 8.5], Compound::new())
        .unwrap();
    game.entities.mob_mut(slot).age = 0;
    (1..=600).find(|_| {
        run(game, slot);
        game.world.block(NEST) != TURTLE_EGG
    })
}

#[test]
fn a_zombie_hops_every_other_tick_until_the_nest_breaks() {
    let (_dir, mut game) = arena();
    game.world.set_day_time(18000);
    game.world.rng = Rng::seeded(42);
    // Ordinary footsteps can break the egg before the first hop.
    for _ in 0..12 {
        game.entities.remove_where(|_, _| true);
        game.world.set_block(NEST, TURTLE_EGG);
        let slot = game
            .summon("minecraft:zombie", [14.5, 80., 8.5], Compound::new())
            .unwrap();
        let mut hops = 0;
        for _ in 0..600 {
            game.tick_entities();
            let height = game.entities.mob(slot).pos[1];
            if height > 80.7 || hops > 0 {
                let expected = if hops % 2 == 0 { 80.7375 } else { 80.4375 };
                assert!((height - expected).abs() < 1e-6, "{hops}: {height}");
                hops += 1;
            }
            if game.world.block(NEST) != TURTLE_EGG {
                break;
            }
        }
        if hops != 0 {
            assert_eq!(hops, 61);
            return;
        }
    }
    panic!("no zombie stamped on the nest");
}

#[test]
fn a_raid_ends_with_its_mind_or_the_griefing_rule() {
    let (_dir, mut game) = arena();
    game.world.set_day_time(18000);
    for griefing in [true, false] {
        rule(&mut game, "minecraft:mob_griefing", true);
        game.entities.remove_where(|_, _| true);
        game.world.set_block(NEST, TURTLE_EGG);
        let slot = game
            .summon("minecraft:zombie", CENTRE, Compound::new())
            .unwrap();
        let mob = game.entities.mob_mut(slot);
        (mob.age, mob.on_ground) = (0, true);
        let id = mob.id;
        for _ in 0..30 {
            run(&mut game, slot);
        }
        assert!(game.entities.egg_raids.contains_key(&id));
        game.entities.mob_mut(slot).no_ai = !griefing;
        rule(&mut game, "minecraft:mob_griefing", !griefing);
        run(&mut game, slot);
        assert!(!game.entities.egg_raids.contains_key(&id));
    }
}
