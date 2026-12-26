//! Which way mobs go round, over and through water and lava, and which of them
//! float, against the river probe.
use std::{collections::BTreeMap, path::Path};

use glowberry_data::block as blocks;

use super::{
    streams::{files, numbers},
    surface::Mismatches,
    *,
};
use crate::{
    entity::{
        Slot,
        mob::{
            Mob, MobType,
            navigation::{SearchScratch, Surface},
        },
    },
    rng::Rng,
};

/// A world with nothing in it where the probe's scenes go.
fn river_game() -> (TestWorld, Game) {
    let (dir, mut game, _packets) = joined_game();
    for x in -1..=2 {
        for z in -1..=1 {
            game.world.add_test_chunk(ChunkPos { x, z }, 0);
        }
    }
    for player in &mut game.players {
        player.position = [16.0, 160.0, 40.0];
        player.game_mode = GameMode::Creative;
    }
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    (dir, game)
}

/// Lays the scene a row describes, if it does.
fn lay(game: &mut Game, fields: &[&str]) -> bool {
    let ["fill", rest @ ..] = fields else {
        return false;
    };
    let [x0, y0, z0, x1, y1, z1, id] = numbers::<7>(rest).map(|v| v as i32);
    let state = BlockState::from_id(id as u16).unwrap();
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                game.world.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
    true
}

const SAFE: &str = ",Invulnerable:1b";

/// Summons a mob named as the probe names it, with its young called `young_`.
fn enlist(game: &mut Game, name: &str, at: [f64; 3], more: &str) -> Option<Slot> {
    let kind = name.strip_prefix("young_");
    let size = i32::from(kind.is_none());
    let id = format!("minecraft:{}", kind.unwrap_or(name));
    let data = commands::saved_compound(&format!("{{Size:{size}{more}}}")).unwrap();
    let slot = game.summon(&id, at, data).ok()?;
    if !slot.is_mob() {
        return None;
    }
    let mob = game.entities.mob_mut(slot);
    // A small cube is no child.
    if kind.is_some_and(|kind| !kind.ends_with("cube") && kind != "slime") {
        mob.set_age(-24000);
    }
    Some(slot)
}

/// Runs the world for as long as a mob lives, with `pin` to put it back in its
/// place after every tick.
fn hold(game: &mut Game, slot: Slot, ticks: usize, mut pin: impl FnMut(&mut Mob)) {
    let id = game.entities.identity(slot).0;
    for _ in 0..ticks {
        game.tick_entities();
        let Some(slot) = game.entities.by_id(id) else {
            break;
        };
        let mob = game.entities.mob_mut(slot);
        let before = mob.pos;
        pin(mob);
        game.entities.refile(slot, before);
    }
    game.entities.remove_where(|_, _| true);
}

/// The air and health of a mob held under water, tick by tick.
fn breathe(game: &mut Game, name: &str, ticks: usize) -> Option<Vec<[f32; 2]>> {
    let at = [20.5, 105.0, 8.5];
    // A warden with nobody about would dig back down.
    let stays = ",Brain:{memories:{\"minecraft:dig_cooldown\":{ttl:1200L,value:{}}}}";
    let slot = enlist(game, name, at, stays)?;
    let mut rows = Vec::new();
    hold(game, slot, ticks, |mob| {
        (mob.pos, mob.vel) = (at, [0.0; 3]);
        rows.push([f32::from(mob.air), mob.health]);
    });
    Some(rows)
}

/// A mob to plan with, out of the world.
fn recruit(game: &mut Game, name: &str) -> Option<Mob> {
    let slot = enlist(game, name, [20.5, 200.0, 8.5], SAFE)?;
    let mob = game.entities.mob(slot).clone();
    game.entities.remove_where(|_, _| true);
    Some(mob)
}

