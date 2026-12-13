//! Replay the growth plots and compare every changed cell, item cost and drop.

use std::fmt::Write;

use super::*;

#[test]
fn matches_vanilla_growth_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_GROWTH_TRACE") else {
        return;
    };
    let (_dir, mut game) = farm();
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    assert_eq!(lines.next_back(), Some("end"), "incomplete growth trace");
    for case in lines {
        let f: Vec<_> = case.split_whitespace().collect();
        match f[0] {
            "contact" => contact(&mut game, &f, case),
            "tick" | "meal" | "pick" => sample(&mut game, &f, case),
            "loot" => loot(&mut game, &f, case),
            _ => panic!("unknown case {case}"),
        }
    }
}

fn sample(game: &mut Game, f: &[&str], case: &str) {
    let n = f[1].parse().unwrap();
    let mut plot = Plot {
        world: &mut game.world,
        light: [f[2].parse().unwrap(), f[3].parse().unwrap()],
        cells: [block::AIR; 9 * 20],
    };
    let split = f.iter().position(|&v| v == "|").unwrap();
    let cells: Vec<_> = f[5..split]
        .iter()
        .map(|cell| {
            let mut fields = cell.split(',');
            let [x, y, z] = std::array::from_fn(|_| fields.next().unwrap().parse::<i32>().unwrap());
            let at = BlockPos::new(P.x + x, P.y + y, P.z + z);
            let initial = state(fields.next().unwrap());
            plot.set_block(at, initial).unwrap();
            (at, initial)
        })
        .collect();
    let plant = plot.block(P);
    assert_eq!(
        plant.data().light_emission,
        f[4].parse::<u8>().unwrap(),
        "{case}"
    );
    let initial = plot.cells;
    let meal = ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None);
    let mut counts = BTreeMap::new();
    let mut key = String::new();
    for _ in 0..n {
        plot.cells = initial;
        let mut level = BlockWorld::new(&mut plot, &game.rules, &mut game.changes);
        let cost = match f[0] {
            "tick" => {
                if plant.data().takes_random_ticks() {
                    (level.behaviour(plant).random_tick)(&mut level, P, plant, &mut game.rng);
                }
                false
            }
            "meal" => click(&mut level, P, &meal) == UseResult::Consumed,
            "pick" => {
                click(&mut level, P, &ItemStack::EMPTY);
                false
            }
            _ => unreachable!(),
        };
        key.clear();
        key.push(if cost { '1' } else { '0' });
        for (i, &(at, before)) in cells.iter().enumerate() {
            let after = level.block(at);
            if after != before {
                write!(key, ",{i}:{}", after.id()).unwrap();
            }
        }
        for effect in &level.effects {
            if let Effect::DropItem { stack, .. } = effect {
                write!(key, ",{}:{}", stack.item().name(), stack.count()).unwrap();
            }
        }
        *counts.entry(key.clone()).or_default() += 1;
    }
    println!("{case} -> {counts:?}");
    histogram(&f[split + 1..], n, counts, case);
}

fn contact(game: &mut Game, f: &[&str], case: &str) {
    let number = |i: usize| f[i].parse::<f64>().unwrap();
    let start = [8.5, 80.0, 8.5];
    game.world.set_block(BlockPos::new(8, 79, 8), block::DIRT);
    game.world.set_block(P, state(f[1]));
    let slot = game
        .summon(
            "minecraft:pig",
            start,
            Compound::new().with("NoAI", true).with("NoGravity", true),
        )
        .unwrap();
    let mob = game.entities.mob_mut(slot);
    let health = mob.health;
    // The probe moves the pig directly, including distances below the
    // threshold at which the movement integrator zeros a small velocity.
    mob.pos[0] += number(2);
    assert!((mob.pos[0] - start[0] - number(3)).abs() < 1e-8);
    game.tick_mob_contact(slot, start);
    let mob = game.entities.mob_mut(slot);
    assert_eq!(f64::from(health - mob.health), number(4), "{case}");
    let first = mob.pos;
    mob.vel = [0.2, 0.1, 0.2];
    game.tick_entities();
    let end = game.entities.mob(slot).pos;
    for axis in 0..3 {
        assert!(
            (end[axis] - first[axis] - number(5 + axis)).abs() < 1e-8,
            "{case} {first:?} {end:?}"
        );
    }
    game.entities.remove_where(|_, at| at == slot);
}

