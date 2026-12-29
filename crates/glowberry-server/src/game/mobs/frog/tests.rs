use super::*;
use crate::{
    entity::mob::vanilla::frog::NAME,
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    game::mobs::aquatic::tests::{Sample, recording},
    rng::Rng,
};
use glowberry_data::BlockState;
use std::collections::BTreeMap;

pub(in crate::game::mobs) const CENTRE: [f64; 3] = [8.5, 80., 8.5];

/// The probe's arena: a stone floor below y 80 inside glass walls.
pub(in crate::game::mobs) fn arena() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    floor(&mut game);
    game.rng = Rng::seeded(42);
    (dir, game)
}

pub(in crate::game::mobs) fn floor(game: &mut Game) {
    for x in -15..=30 {
        for z in -15..=30 {
            for y in 76..80 {
                game.world.set_block(BlockPos::new(x, y, z), block::STONE);
            }
            let edge = matches!(x, -15 | 30) || matches!(z, -15 | 30);
            for y in 80..=84 {
                let wall = if edge { block::GLASS } else { block::AIR };
                game.world.set_block(BlockPos::new(x, y, z), wall);
            }
        }
    }
}

fn summon(game: &mut Game, name: &str, at: [f64; 3]) -> Slot {
    game.summon(name, at, Compound::new()).unwrap()
}

fn fresh(game: &mut Game, at: [f64; 3]) -> Slot {
    game.entities.remove_where(|_, _| true);
    summon(game, NAME, at)
}

pub(in crate::game::mobs) fn rule(game: &mut Game, name: &str, on: bool) {
    let rule = glowberry_anvil::gamerules::find_rule(name).unwrap();
    let value = glowberry_anvil::RuleValue::Bool(on);
    game.world.set_game_rule(rule, value);
}

pub(in crate::game::mobs) fn run(game: &mut Game, slot: Slot) {
    game.tick_mob(slot, 0);
}

pub(in crate::game::mobs) fn xyz(text: &str) -> [f64; 3] {
    let mut axes = text.split(',').map(|v| v.parse().unwrap());
    std::array::from_fn(|_| axes.next().unwrap())
}

pub(in crate::game::mobs) fn flat(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).hypot(a[2] - b[2])
}

#[test]
fn a_frog_saves_its_rest_and_eggs_as_vanilla_memories() {
    let (_dir, mut game) = arena();
    let slot = fresh(&mut game, CENTRE);
    let mob = game.entities.mob_mut(slot);
    frog::set_rest(mob, 87);
    frog::set_eggs(mob, true);
    mob.variant = 0;
    let nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
    let memories = nbt.compound("Brain").unwrap().compound("memories").unwrap();
    assert_eq!(
        memories
            .compound("minecraft:long_jump_cooling_down")
            .unwrap()
            .int("value"),
        Some(87)
    );
    assert!(memories.contains("minecraft:is_pregnant"));
    assert!(!nbt.contains("Age") && nbt.int("InLove") == Some(0));
    let StoredEntity::Mob(back) =
        StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!("dormant frog")
    };
    assert!(frog::carries_eggs(&back) && frog::rest(&back) == 87 && back.variant == 0);
}

#[test]
fn a_grown_tadpole_keeps_its_name_and_takes_the_biome_coat() {
    let (_dir, mut game) = arena();
    let tadpole = game
        .summon(
            "minecraft:tadpole",
            CENTRE,
            Compound::new()
                .with("Age", 23_998_i32)
                .with("CustomName", "Pip"),
        )
        .unwrap();
    run(&mut game, tadpole);
    assert_eq!(game.entities.mob(tadpole).age, 23_999);
    run(&mut game, tadpole);
    let frog = game
        .entities
        .mob_slots()
        .find(|&s| game.entities.mob(s).type_id.name() == NAME)
        .expect("the tadpole grew up");
    let biome = game.world.biome([8, 80, 8]);
    let mob = game.entities.mob(frog);
    let mut expected = mob.clone();
    expected.settle_look(&glowberry_data::spawns::Spot::of(biome), |_| 0);
    assert_eq!(mob.variant, expected.variant);
    assert_eq!(mob.health, 10.);
    let extra = mob.extra.as_deref().unwrap();
    assert_eq!(extra.str("CustomName"), Some("Pip"));
    assert_eq!(extra.bool("PersistenceRequired"), Some(true));
}