/// Stone up to y 104 with a trench dug from z `head` southwards.
fn dig(game: &mut Game, [x0, x1]: [i32; 2], depth: i32, head: i32, fluid: BlockState) {
    for x in 2..=38 {
        for z in -10..=26 {
            for y in 99..108 {
                let wet = (x0..=x1).contains(&x) && z >= head && (104 - depth..104).contains(&y);
                let state = match y {
                    _ if wet => fluid,
                    ..104 => blocks::STONE,
                    _ => blocks::AIR,
                };
                game.world.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
}

#[test]
fn land_mobs_go_round_water_unless_it_is_too_far() {
    let (_dir, mut game) = river_game();
    let mut finder = SearchScratch::default();
    // Those that float mind the water less, so they wade sooner. It costs a
    // chicken nothing.
    for (name, near, far) in [
        ("zombie", 5, -10),
        ("villager", 5, -10),
        ("cow", 5, 2),
        ("chicken", 6, 5),
    ] {
        for (fluid, head, wades) in [
            (blocks::WATER, near, false),
            (blocks::WATER, far, true),
            (blocks::LAVA, far, false),
        ] {
            dig(&mut game, [12, 13], 1, head, fluid);
            let mut mob = recruit(&mut game, name).unwrap();
            mob.pos = [9.5, 104.0, 8.5];
            mob.on_ground = true;
            let route = mob.plan(&game.world, &mut finder, BlockPos::new(15, 104, 8));
            assert_eq!(
                route.iter().any(|at| at.y == 103),
                wades,
                "{name} {fluid:?} from {head}: {route:?}"
            );
        }
    }
    game.shutdown();
}

#[test]
fn some_mobs_float_and_the_rest_sink() {
    let (_dir, mut game) = river_game();
    dig(&mut game, [3, 37], 4, -9, blocks::WATER);
    for (name, floats) in [
        ("cow", true),
        ("creeper", true),
        ("villager", true),
        ("zombie", false),
        ("skeleton", false),
        ("iron_golem", false),
    ] {
        let heights = float(&mut game, name, 1, "still_4").unwrap();
        let end = *heights.last().unwrap();
        assert_eq!(end > -1.0, floats, "{name} ends at {end}");
        assert!(floats || end == -4.0, "{name} ends at {end}");
    }
    game.shutdown();
}

/// From the `breath` part of the river probe.
#[test]
fn only_what_vanilla_drowns_runs_out_of_air() {
    let (_dir, mut game) = river_game();
    for (x, z) in (17..=24).flat_map(|x| (5..=12).map(move |z| (x, z))) {
        for y in 104..114 {
            game.world.set_block(BlockPos::new(x, y, z), blocks::WATER);
        }
    }
    let mut lasts = |name: &str| {
        let rows = breathe(&mut game, name, 325).unwrap();
        let [first, last] = [rows[0], rows[rows.len() - 1]];
        assert_eq!(first[1] == last[1], last[0] > 0.0, "{name}: {last:?}");
        first[1] == last[1]
    };
    for name in ["pig", "creeper", "villager", "happy_ghast", "warden"] {
        assert!(!lasts(name), "{name} breathes under water");
    }
    for name in [
        "skeleton",
        "stray",
        "wither_skeleton",
        "bogged",
        "parched",
        "skeleton_horse",
        "zoglin",
        "phantom",
        "copper_golem",
        "iron_golem",
        "young_happy_ghast",
        "zombie",
        "turtle",
        "guardian",
    ] {
        assert!(lasts(name), "{name} drowned");
    }
    game.shutdown();
}

#[test]
fn a_frog_treats_the_air_over_a_lily_pad_as_open() {
    let (_dir, mut game) = river_game();
    dig(&mut game, [10, 20], 2, 0, blocks::WATER);
    let pad = BlockPos::new(15, 104, 8);
    game.world.set_block(pad, blocks::LILY_PAD);
    let above = BlockPos::new(15, 105, 8);
    let mut finder = SearchScratch::default();
    let mut look = |name| {
        let mob = recruit(&mut game, name).unwrap();
        mob.look(&game.world, &mut finder, above).unwrap().0
    };
    assert_eq!(look("frog"), Surface::Air);
    assert_ne!(look("turtle"), Surface::Air);
    game.shutdown();
}

/// Record with `tools/fluid-probe/RiverProbe.java`, one part or all of them.
#[test]
fn rivers_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_RIVER_TRACE") else {
        return;
    };
    let results: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = files(Path::new(&path), "rivers.txt")
            .into_iter()
            .map(|file| scope.spawn(move || replay(&std::fs::read_to_string(file).unwrap())))
            .collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    let checked: usize = results.iter().map(|(checked, _)| checked).sum();
    assert!(checked > 0, "an empty trace");
    let mut agreed = true;
    for (group, (count, first)) in results.iter().flat_map(|(_, wrong)| &wrong.0) {
        agreed = false;
        eprintln!("{group}: {count}, first {first}");
    }
    assert!(agreed, "of {checked}");
}

fn replay(trace: &str) -> (usize, Mismatches) {
    let (_dir, mut game) = river_game();
    let mut wrong = Mismatches::default();
    let mut checked = 0;
    let mut finder = SearchScratch::default();
    let mut mobs = HashMap::new();
    let (mut scene, mut trip) = ("", "");
    // Heights and arrivals, vanilla's then ours, for each kind in a scene.
    let mut runs: BTreeMap<String, [Vec<[f64; 2]>; 2]> = BTreeMap::new();
    let mut cut_short: BTreeMap<&str, usize> = BTreeMap::new();
    let mut lines = trace.lines().peekable();
    while let Some(row) = lines.next() {
        let fields: Vec<_> = row.split(' ').collect();
        match fields[..] {
            ["scene", name] => scene = name,
            ["trip", ..] => trip = row,
            ["cost", name, floats, walks, step, range, ref costs @ ..] => {
                let Some(mob) = recruit(&mut game, name) else {
                    continue;
                };
                let Some(ground) = mob.ty.navigation.ground() else {
                    continue;
                };
                checked += 1;
                // Ours plans over land, which vanilla's never does (#254). A wither
                // has no use for a route here, and vanilla's plans as a flier.
                let known = ["zombie_nautilus", "wither"].contains(&name);
                wrong.check(
                    format!("walks {name}"),
                    known != (walks == "walks=true"),
                    || row.into(),
                );
                let mut ours = format!(
                    "floats={} step={:?} range={:?}",
                    mob.ty.navigation.floats(),
                    mob.step_height() as f32,
                    mob.follow_range()
                );
                let mut theirs = format!("{floats} {step} {range}");
                for (name, surface, usual) in SURFACES {
                    let cost = costs
                        .iter()
                        .find_map(|cost| cost.strip_prefix(name)?.strip_prefix('='))
                        .map_or(usual, |cost| cost.parse().unwrap());
                    ours += &format!(" {name}={}", ground.costs.of(surface));
                    theirs += &format!(" {name}={cost}");
                }
                wrong.check(format!("cost {name}"), ours == theirs, || {
                    format!("\n    {theirs}\n    {ours}")
                });
            }
            ["room", name, x, y, z, surface, ref ways @ ..] => {
                let mob = mobs.entry(name).or_insert_with(|| recruit(&mut game, name));
                let mob = mob.as_mut().unwrap();
                mob.pos = [5.5, 104.0, 5.5];
                let [x, y, z] = numbers(&[x, y, z]).map(|v| v as i32);
                let (ours, edges) = mob
                    .look(&game.world, &mut finder, BlockPos::new(x, y, z))
                    .unwrap();
                checked += 1;
                let ours = match ours {
                    Surface::Air => "open",
                    Surface::Ground => "walkable",
                    Surface::Solid => "blocked",
                    ours => {
                        SURFACES
                            .iter()
                            .find(|(_, surface, _)| *surface == ours)
                            .unwrap()
                            .0
                    }
                };
                wrong.check(
                    format!("room {name} {surface} {ours}"),
                    ours == surface,
                    || format!("{scene} {row}"),
                );
                if !ways.is_empty() {
                    let ours: Vec<_> = edges
                        .iter()
                        .map(|(at, cost)| format!("{},{},{},{cost:?}", at.x, at.y, at.z))
                        .collect();
                    let known = KNOWN.contains(&(scene, &format!("{name} {x} {y} {z}")));
                    wrong.check(format!("ways {name}"), ours == ways || known, || {
                        format!("{scene} {row}\n    {}", ours.join(" "))
                    });
                }
            }
            ["path", name, _, ref nodes @ ..] => {
                let Some(mob) = mobs
                    .entry(name)
                    .or_insert_with(|| recruit(&mut game, name))
                    .as_mut()
                    // Vanilla's wither plans as a flier.
                    .filter(|mob| walks(mob.ty))
                else {
                    continue;
                };
                let nodes = nodes.first().copied().unwrap_or_default();
                let [x, y, z, tx, ty, tz] = numbers(&trip.split(' ').collect::<Vec<_>>()[1..]);
                mob.pos = [x, y, z];
                mob.on_ground = game
                    .world
                    .block(crate::entity::mob::block_at([x, y - 0.01, z]))
                    .data()
                    .is_solid();
                let to = BlockPos::new(tx as i32, ty as i32, tz as i32);
                let ours: Vec<_> = mob
                    .plan(&game.world, &mut finder, to)
                    .iter()
                    .map(|at| format!("{},{},{}", at.x, at.y, at.z))
                    .collect();
                let ours = ours.join(";");
                checked += 1;
                // Ours has no route where vanilla's ends in the cell it starts in.
                let agrees = ours == nodes
                    || ours.is_empty() && !nodes.contains(';')
                    || KNOWN.contains(&(scene, &format!("{name} {x} {y} {z}")));
                wrong.check(format!("route {name}"), agrees, || {
                    format!("{scene} {trip}\n    {nodes}\n    {ours}")
                });
            }
            ["float", name, _, ref heights @ ..] if heights.len() < 100 => {
                checked += 1;
                *cut_short.entry(name).or_default() += 1;
                wrong.check(format!("float {name}"), LEAVERS.contains(&name), || {
                    format!("{scene} {row}")
                });
            }
            ["float", name, seed, ref heights @ ..] => {
                let Some(ours) = float(&mut game, name, seed.parse().unwrap(), scene) else {
                    continue;
                };
                let theirs = heights
                    .iter()
                    .map(|height| height.trim_end_matches('g').parse().unwrap());
                let sides = runs.entry(format!("{scene} {name}")).or_default();
                sides[0].push(float_means(theirs));
                sides[1].push(float_means(ours.into_iter()));
            }
            ["breath", name, ref rows @ ..] if !RESTLESS.contains(&name) => {
                let Some(ours) = breathe(&mut game, name, rows.len()) else {
                    continue;
                };
                checked += 1;
                // One that dies or turns into something else is gone after its last row.
                let lasted = rows.len() - usize::from(rows.len() < 440);
                let theirs = rows[..lasted].iter().map(|row| {
                    let (air, health) = row.split_once(',').unwrap();
                    [air, health].map(|value| value.parse::<f32>().unwrap())
                });
                let apart = (1..)
                    .zip(ours.into_iter().zip(theirs))
                    .find(|(_, (ours, theirs))| {
                        // The dead have no use for air.
                        ours[1] != theirs[1] || theirs[1] > 0.0 && ours[0] != theirs[0]
                    });
                wrong.check(format!("breath {name}"), apart.is_none(), || {
                    format!("tick, then air and health, ours first: {apart:?}")
                });
            }
            ["cross", name, seed] => {
                let width: f64 = scene.split('_').nth(2).unwrap().parse().unwrap();
                let theirs = std::iter::from_fn(|| lines.next_if(|line| line.starts_with("at ")))
                    .map(|line| numbers(&line.split(' ').collect::<Vec<_>>()[1..]))
                    .collect::<Vec<_>>();
                let ours = cross(&mut game, name, seed.parse().unwrap(), width);
                let sides = runs.entry(format!("{scene} {name}")).or_default();
                sides[0].push(cross_means(&theirs, width));
                sides[1].push(cross_means(&ours, width));
            }
            _ => {
                lay(&mut game, &fields);
            }
        }
    }
    if !cut_short.is_empty() {
        eprintln!("left out, gone before the end of their run: {cut_short:?}");
    }
    for (group, sides) in runs {
        for (i, what) in ["first", "second"].into_iter().enumerate() {
            let [theirs, ours] =
                [&sides[0], &sides[1]].map(|runs| spread(runs.iter().map(|run| run[i])));
            checked += 1;
            // Paddling is chance, so the seeds have to agree on average.
            let within = 0.02 + 4.0 * theirs[1].hypot(ours[1]);
            wrong.check(
                format!("{group} {what}"),
                (theirs[0] - ours[0]).abs() < within,
                || format!("{theirs:.3?} {ours:.3?}"),
            );
        }
    }
    game.shutdown();
    (checked, wrong)
}

/// The surfaces a probe names differently, and what they usually cost.
const SURFACES: [(&str, Surface, f32); 21] = [
    ("powder_snow", Surface::Powder, -1.0),
    ("on_top_of_powder_snow", Surface::AbovePowder, 0.0),
    ("fence", Surface::Fence, -1.0),
    ("lava", Surface::Lava, -1.0),
    ("water", Surface::Water, 8.0),
    ("water_border", Surface::WaterEdge, 8.0),
    ("rail", Surface::Rail, 0.0),
    ("unpassable_rail", Surface::UnusableRail, -1.0),
    ("fire_in_neighbor", Surface::FireEdge, 8.0),
    ("fire", Surface::Burning, 16.0),
    ("damaging_in_neighbor", Surface::HarmfulEdge, 8.0),
    ("damaging", Surface::Harmful, -1.0),
    ("door_open", Surface::OpenDoor, 0.0),
    ("door_wood_closed", Surface::ClosedDoor, -1.0),
    ("leaves", Surface::Leaves, -1.0),
    ("sticky", Surface::Honey, 8.0),
    ("avoid_in_air", Surface::Cocoa, 0.0),
    ("damage_cautious", Surface::Caution, 0.0),
    ("drop_down", Surface::Trapdoor, 0.0),
    ("on_top_of_drop_down", Surface::AboveTrapdoor, 0.0),
    ("big_mobs_close_to_danger", Surface::NearDanger, 4.0),
];

/// The only place in both recordings where ours differs: a blaze that picks the
/// other of two routes just as good.
const KNOWN: [(&str, &str); 1] = [("ponds59", "blaze 32.5 104 8.5")];

/// Gone from vanilla's recording before a run ends: a warden with nobody about
/// digs back down, and a silverfish hides in the stone.
const LEAVERS: [&str; 2] = ["warden", "silverfish"];

/// Not compared under water: an enderman teleports out between ticks, a witch
/// drinks a potion, and a bee takes harm a tick later than vanilla's.
const RESTLESS: [&str; 4] = ["enderman", "witch", "bee", "young_bee"];

/// Swimmers and fliers plan and move in ways of their own.
fn walks(ty: &MobType) -> bool {
    ty.navigation.ground().is_some()
        && ty.hooks.flight.is_none()
        && ty.hooks.swimmer.is_none()
        && !ty.hooks.aquatic_hunter
}

/// The mean and its standard error.
fn spread(values: impl Iterator<Item = f64> + Clone) -> [f64; 2] {
    let count = values.clone().count() as f64;
    let mean = values.clone().sum::<f64>() / count;
    let variance = values.map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1.0);
    [mean, (variance / count).sqrt()]
}

