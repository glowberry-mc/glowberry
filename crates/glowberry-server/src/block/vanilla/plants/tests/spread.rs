use super::*;
use crate::{
    block::vanilla::{amethyst, dripstone},
    rng::Rng,
};

#[test]
fn grass_needs_room_for_both_halves_at_the_build_limit() {
    let rules = Rules::vanilla();
    for headroom in [0, 1] {
        let mut field = Field::new(block::GRASS_BLOCK);
        field.floor = field.max_y() - headroom - 1;
        let at = BlockPos::new(P.x, field.floor, P.z);
        for side in HORIZONTAL {
            field.set_block(relative(offset(at, 0, 1, 0), side), block::SHORT_GRASS);
        }
        let mut changes = Changes::default();
        let mut level = BlockWorld::new(&mut field, &rules, &mut changes);
        assert!(surface::apply(&mut level, at, block::GRASS_BLOCK, 0));
        let tall = field
            .cells
            .values()
            .any(|&state| state == block::TALL_GRASS);
        assert_eq!(tall, headroom == 1);
    }
}

#[test]
fn pale_moss_uses_one_stream_across_the_log_wall() {
    use crate::block::canvas::Canvas;
    use glowberry_features::{Worldgen, random::FeatureRandom};
    use glowberry_terrain::random::{Legacy, Xoroshiro};

    // Farm probe, patch seed 7. The level rolls tall, low, tall. Giving
    // the same patch a command's random changes only the sides it grows.
    for (command, sides) in [
        (false, ["tall", "low", "tall"]),
        (true, ["low", "low", "low"]),
    ] {
        crate::world::tests::scratch_world("pale-moss", |world| {
            for z in -8..=8 {
                for x in -8..=8 {
                    world.set_block(offset(P, x, 0, z), block::STONE);
                }
            }
            for z in -4..=4 {
                for y in 1..=2 {
                    world.set_block(offset(P, 2, y, z), block::OAK_LOG);
                }
            }
            world.set_block(P, block::PALE_MOSS_BLOCK);
            world.block_random = Legacy::new(43);
            let rules = Rules::vanilla();
            let mut changes = Changes::default();
            let mut level = BlockWorld::new(world, &rules, &mut changes);
            if command {
                let feature =
                    Worldgen::load().configured_feature("minecraft:pale_moss_patch_bonemeal");
                let mut canvas = Canvas::new(&mut level, false, Xoroshiro::from_seed(1));
                assert!(feature.place(
                    &mut canvas,
                    &mut FeatureRandom::new(7),
                    [P.x, P.y + 1, P.z],
                    &|_, _| true
                ));
            } else {
                assert!(surface::apply(&mut level, P, block::PALE_MOSS_BLOCK, 7));
            }
            for (z, side) in [0, 1, 3].into_iter().zip(sides) {
                let carpet = level.block(offset(P, 1, 1, z));
                assert_eq!(
                    carpet.get_str("east"),
                    Some(side),
                    "command={command} z={z}"
                );
            }
        });
    }
}

#[test]
fn matches_vanilla_spread_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_SPREAD_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    assert_eq!(lines.next_back(), Some("end"), "incomplete spread trace");
    let rules = Rules::vanilla();
    let mut biome = None;
    let mut rng = Rng::seeded(43);
    let mut chains = HashMap::new();
    for line in lines {
        let f: Vec<_> = line.split_whitespace().collect();
        match f[0] {
            "biome" => {
                biome = Some(
                    glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
                        .unwrap()
                        .id_of(f[1])
                        .unwrap() as u16,
                );
            }
            "tilt" => tilt(&rules, &f),
            "bloom" => {
                let mut field = Field::new(block::DIRT);
                let mut changes = Changes::default();
                let plant = state(f[3]);
                field.set_block(P, plant);
                let mut level = BlockWorld::new(&mut field, &rules, &mut changes);
                blossom::change(
                    &mut level,
                    P,
                    plant,
                    f[1].parse().unwrap(),
                    f[2] == "true",
                    &mut rng,
                );
                assert_eq!(observed(&level), f[4], "{line}");
            }
            "chain" => chain(&rules, &f, &mut rng, &mut chains),
            "trial" => trial(&rules, &f, &mut rng),
            "shrub" => shrubs(&rules, &f, &mut rng),
            "grow" => shape(&rules, &f, biome, |level, plant, seed| {
                surface::apply(level, P, plant, seed)
            }),
            _ => panic!("unknown case {line}"),
        }
    }
    for (distance, (expected, actual)) in chains {
        assert_eq!(
            expected, actual,
            "delay range at squared distance {distance}"
        );
    }
}