#[test]
fn an_age_locked_tadpole_never_grows() {
    let (_dir, mut game) = arena();
    let nbt = Compound::new()
        .with("Age", 23_999_i32)
        .with("AgeLocked", true);
    let tadpole = game.summon("minecraft:tadpole", CENTRE, nbt).unwrap();
    for _ in 0..3 {
        run(&mut game, tadpole);
    }
    assert_eq!(game.entities.mob(tadpole).age, 23_999);
}

#[test]
fn a_frog_swallows_a_small_magma_cube_for_its_own_froglight() {
    let (_dir, mut game) = arena();
    let coats = [
        ("minecraft:temperate", "minecraft:ochre_froglight"),
        ("minecraft:warm", "minecraft:pearlescent_froglight"),
        ("minecraft:cold", "minecraft:verdant_froglight"),
    ];
    for (coat, light) in coats {
        game.entities.remove_where(|_, _| true);
        let nbt = Compound::new().with("variant", coat);
        let frog = game.summon(NAME, CENTRE, nbt).unwrap();
        let cube = Compound::new().with("Size", 0_i32).with("NoAI", true);
        let cube = game
            .summon("minecraft:magma_cube", [11.5, 80., 8.5], cube)
            .unwrap();
        let mut lick = 0;
        for _ in 0..1200 {
            run(&mut game, frog);
            if act(game.entities.mob(frog)) == Act::Lick {
                lick += 1;
            }
            if game.entities.mob(cube).health <= 0. {
                break;
            }
        }
        assert_eq!(lick, LICK, "the tongue stays out for seven ticks");
        assert_eq!(game.entities.mob(cube).death_ticks, 20);
        let drops: Vec<_> = (0..game.entities.len())
            .map(|i| game.entities.at(i))
            .filter(|s| s.pool() == crate::entity::ITEMS)
            .map(|s| game.entities.item(s).stack.item().name())
            .collect();
        assert_eq!(drops, [light]);
    }
}

#[test]
fn falls_and_leaps_match_vanilla() {
    let (Some(idle), Some(leaps)) = (recording("frogs"), recording("frog-leaps")) else {
        return;
    };
    let (_dir, mut game) = arena();
    let mut falls = 0;
    for line in idle.lines().filter(|l| l.starts_with("fall ")) {
        let f: Vec<_> = line.split(' ').collect();
        let slot = fresh(&mut game, [8.5, 80. + f[1].parse::<f64>().unwrap(), 8.5]);
        for _ in 0..50 {
            run(&mut game, slot);
        }
        assert_eq!(
            game.entities.mob(slot).health,
            f[2].parse::<f32>().unwrap(),
            "{line}"
        );
        falls += 1;
    }
    assert_eq!(falls, 17);

    // Every recorded launch is one of the four angles at some nearby cell.
    let mut launches = 0;
    for line in leaps.lines().filter(|l| l.starts_with("leap ")) {
        let f: Vec<_> = line.split(' ').collect();
        let (from, velocity) = (xyz(f[4]), xyz(f[5]));
        let at = block_at(from);
        let found = (-4..=4).any(|dx| {
            (-2..=2).any(|dy| {
                (-4..=4).any(|dz| {
                    let cell = BlockPos::new(at.x + dx, at.y + dy, at.z + dz);
                    [65, 70, 75, 80].into_iter().any(|degrees| {
                        leap::Leap { to: cell, degrees }
                            .launch(from)
                            .is_some_and(|v| {
                                // The recording is taken after the first step's gravity.
                                let v = [v[0], v[1] - 0.08, v[2]];
                                (0..3).all(|i| (v[i] - velocity[i]).abs() < 2e-4)
                            })
                    })
                })
            })
        });
        assert!(found, "{line}");
        launches += 1;
    }
    assert!(launches > 500, "{launches}");
}