/// How high it is over the first 20 ticks and once it has settled.
fn float_means(heights: impl Iterator<Item = f64>) -> [f64; 2] {
    let heights: Vec<_> = heights.collect();
    [&heights[..20], &heights[40..]].map(|part| part.iter().sum::<f64>() / part.len() as f64)
}

/// When it is across and how high it is on the way.
fn cross_means(at: &[[f64; 3]], width: f64) -> [f64; 2] {
    let across = at.iter().position(|at| at[0] > 13.0 + width);
    let over: Vec<_> = at
        .iter()
        .filter(|at| (12.0..=12.0 + width).contains(&at[0]))
        .map(|at| at[1] - 104.0)
        .collect();
    [
        across.unwrap_or(at.len()) as f64,
        over.iter().sum::<f64>() / over.len().max(1) as f64,
    ]
}

/// The heights of a mob held in the middle of a pool, with its own goals.
fn float(game: &mut Game, name: &str, seed: u64, scene: &str) -> Option<Vec<f64>> {
    let depth: f64 = scene.rsplit('_').next()?.parse().ok()?;
    let start = [20.5, 104.0 - depth, 9.5];
    let slot = enlist(game, name, start, SAFE)?;
    if !walks(game.entities.mob(slot).ty) {
        // They swim and fly in ways of their own.
        game.entities.remove_where(|_, _| true);
        return None;
    }
    game.rng = Rng::seeded(seed);
    let mut heights = Vec::new();
    hold(game, slot, 100, |mob| {
        (mob.pos[0], mob.pos[2]) = (start[0], start[2]);
        (mob.vel[0], mob.vel[2]) = (0.0, 0.0);
        heights.push(mob.pos[1] - 104.0);
    });
    Some(heights)
}

/// Where a mob without goals is on its way over a river.
fn cross(game: &mut Game, name: &str, seed: u64, width: f64) -> Vec<[f64; 3]> {
    let mut mob = recruit(game, name).unwrap();
    let mut finder = SearchScratch::default();
    let mut rng = Rng::seeded(seed);
    mob.pos = [9.5, 104.0, 8.5];
    mob.on_ground = true;
    let far = BlockPos::new((15.0 + width) as i32, 104, 8);
    (0..160)
        .map(|_| {
            if !mob.has_path() && mob.pos[0] < 12.5 + width {
                mob.plan(&game.world, &mut finder, far);
            }
            let step = mob.follow_path(&game.world, 1.0);
            mob.tick(&game.world, None, step, &mut rng);
            mob.pos
        })
        .collect()
}
