use super::super::tests::{Field, P, compare, shape, state};
use super::*;
use crate::block::{Blocks, Changes, Effect, Rules};

#[test]
fn an_unloaded_clearance_check_discards_the_planting_and_its_ticks() {
    use glowberry_data::FluidId;
    use glowberry_features::decoration::FeatureWorld;

    let mut field = Field::new(block::PODZOL);
    field.set_block(P, block::BROWN_MUSHROOM);
    // The brown cap needs clearance in this corner but never writes there.
    let corner = offset(P, 3, 4, 3);
    field.set_block(corner, block::VOID_AIR);
    let before = field.cells.clone();
    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let grow = |level: &mut BlockWorld<'_>| {
        let mut plot = plot::Plot::new(level);
        plot.schedule_block_tick(P.x, P.y, P.z, block::MUSHROOM_STEM.block());
        plot.schedule_fluid_tick(P.x, P.y, P.z, FluidId::WATER);
        plot.grow(
            &features().huge_brown_mushroom,
            &mut FeatureRandom::new(0),
            &[P],
        );
    };
    let mut level = BlockWorld::new(&mut field, &rules, &mut changes);
    grow(&mut level);
    assert!(level.effects.is_empty());
    assert_eq!(field.cells, before);

    field.set_block(corner, block::AIR);
    let mut level = BlockWorld::new(&mut field, &rules, &mut changes);
    grow(&mut level);
    assert_eq!(level.block(P).block(), block::MUSHROOM_STEM.block());
    assert_eq!(level.block(corner), block::AIR);
    assert!(matches!(
        level.effects.as_slice(),
        [
            Effect::ScheduleTick {
                pos: P,
                delay: 1,
                ..
            },
            Effect::ScheduleFluid {
                pos: P,
                delay: 5,
                ..
            }
        ]
    ));
}

#[test]
fn matches_vanilla_tree_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_TREE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    assert_eq!(lines.next_back(), Some("end"), "incomplete tree trace");
    let rules = Rules::vanilla();
    let mut random = Rng::seeded(43);
    let mut darken = 0;
    for line in lines {
        let f: Vec<_> = line.split_whitespace().collect();
        match f[0] {
            "sky" => {
                let storm = if f[2] == "thunder" { 1.0 } else { 0.0 };
                darken = crate::world::sky::darken(f[1].parse().unwrap(), storm, storm);
                println!("{line} -> {darken}");
                assert_eq!(darken, f[3].parse::<u8>().unwrap(), "{line}");
            }
            "roll" => rolls(&rules, &mut random, &f, line, darken),
            "control" => control(&rules, &mut random, &f, line, darken),
            "spread" => mushroom_ticks(&rules, &f, darken),
            "grow" => shape(&rules, &f, None, |level, plant, seed| {
                if meal_chance(level, P, plant).is_some() {
                    advance(level, P, plant, seed);
                    true
                } else {
                    false
                }
            }),
            _ => panic!("unknown case {line}"),
        }
    }
}

fn control(rules: &Rules, random: &mut Rng, f: &[&str], line: &str, darken: u8) {
    let mut field = Field::new(block::DIRT);
    field.darken = darken;
    let plant = state(f[1]);
    field.set_block(offset(P, 0, -1, 0), state(f[2]));
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    let n = f[3].parse().unwrap();
    let mut ticks = 0;
    for _ in 0..n {
        level.blocks_mut().set_block(P, plant);
        level.blocks_mut().set_block(offset(P, 0, 1, 0), block::AIR);
        (level.behaviour(plant).random_tick)(&mut level, P, plant, random);
        ticks += u32::from(level.block(P) != plant);
    }
    println!("{line} -> {ticks}");
    compare(n, f[4].parse().unwrap(), ticks, line);
}

fn rolls(rules: &Rules, random: &mut Rng, f: &[&str], line: &str, darken: u8) {
    let plant = state(f[1]);
    let mut field = Field::new(state(f[2]));
    field.darken = darken;
    field.light = [f[4].parse().unwrap(), f[5].parse().unwrap()];
    field.set_block(P, plant);
    field.set_block(offset(P, 0, 1, 0), state(f[3]));
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    assert_eq!(survives(&level, P, plant), f[6] == "true", "{line}");
    let chance = meal_chance(&level, P, plant);
    assert_eq!(chance.is_some(), f[7] == "true", "{line}");
    let n: u32 = f[8].parse().unwrap();
    let mut doses = 0;
    let mut ticks = 0;
    let mut next = plant;
    let tick = plant.data().takes_random_ticks() && !plant.block().name().ends_with("_mushroom");
    for _ in 0..n {
        if chance.is_some_and(|p| random.next_f32() < p) {
            doses += 1;
        }
        if tick {
            (level.behaviour(plant).random_tick)(&mut level, P, plant, random);
            if level.block(P) != plant {
                ticks += 1;
                next = level.block(P);
                level.blocks_mut().set_block(P, plant);
            }
        }
    }
    println!("{line} -> {doses} {ticks} {}", next.id());
    assert_eq!(next, state(f[11]), "{line}");
    compare(n, f[9].parse().unwrap(), doses, line);
    compare(n, f[10].parse().unwrap(), ticks, line);
}

fn mushroom_ticks(rules: &Rules, f: &[&str], darken: u8) {
    let plant = state(f[1]);
    let mut field = Field::new(state(f[2]));
    field.darken = darken;
    field.light = [f[4].parse().unwrap(); 2];
    let neighbours = f[3].parse().unwrap();
    for i in 0..=neighbours {
        field.set_block(offset(P, i, 0, 0), plant);
    }
    let initial = field.cells.clone();
    let mut changes = Changes::default();
    let mut expected = f[6..].iter();
    for seed in 0..f[5].parse().unwrap() {
        let mut level = BlockWorld::new(&mut field, rules, &mut changes);
        spread(&mut level, P, plant, seed);
        if let Some(&pos) = field.cells.keys().find(|p| !initial.contains_key(p)) {
            let result = format!("{seed},{},{}", pos.x - P.x, pos.z - P.z);
            assert_eq!(
                expected.next().copied(),
                Some(result.as_str()),
                "{:?}",
                &f[..6]
            );
            assert_eq!(pos.y, P.y);
            assert_eq!(field.set_block(pos, block::AIR), Some(plant));
        }
        assert_eq!(field.cells, initial, "seed {seed}");
    }
    assert_eq!(expected.next(), None);
    println!("{:?} -> {} new mushrooms", &f[..6], f.len() - 6);
}

impl BlockWorld<'_> {
    /// Feed the hive tests the actual configured tree, including its block entity.
    pub(crate) fn grow_test_tree(&mut self, at: BlockPos, tree: &Feature, seed: i64) {
        plot::Plot::new(self).grow(tree, &mut FeatureRandom::new(seed), &[at]);
    }
}