/// The probe's courses, relative to a frog standing at the origin.
fn course(name: &str) -> Vec<(i32, i32, i32, BlockState)> {
    let stone = block::STONE;
    match name {
        "bare" => vec![],
        "stone" => vec![(3, 0, 0, stone)],
        "pillar" => vec![(3, 0, 0, stone), (3, 1, 0, stone)],
        "pillar-close" => vec![(2, 0, 0, stone), (2, 1, 0, stone)],
        "pillar3" => vec![(3, 0, 0, stone), (3, 1, 0, stone), (3, 2, 0, stone)],
        "pad" => vec![(3, -1, 0, block::WATER), (3, 0, 0, block::LILY_PAD)],
        "leaf" => vec![(3, -1, 0, block::CLAY), (3, 0, 0, block::BIG_DRIPLEAF)],
        "puddle" => vec![(3, -1, 0, block::WATER)],
        "puddle-near" => vec![(1, -1, 0, block::WATER)],
        "puddle-corner" => vec![(4, -1, 4, block::WATER)],
        "dip" => vec![(3, -1, 0, block::AIR)],
        "hole" => (-3..0).map(|y| (3, y, 0, block::AIR)).collect(),
        "cactus" => vec![(3, 0, 0, block::OAK_FENCE)],
        "ring" => (0..2)
            .flat_map(|y| {
                (0..9)
                    .filter(|i| *i != 4)
                    .map(move |i| (i % 3 - 1, y, i / 3 - 1, stone))
            })
            .collect(),
        _ => panic!("unknown course {name}"),
    }
}