fn observed(level: &BlockWorld<'_>) -> String {
    let mut result = level.block(P).id().to_string();
    for effect in &level.effects {
        match effect {
            Effect::Sound { sound, .. } => {
                result.push(',');
                result.push_str(sound.sound.name());
            }
            Effect::BlockEvent(_) => panic!("unexpected block event"),
            _ => {}
        }
    }
    result
}

fn tilt(rules: &Rules, f: &[&str]) {
    let mut field = Field::new(block::CLAY);
    field.set_block(P, block::BIG_DRIPLEAF);
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    let mut expected = f[3..].iter();
    let mut due = None;
    for t in 0..=125 {
        let before = level.block(P);
        let behaviour = level.behaviour(before);
        level.effects.clear();
        if due == Some(t) {
            due = None;
            (behaviour.scheduled_tick)(&mut level, P, before);
        }
        if t == f[1].parse::<i32>().unwrap() {
            level.set_block(offset(P, 1, 0, 0), block::REDSTONE_BLOCK, flags::DEFAULT);
        }
        if t == 0 {
            if f[2] == "true" {
                behaviour.projectile_hit.unwrap()(
                    &mut level,
                    P,
                    before,
                    crate::block::ProjectileHit {
                        face: Direction::Up,
                        point: [0.5; 3],
                        entity_type: None,
                        kind: crate::block::ProjectileKind::Arrow,
                        may_break: true,
                        burning: false,
                        shooter: None,
                    },
                );
            } else {
                behaviour.stood_on.unwrap()(&mut level, P, before, 0.9375);
            }
        }
        for effect in &level.effects {
            if let Effect::ScheduleTick { pos: P, delay, .. } = effect {
                due.get_or_insert(t + *delay as i32);
            }
        }
        if t == 0 || before != level.block(P) || !level.effects.is_empty() {
            assert_eq!(
                Some(format!("{t},{}", observed(&level)).as_str()),
                expected.next().copied(),
                "{f:?}"
            );
        }
    }
    assert_eq!(expected.next(), None);
}

type Range = (u32, u32);
fn chain(rules: &Rules, f: &[&str], rng: &mut Rng, ranges: &mut HashMap<i32, (Range, Range)>) {
    let mut field = Field::new(block::DIRT);
    let plant = state(f[1]);
    for x in -4..=4 {
        for z in -4..=4 {
            field.set_block(offset(P, x, 0, z), plant);
        }
    }
    for y in [-4, -3, -2, 2, 3, 4] {
        field.set_block(offset(P, y, y, 1), plant);
        field.set_block(offset(P, y, y - 1, 1), block::DIRT);
    }
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    blossom::change(&mut level, P, plant, 6000, false, rng);
    let mut expected = f[3..].iter();
    for effect in &level.effects {
        if let Effect::ScheduleTick { pos, delay, block } = effect {
            let mut parts = expected.next().unwrap().split(',');
            let [x, y, z] = std::array::from_fn(|_| parts.next().unwrap().parse::<i32>().unwrap());
            assert_eq!(*pos, offset(P, x, y, z));
            assert_eq!(*block, plant.block());
            let pair = ranges
                .entry(x * x + y * y + z * z)
                .or_insert(((u32::MAX, 0), (u32::MAX, 0)));
            for (bounds, value) in [
                (&mut pair.0, parts.next().unwrap().parse().unwrap()),
                (&mut pair.1, *delay),
            ] {
                bounds.0 = bounds.0.min(value);
                bounds.1 = bounds.1.max(value);
            }
        }
    }
    assert_eq!(expected.next(), None);
}