#[test]
fn random_tick_speed_controls_the_whole_plot() {
    let (_dir, mut game) = farm();
    join_probe(&mut game, [8.5, 80.0, 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    let at = |x, y| BlockPos::new(x, y, 8);
    let plants = [
        (1, block::SAND, block::SUGAR_CANE.with(AGE, 15).unwrap()),
        (3, block::SAND, block::CACTUS.with(AGE, 15).unwrap()),
        (5, block::DIRT, block::BAMBOO_SAPLING),
        (7, block::STONE, block::KELP.with(AGE, 24).unwrap()),
        (9, block::SOUL_SAND, block::NETHER_WART),
        (11, block::DIRT, block::SWEET_BERRY_BUSH),
        (13, block::DIRT, block::COCOA),
    ];
    edit(&mut game, at(0, 79), block::WATER);
    edit(&mut game, at(7, 81), block::WATER);
    edit(&mut game, BlockPos::new(13, 80, 7), block::JUNGLE_LOG);
    for (x, base, plant) in plants {
        edit(&mut game, at(x, 79), base);
        edit(&mut game, at(x, 80), plant);
    }
    edit(&mut game, at(9, 85), block::STONE);
    let vine = block::CAVE_VINES.with(AGE, 24).unwrap();
    edit(&mut game, at(9, 84), vine);
    game.world.tick();

    let speed = find_rule("random_tick_speed").unwrap();
    game.world.set_game_rule(speed, RuleValue::Int(0));
    game.run_random_ticks();
    for (x, _, plant) in plants {
        assert_eq!(game.world.block(at(x, 80)), plant);
    }
    assert_eq!(game.world.block(at(9, 84)), vine);
    assert_eq!(game.world.block(at(7, 81)), block::WATER);

    game.world.set_game_rule(speed, RuleValue::Int(500_000));
    game.run_random_ticks();
    assert_eq!(
        game.world.block(at(1, 82)).block(),
        block::SUGAR_CANE.block()
    );
    assert_eq!(game.world.block(at(1, 83)), block::AIR);
    assert_eq!(game.world.block(at(3, 81)).block(), block::CACTUS.block());
    assert_eq!(game.world.block(at(5, 81)).block(), block::BAMBOO.block());
    assert_eq!(game.world.block(at(7, 80)), block::KELP_PLANT);
    assert_eq!(
        game.world.block(at(7, 81)),
        block::KELP.with(AGE, 25).unwrap()
    );
    assert_eq!(game.world.block(at(9, 80)).get(AGE), Some(3));
    assert_eq!(game.world.block(at(11, 80)).get(AGE), Some(3));
    assert_eq!(game.world.block(at(13, 80)).get(AGE), Some(2));
    assert_eq!(game.world.block(at(9, 84)), block::CAVE_VINES_PLANT);
    assert_eq!(game.world.block(at(9, 83)).get(AGE), Some(25));
}

#[test]
fn picking_glow_berries_removes_the_light_but_keeps_the_vine() {
    let (_dir, mut game) = farm();
    edit(&mut game, TOP, block::STONE);
    edit(&mut game, P, block::CAVE_VINES);
    let meal = ItemStack::new(ItemId::from_name("bone_meal").unwrap(), 1, None);
    for (held, result, light) in [
        (&meal, UseResult::Consumed, 14),
        (&ItemStack::EMPTY, UseResult::Done, 0),
    ] {
        let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        assert_eq!(click(&mut level, P, held), result);
        let effects = level.effects;
        game.apply_effects(effects);
        game.world.tick();
        assert_eq!(game.world.block_light(P), light);
        assert_eq!(
            game.world.block_light(BlockPos::new(7, 80, 8)),
            light.saturating_sub(1)
        );
    }
    assert_eq!(game.world.block(P), block::CAVE_VINES);
    assert_eq!(game.entities.len(), 1);
    assert_eq!(
        game.entities.item(game.entities.at(0)).stack.item().name(),
        "minecraft:glow_berries"
    );
}

#[test]
fn only_horizontal_movement_in_a_grown_bush_hurts_a_player() {
    let (_dir, mut game) = farm();
    edit(&mut game, BlockPos::new(8, 79, 8), block::DIRT);
    edit(&mut game, P, block::SWEET_BERRY_BUSH);
    join_probe(&mut game, [8.5, 80.0, 8.5]);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    game.players[0].known_movement = [0.2, 0.0, 0.0];
    game.tick_player_contact(0);
    assert_eq!(game.players[0].vitals.health, 20.0);
    edit(&mut game, P, block::SWEET_BERRY_BUSH.with(AGE, 1).unwrap());
    game.players[0].known_movement = [0.0, 0.2, 0.0];
    game.tick_player_contact(0);
    assert_eq!(game.players[0].vitals.health, 20.0);
    game.players[0].known_movement = [0.0, 0.0, -0.1];
    game.tick_player_contact(0);
    assert_eq!(game.players[0].vitals.health, 19.0);
}