#[test]
fn leap_choices_match_vanilla() {
    let Some(text) = recording("frog-leaps") else {
        return;
    };
    let mut courses = BTreeMap::<&str, (u32, u32)>::new();
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        let entry = courses.entry(f[1]).or_default();
        match f[0] {
            "leap" => entry.0 += 1,
            _ => entry.1 += f[2].parse::<u32>().unwrap(),
        }
    }
    assert_eq!(courses.len(), 14);
    let (_dir, mut game) = arena();
    let mut wrong = Vec::new();
    for (name, (leapt, stayed)) in courses {
        floor(&mut game);
        for (x, y, z, state) in course(name) {
            game.world
                .set_block(BlockPos::new(8 + x, 80 + y, 8 + z), state);
        }
        const TRIALS: u32 = 300;
        let mut hits = 0;
        for _ in 0..TRIALS {
            let slot = fresh(&mut game, CENTRE);
            for _ in 0..3 {
                run(&mut game, slot);
            }
            frog::set_rest(game.entities.mob_mut(slot), 1);
            for _ in 0..3 {
                run(&mut game, slot);
            }
            hits += u32::from(act(game.entities.mob(slot)) == Act::Crouch);
        }
        let (ours, n) = (
            f64::from(hits) / f64::from(TRIALS),
            f64::from(leapt + stayed),
        );
        let theirs = f64::from(leapt) / n;
        let pooled = f64::from(hits + leapt) / (f64::from(TRIALS) + n);
        let error = (pooled * (1. - pooled) * (1. / f64::from(TRIALS) + 1. / n)).sqrt();
        eprintln!("{name}: Glowberry {ours:.3}, vanilla {theirs:.3}, error {error:.3}");
        if (ours - theirs).abs() > 5. * error {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn idle_and_panicking_frogs_match_vanilla() {
    let Some(text) = recording("frogs") else {
        return;
    };
    let mut paths = BTreeMap::<(&str, u32), Vec<(u32, [f64; 3])>>::new();
    let mut croaks = BTreeMap::<u32, (u32, u32)>::new();
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        if !matches!(f[0], "idle" | "panic") {
            continue;
        }
        let (seed, t): (u32, u32) = (f[1].parse().unwrap(), f[2].parse().unwrap());
        if f[0] == "idle" && t % 20 == 0 {
            let entry = croaks.entry(seed).or_default();
            entry.0 += u32::from(f[4].starts_with("CROAKING"));
            entry.1 += 1;
        }
        if t % 20 == 0 {
            paths.entry((f[0], seed)).or_default().push((t, xyz(f[3])));
        }
    }
    let length =
        |path: &[(u32, [f64; 3])]| path.windows(2).map(|w| flat(w[0].1, w[1].1)).sum::<f64>();
    let (_dir, mut game) = arena();
    let mut share = Sample::default();
    let mut walked = Sample::default();
    let mut fled = Sample::default();
    for (&(kind, seed), path) in &paths {
        let slot = fresh(&mut game, CENTRE);
        let last = path.last().unwrap().0;
        if kind == "panic" {
            run(&mut game, slot);
            game.entities.mob_mut(slot).flee();
        }
        let mut ours = Vec::new();
        let mut croaking = 0;
        for t in 1..=last {
            run(&mut game, slot);
            if t % 20 == 0 {
                let mob = game.entities.mob(slot);
                ours.push((t, mob.pos));
                croaking += u32::from(act(mob) == Act::Croak);
            }
        }
        if kind == "panic" {
            fled.record(length(&ours), length(path));
        } else {
            let (heard, samples) = croaks[&seed];
            walked.record(length(&ours), length(path));
            share.record(
                f64::from(croaking) / ours.len() as f64,
                f64::from(heard) / f64::from(samples),
            );
        }
    }
    share.compare("share of time croaking", 0.03, 0.2);
    walked.compare("blocks strolled in 600 ticks", 0.3, 2.5);
    fled.compare("blocks fled in 140 ticks", 0.5, 4.);
}

fn fill_pool(game: &mut Game) {
    for x in -4..=20 {
        for z in -4..=20 {
            for y in 76..80 {
                game.world.set_block(BlockPos::new(x, y, z), block::WATER);
            }
        }
    }
}

#[test]
fn a_frog_paddles_more_gently_on_a_swim_than_in_pursuit() {
    let (_dir, mut game) = arena();
    fill_pool(&mut game);
    let slot = fresh(&mut game, [8.5, 77.2, 8.5]);
    game.entities.mob_mut(slot).pitch = -40.;
    game.tick_entities();
    assert_eq!(game.entities.mob(slot).pitch, 0.);
    for _ in 0..100 {
        game.tick_entities();
        let mob = game.entities.mob(slot);
        if let Some(at) = mob.path_target()
            && game.world.block(at).data().fluid.is_water()
        {
            let step = Step {
                point: mob.pos,
                speed: 1.,
            };
            assert_eq!(game.frog_step(slot, Some(step)).unwrap().speed, 0.75);
            for (x, pace) in [(21, 1.5), (22, 1.)] {
                game.entities
                    .mob_mut(slot)
                    .retarget_path(BlockPos::new(x, 80, 8));
                assert_eq!(game.frog_step(slot, Some(step)).unwrap().speed, pace);
            }
            game.entities.mob_mut(slot).retarget_path(at);
            begin(game.entities.mob_mut(slot), Act::Idle, 0);
            assert_eq!(game.frog_step(slot, Some(step)).unwrap().speed, 1.);
            return;
        }
    }
    panic!("no swimming route");
}

#[test]
fn hunting_and_swimming_frogs_match_vanilla() {
    let (Some(hunts), Some(pool)) = (recording("frog-hunt"), recording("frog-pool")) else {
        return;
    };
    let (_dir, mut game) = arena();
    let mut meal = Sample::default();
    let mut eaten = BTreeMap::<u32, u32>::new();
    for line in hunts.lines().filter(|l| l.starts_with("hunt slime1 ")) {
        let f: Vec<_> = line.split(' ').collect();
        eaten.insert(f[2].parse().unwrap(), f[3].parse().unwrap());
    }
    for &reference in eaten.values() {
        let frog = fresh(&mut game, CENTRE);
        let slime = Compound::new().with("Size", 0_i32).with("NoAI", true);
        let slime = game
            .summon("minecraft:slime", [12.5, 80., 8.5], slime)
            .unwrap();
        let ticks = (1..=1200)
            .find(|_| {
                run(&mut game, frog);
                game.entities.mob(slime).health <= 0.
            })
            .expect("the frog ate");
        meal.record(f64::from(ticks), f64::from(reference));
    }
    meal.compare("ticks to a meal", 4., 40.);

    fill_pool(&mut game);
    #[derive(Default)]
    struct Swim {
        wet: u32,
        first: Option<u32>,
        last: Option<[f64; 3]>,
        distance: f64,
        height: f64,
        legs: u32,
    }

    impl Swim {
        fn sample(&mut self, t: u32, at: [f64; 3], wet: bool, grounded: bool) {
            if wet {
                self.wet += 1;
                self.height += at[1];
                if let Some(last) = self.last.replace(at) {
                    self.distance += flat(last, at);
                    self.legs += 1;
                }
            } else {
                self.last = None;
                if grounded {
                    self.first.get_or_insert(t);
                }
            }
        }
    }

    let mut seeds = BTreeMap::<u32, Swim>::new();
    for line in pool.lines() {
        let f: Vec<_> = line.split(' ').collect();
        let seed = f[1].parse().unwrap();
        let tick: u32 = f[2].parse().unwrap();
        if !tick.is_multiple_of(10) {
            continue;
        }
        seeds
            .entry(seed)
            .or_default()
            .sample(tick, xyz(f[3]), f[4] == "true", f[5] == "true");
    }
    let mut wet = Sample::default();
    let mut ashore = Sample::default();
    let mut stride = Sample::default();
    let mut height = Sample::default();
    for theirs in seeds.into_values() {
        let slot = fresh(&mut game, [8.5, 77.2, 8.5]);
        let mut ours = Swim::default();
        for t in 1..=600_u32 {
            run(&mut game, slot);
            if t % 10 == 0 {
                let frog = game.entities.mob(slot);
                ours.sample(
                    t,
                    frog.pos,
                    frog.travel_fluid(&game.world).is_some(),
                    frog.on_ground,
                );
            }
        }
        wet.record(f64::from(ours.wet) / 60., f64::from(theirs.wet) / 60.);
        ashore.record(
            f64::from(ours.first.unwrap_or(600)),
            f64::from(theirs.first.unwrap_or(600)),
        );
        stride.record(
            ours.distance / f64::from(ours.legs),
            theirs.distance / f64::from(theirs.legs),
        );
        height.record(
            ours.height / f64::from(ours.wet),
            theirs.height / f64::from(theirs.wet),
        );
    }
    stride.compare("blocks swum in ten ticks", 0., 0.1);
    height.compare("height while swimming", 0., 0.15);
    ashore.compare("ticks to leave the water", 20., 120.);
    wet.compare("share of time in water", 0.03, 0.2);
}

#[test]
fn either_parent_strolls_on_land_after_courtship() {
    let (_dir, mut game) = arena();
    for x in 12..=16 {
        for z in 5..=11 {
            game.world.set_block(BlockPos::new(x, 79, z), block::WATER);
        }
    }
    let mut seen = [false; 2];
    for _ in 0..12 {
        game.entities.remove_where(|_, _| true);
        let pair = [[5.5, 80., 8.5], CENTRE].map(|at| summon(&mut game, NAME, at));
        game.tick_entities();
        for slot in pair {
            game.entities.mob_mut(slot).goals.set_in_love(600);
        }
        for _ in 0..140 {
            game.tick_entities();
            if let Some(i) = pair
                .iter()
                .position(|&s| frog::carries_eggs(game.entities.mob(s)))
            {
                let parent = game.entities.mob(pair[i]);
                assert_eq!(act(parent), Act::Stroll);
                if let Some(to) = parent.path_target() {
                    assert_eq!(to.y, 80);
                    seen[i] = true;
                    break;
                }
            }
        }
    }
    assert_eq!(seen, [true; 2]);
}

#[test]
fn courting_frogs_leave_spawn_when_vanilla_does() {
    let Some(text) = recording("frog-breed") else {
        return;
    };
    let (_dir, mut game) = arena();
    for x in 12..=16 {
        for z in 5..=11 {
            game.world.set_block(BlockPos::new(x, 79, z), block::WATER);
        }
    }
    let mut seeds = BTreeMap::<u32, (f64, f64)>::new();
    for line in text.lines() {
        let f: Vec<_> = line.split(' ').collect();
        if f[0] == "breed" {
            let entry = seeds.entry(f[1].parse().unwrap()).or_insert((0., 1200.));
            if entry.0 == 0. && f[3].contains("true") {
                entry.0 = f[2].parse().unwrap();
            }
        } else if f[0] == "laid" {
            seeds.get_mut(&f[1].parse::<u32>().unwrap()).unwrap().1 = f[2].parse().unwrap();
        }
    }
    let mut carried = Sample::default();
    let mut laid = Sample::default();
    for (conceived, spawned) in seeds.into_values() {
        game.entities.remove_where(|_, _| true);
        let pair = [[5.5, 80., 8.5], [8.5, 80., 8.5]].map(|at| summon(&mut game, NAME, at));
        for slot in pair {
            run(&mut game, slot);
            game.entities.mob_mut(slot).goals.set_in_love(600);
        }
        let (mut eggs, mut done) = (0., 1200.);
        for t in 1..=1200 {
            for slot in pair {
                run(&mut game, slot);
            }
            if eggs == 0.
                && pair
                    .iter()
                    .any(|&s| frog::carries_eggs(game.entities.mob(s)))
            {
                eggs = f64::from(t);
            }
            let spawn = (11..=17)
                .flat_map(|x| (4..=12).map(move |z| BlockPos::new(x, 80, z)))
                .find(|&at| game.world.block(at) == block::FROGSPAWN);
            if let Some(at) = spawn {
                game.world.set_block(at, block::AIR);
                done = f64::from(t);
                break;
            }
        }
        assert!(eggs > 0., "neither frog conceived");
        carried.record(eggs, conceived);
        laid.record(done, spawned);
    }
    carried.compare("ticks to conceive", 5., 25.);
    laid.compare("ticks to lay", 30., 200.);
}

#[test]
fn frogspawn_scatters_tadpoles_inside_its_block() {
    let (_dir, mut game) = arena();
    game.hatch(BlockPos::new(8, 80, 8), "minecraft:tadpole", 5, None);
    let slots: Vec<_> = game.entities.mob_slots().collect();
    assert_eq!(slots.len(), 5);
    for slot in slots {
        let mob = game.entities.mob(slot);
        assert_eq!(mob.type_id.name(), "minecraft:tadpole");
        assert_eq!(mob.pos[1], 79.5);
        assert!([0, 2].iter().all(|&i| (8.2..=8.8).contains(&mob.pos[i])));
        assert!(mob.excluded_from_spawn_caps());
    }
}

#[test]
fn a_tempted_frog_stops_short_of_the_player() {
    let (_dir, mut game) = arena();
    let _packets = join_probe(&mut game, [16.5, 80., 8.5]);
    game.players[0].inventory.set_slot(
        crate::inventory::HOTBAR.start,
        crate::loot::farm_stack("slime_ball", 1),
    );
    let slot = fresh(&mut game, CENTRE);
    for _ in 0..400 {
        run(&mut game, slot);
    }
    let gap = flat(game.entities.mob(slot).pos, [16.5, 80., 8.5]);
    assert!((2.4..2.5).contains(&gap), "{gap}");
}

/// Whether `kind`'s egg, used on an adult, brings a young one.
fn hatch(game: &mut Game, kind: &str) -> Option<Slot> {
    // An interaction can seat the player instead of hatching the egg.
    game.dismount(0);
    game.players[0].awaiting_teleport = None;
    game.players[0].position = CENTRE;
    game.entities.remove_where(|_, _| true);
    let name = format!("minecraft:{kind}");
    let slot = game.summon(&name, CENTRE, Compound::new()).unwrap();
    game.entities.mob_mut(slot).age = 0;
    let id = game.entities.mob(slot).id;
    game.players[0].tracking.insert(id);
    let hand = crate::inventory::HOTBAR.start;
    let egg = crate::loot::farm_stack(&format!("{kind}_spawn_egg"), 3);
    game.players[0].inventory.set_slot(hand, egg);
    game.interact_mob(0, id, Hand::Main);
    let around = game.entities.mob(slot).bbox();
    let mut young = None;
    game.entities.visit_sections(&around, |other| {
        if other.is_mob() && game.entities.mob(other).age < 0 {
            young = Some(other);
        }
    });
    let left = game.players[0].inventory.slot(hand).count();
    if young.is_some() {
        assert_eq!(left, 2, "{kind}");
    }
    game.close_open_container(0, false);
    young
}

#[test]
fn shore_foals_match_their_eggs() {
    let Some(text) = super::super::aquatic::tests::shore() else {
        return;
    };
    let (_dir, mut game) = arena();
    rule(&mut game, "minecraft:spawn_mobs", false);
    let _packets = join_probe(&mut game, CENTRE);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    let mut checked = 0;
    for row in text.lines().filter(|l| l.starts_with("foal ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let slot = hatch(&mut game, f[1]).unwrap();
        let foal = game.entities.mob(slot);
        assert_eq!(foal.type_id.name(), format!("minecraft:{}", f[2]));
        assert_eq!(foal.age, f[4].parse::<i32>().unwrap());
        for (size, reference) in foal.dimensions().into_iter().zip(&f[5..]) {
            assert_eq!(size as f32, reference.parse::<f32>().unwrap(), "{row}");
        }
        checked += 1;
    }
    assert_eq!(checked, 3);
}

#[test]
fn only_kinds_with_a_young_form_take_their_own_egg() {
    let (_dir, mut game) = arena();
    let _packets = join_probe(&mut game, CENTRE);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    rule(&mut game, "minecraft:spawn_mobs", false);
    assert!(hatch(&mut game, "frog").is_none());
    for kind in ["turtle", "mule", "skeleton_horse", "zombie_horse"] {
        assert!(hatch(&mut game, kind).is_some(), "{kind}");
    }
    let Some(text) = recording("sea-life-feeding") else {
        return;
    };
    let mut checks = 0;
    for f in text.lines().map(|l| l.split(' ').collect::<Vec<_>>()) {
        let known = |name: &str| {
            glowberry_data::EntityTypeId::from_name(&format!("minecraft:{name}"))
                .is_some_and(|id| game.world.mob_registry().get(id).is_some())
        };
        if f[0] == "egg" && known(f[1]) {
            checks += 1;
            assert_eq!(
                hatch(&mut game, f[1]).is_some(),
                f[4] == "[young]",
                "{}",
                f[1]
            );
        }
    }
    assert!(checks > 50, "{checks}");
}

#[test]
fn a_tadpole_loaded_on_its_last_tick_turns_into_a_frog() {
    let (_dir, mut game) = arena();
    for age in [23_999, 24_000] {
        game.entities.remove_where(|_, _| true);
        let nbt = Compound::new().with("Age", age);
        let slot = game.summon("minecraft:tadpole", CENTRE, nbt).unwrap();
        let area = game.entities.mob(slot).bbox();
        run(&mut game, slot);
        game.sweep_entities();
        let mut kinds = Vec::new();
        game.entities.visit_sections(&area, |other| {
            kinds.push(game.entities.mob(other).type_id.name());
        });
        assert_eq!(kinds, ["minecraft:frog"], "Age {age}");
    }
}