pub(super) fn trial(rules: &Rules, f: &[&str], rng: &mut Rng) {
    let split = f.iter().position(|&s| s == "|").unwrap();
    let mut field = Field::new(block::AIR);
    field.load(&f[5..split]);
    field.light = [f[2].parse().unwrap(); 2];
    field.darken = f[3].parse().unwrap();
    let plant = field.block(P);
    let base = field.clone();
    let mut changes = Changes::default();
    let (entries, rest) = f[split + 1..].as_chunks::<2>();
    assert!(rest.is_empty());
    let mut outcomes = entries.iter().peekable();
    let n = f[1].parse::<u32>().unwrap();
    let mut columns = HashMap::new();
    let column = matches!(
        plant,
        block::WEEPING_VINES | block::TWISTING_VINES | block::CAVE_VINES
    );
    if column {
        assert!(n >= 262_144, "record a fresh spread trace for vine growth");
    }
    let mut expected = base.clone();
    for seed in 0..n {
        expected.cells.clone_from(&base.cells);
        while outcomes
            .peek()
            .is_some_and(|cell| cell[0].parse::<u32>().unwrap() == seed)
        {
            expected.load(&outcomes.next().unwrap()[1..]);
        }
        field.cells.clone_from(&base.cells);
        let mut level = BlockWorld::new(&mut field, rules, &mut changes);
        match plant {
            block::GRASS_BLOCK | block::MYCELIUM => {
                surface::spread(&mut level, P, plant, seed.into())
            }
            _ if plant.block() == block::VINE.block() => {
                faces::spread(&mut level, P, plant, seed.into(), f[4] == "true")
            }
            block::BUDDING_AMETHYST => amethyst::grow(&mut level, P, seed.into()),
            _ if plant.block() == block::POINTED_DRIPSTONE.block() => {
                dripstone::tick(&mut level, P, plant, seed.into())
            }
            _ if plant.block() == block::CHORUS_FLOWER.block() => {
                chorus::grow(&mut level, P, plant, seed.into())
            }
            _ => (level.behaviour(plant).random_tick)(&mut level, P, plant, rng),
        }
        if column {
            // The live tips use the level's random source. Compare the
            // distribution of complete columns, including age and berries.
            for (side, plot) in [&expected, &field].into_iter().enumerate() {
                let states = [-1, 0, 1].map(|y| plot.block(offset(P, 0, y, 0)));
                columns.entry(states).or_insert([0; 2])[side] += 1;
            }
        } else {
            assert_eq!(field.cells, expected.cells, "seed {seed} {:?}", &f[..split]);
        }
    }
    assert!(outcomes.next().is_none());
    for (states, [theirs, ours]) in columns {
        println!(
            "{} {states:?} in {n} ticks: {theirs} -> {ours}",
            plant.block().name()
        );
        compare(n, theirs, ours, &format!("{states:?}"));
    }
}

fn shrubs(rules: &Rules, f: &[&str], rng: &mut Rng) {
    let mut field = Field::new(state(f[2]));
    let plant = state(f[1]);
    let child = state(f[3]);
    let walls = f[4].parse().unwrap();
    let n = f[5].parse().unwrap();
    let sides = [
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ]
    .map(|dir| relative(P, dir));
    field.set_block(P, plant);
    for &at in &sides[..walls] {
        field.set_block(at, block::STONE);
    }
    let mut counts = [0; 4];
    let mut used = 0;
    let mut changes = Changes::default();
    for _ in 0..n {
        let mut level = BlockWorld::new(&mut field, rules, &mut changes);
        if surface::apply(&mut level, P, plant, rng.next_u64() as i64) {
            used += 1;
        }
        for (i, at) in sides.into_iter().enumerate() {
            if field.block(at) == child {
                counts[i] += 1;
                field.set_block(at, block::AIR);
            }
        }
    }
    compare(n, f[6].parse().unwrap(), used, f[1]);
    for (i, count) in counts.into_iter().enumerate() {
        compare(n, f[7 + i].parse().unwrap(), count, f[1]);
    }
}
