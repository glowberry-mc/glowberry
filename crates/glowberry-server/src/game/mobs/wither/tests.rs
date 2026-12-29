use super::super::village::tests::{reload, setup as village};
use super::*;
use crate::block::flags;
use crate::game::entity_chunks::tests::{TestWorld, join_probe, load};
use glowberry_anvil::Difficulty;
use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::block;

fn arrow_hit(game: &mut Game, slot: Slot) -> bool {
    let arrow = game
        .summon(
            "minecraft:arrow",
            game.entities.mob(slot).pos,
            Compound::new(),
        )
        .unwrap();
    let attack = HitSource {
        direct: Some(game.entities.arrow(arrow).id),
        ..Default::default()
    };
    game.damage_mob_from(slot, 8., "minecraft:arrow", attack, 0, false)
}

fn launch_skull(game: &mut Game, boss: Slot) -> Slot {
    let owner = game.entities.mob(boss);
    let shot = game.launch_fireball(
        (owner.id, owner.uuid.as_u128()),
        [11.5, 100.4, 8.5],
        [1., 0., 0.],
        Some(crate::entity::fireball::Blast::Skull { blue: false }),
    );
    game.entities.fireball_mut(shot).velocity[0] = 1.;
    shot
}

#[test]
fn skulls_at_the_world_floor_can_complete_a_wither() {
    let (_dir, mut game) = setup();
    let floor = game.world.min_y();
    for (z, dy, dz) in [(4, 0, 1), (10, 1, 0)] {
        let at = |x, row| BlockPos::new(x, floor + row * dy, z + row * dz);
        for x in 7..=9 {
            game.world.set_block(at(x, 0), block::WITHER_SKELETON_SKULL);
            game.world.set_block(at(x, 1), block::SOUL_SAND);
            game.world
                .set_block(at(x, 2), if x == 8 { block::SOUL_SOIL } else { block::AIR });
        }
        let before = game.entities.len();
        game.build_wither(at(9, 0));
        assert_eq!(game.entities.len(), before + 1);
    }
}

#[test]
fn wither_matches_vanilla() {
    let Ok(file) = std::env::var("GLOWBERRY_WITHER_TRACE") else {
        return;
    };

    let (_dir, mut game) = setup();
    let mut boss = None;
    let mut samples = 0;
    let mut speeds = Vec::new();
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let row = line.split_whitespace().collect::<Vec<_>>();
        match row.as_slice() {
            ["build", plot, count] => {
                game.world.set_difficulty(if *plot == "peaceful" {
                    Difficulty::Peaceful
                } else {
                    Difficulty::Normal
                });
                for x in 6..=10 {
                    for z in 6..=10 {
                        for y in 80..=82 {
                            game.world.set_block(BlockPos::new(x, y, z), block::AIR);
                        }
                    }
                }
                game.world.set_block(BlockPos::new(8, 79, 8), block::STONE);
                let at = |side, height| match *plot {
                    "flat" => BlockPos::new(8 + side, 81, 8 + height),
                    "flat_z" => BlockPos::new(8 + height, 81, 8 + side),
                    "vertical_x" => BlockPos::new(8 + height, 81 + side, 8),
                    "vertical" => BlockPos::new(8, 81 + side, 8 + height),
                    "inverted" => BlockPos::new(8 + side, 81 - height, 8),
                    "z" => BlockPos::new(8, 81 + height, 8 + side),
                    _ => BlockPos::new(8 + side, 81 + height, 8),
                };
                game.world.set_block(at(0, -1), block::SOUL_SOIL);
                if *plot == "blocked" {
                    game.world.set_block(at(-1, -1), block::STONE);
                }
                let before = game.entities.len();
                for i in -1..=1 {
                    game.world.set_block(at(i, 0), block::SOUL_SAND);
                    if i == 0 && *plot == "missing" {
                        continue;
                    }
                    let mut level = blocks!(game);
                    let skull = if *plot == "wall" && i != 1 {
                        block::WITHER_SKELETON_WALL_SKULL
                    } else {
                        block::WITHER_SKELETON_SKULL
                    };
                    let pos = at(i, 1);
                    level.set_block(pos, skull, flags::DEFAULT);
                    if i == 1 {
                        (level.behaviour(skull).after_place)(&mut level, pos, skull);
                    }
                    let effects = level.effects;
                    game.apply_effects(effects);
                }
                assert_eq!(
                    game.entities.len() - before,
                    count.parse::<usize>().unwrap(),
                    "{line}"
                );
                boss = (*count == "1").then(|| game.entities.at(before));
            }
            ["spawn", x, y, z, yaw, hp] => {
                let mob = game.entities.mob(boss.unwrap());
                assert_eq!(mob.type_id.name(), wither::NAME);
                assert_eq!(mob.pos, [x, y, z].map(|v| v.parse::<f64>().unwrap()));
                assert_eq!(mob.yaw, yaw.parse::<f32>().unwrap());
                assert_eq!(mob.health, hp.parse::<f32>().unwrap());
            }
            ["charge", tick, left, hp, y] => {
                let slot = boss.unwrap();
                let t = tick.parse::<u32>().unwrap();
                // Restart after a healing tick. Entity age starts again on load.
                if t == 101 {
                    reload(&mut game, slot);
                }
                if t > 0 {
                    game.tick_mob(slot, 0);
                }
                let mob = game.entities.mob(slot);
                assert_eq!(
                    wither::remaining(mob),
                    left.parse::<i32>().unwrap(),
                    "{line}"
                );
                assert_eq!(mob.health, hp.parse::<f32>().unwrap(), "{line}");
                if t < 220 {
                    assert!(
                        (mob.pos[1] - y.parse::<f64>().unwrap()).abs() < 0.00051,
                        "{line} {:?}",
                        mob.pos
                    );
                }
                samples += 1;
            }
            ["phase", tick, hp] => {
                let slot = boss.unwrap();
                if *tick == "240" {
                    game.entities.mob_mut(slot).health = 149.;
                    reload(&mut game, slot);
                    assert!(!arrow_hit(&mut game, slot));
                } else {
                    game.tick_mob(slot, 0);
                }
                assert_eq!(
                    game.entities.mob(slot).health,
                    hp.parse::<f32>().unwrap(),
                    "{line}"
                );
            }
            ["shot", _, x, _, _, speed] => {
                speeds.push((x.parse::<f64>().unwrap(), speed.parse::<f64>().unwrap()));
            }
            ["star", count, age] => {
                let slot = boss.unwrap();
                assert!(game.damage_mob(slot, 1000., "minecraft:generic_kill", None, 0, true));
                let stars = (0..game.entities.len())
                    .map(|i| game.entities.at(i))
                    .filter(|s| s.pool() == ITEMS)
                    .map(|s| game.entities.item(s))
                    .filter(|s| s.stack.item().name() == "minecraft:nether_star")
                    .map(|s| {
                        assert_eq!(s.age, age.parse::<i16>().unwrap());
                        s.stack.count()
                    })
                    .sum::<i32>();
                assert_eq!(stars, count.parse::<i32>().unwrap());
            }
            ["idle", difficulty, black, blue] => {
                let (_dir, mut game) = setup();
                game.world.set_difficulty(match *difficulty {
                    "easy" => Difficulty::Easy,
                    "normal" => Difficulty::Normal,
                    "hard" => Difficulty::Hard,
                    _ => unreachable!(),
                });
                let slot = game
                    .summon(wither::NAME, [8.5, 200., 8.5], Compound::new())
                    .unwrap();
                for _ in 0..4000 {
                    game.tick_mob(slot, 0);
                }
                let mut counts = [0usize; 2];
                for i in 0..game.entities.len() {
                    let shot = game.entities.at(i);
                    if shot.pool() == LARGE_FIREBALLS {
                        let Some(crate::entity::fireball::Blast::Skull { blue }) =
                            game.entities.fireball(shot).blast()
                        else {
                            panic!("expected skull")
                        };
                        counts[usize::from(blue)] += 1;
                    }
                }
                assert_eq!(counts[0], black.parse::<usize>().unwrap());
                let expected = blue.parse::<usize>().unwrap();
                assert!(
                    counts[1].abs_diff(expected) <= expected / 5,
                    "{line}: {counts:?}"
                );
            }
            ["hit", difficulty, health, duration, level] => {
                let (_dir, mut game) = setup();
                game.world.set_difficulty(match *difficulty {
                    "easy" => Difficulty::Easy,
                    "normal" => Difficulty::Normal,
                    "hard" => Difficulty::Hard,
                    _ => unreachable!(),
                });
                let pig = game
                    .summon("minecraft:pig", [8.5, 100., 8.5], Compound::new())
                    .unwrap();
                let boss = game
                    .summon(wither::NAME, [4.5, 100., 8.5], Compound::new())
                    .unwrap();
                let owner = game.entities.mob(boss);
                let shot = game.launch_fireball(
                    (owner.id, owner.uuid.as_u128()),
                    [7.5, 100.4, 8.5],
                    [1., 0., 0.],
                    Some(crate::entity::fireball::Blast::Skull { blue: false }),
                );
                game.entities.fireball_mut(shot).velocity[0] = 1.;
                game.tick_fireball(shot);
                let pig = game.entities.mob(pig);
                assert_eq!(format!("{:.1}", pig.health), *health, "{line}");
                assert_eq!(
                    pig.effects.level("minecraft:wither"),
                    level.parse::<u16>().unwrap()
                );
                assert_eq!(
                    pig.effects.iter().next().map_or(0, |e| e.duration),
                    duration.parse::<i32>().unwrap()
                );
            }
            ["arrow", hp, hurt] => {
                let slot = game
                    .summon(
                        wither::NAME,
                        [8.5, 100., 8.5],
                        Compound::new().with("Health", hp.parse::<f32>().unwrap()),
                    )
                    .unwrap();
                assert_eq!(arrow_hit(&mut game, slot), *hurt == "true");
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(samples, 221);
    // Let the heads aim at one live target. Compare launch speeds and
    // lateral offsets independently of the random side head cooldowns.
    let (_dir, mut game) = setup();
    let boss = game
        .summon(wither::NAME, [8.5, 100., 4.5], Compound::new())
        .unwrap();
    game.summon("minecraft:pig", [8.5, 100., 12.5], Compound::new())
        .unwrap();
    for _ in 0..45 {
        game.tick_mob(boss, 0);
    }
    let shots: Vec<_> = (0..game.entities.len())
        .map(|i| game.entities.at(i))
        .filter(|s| s.pool() == LARGE_FIREBALLS)
        .map(|s| game.entities.fireball(s))
        .collect();
    assert_eq!(shots.len(), 3);
    for shot in shots {
        let velocity = shot.velocity.into_iter().map(|v| v * v).sum::<f64>().sqrt();
        assert!(
            speeds
                .iter()
                .any(|(x, speed)| (shot.pos[0] - 8.5 - x).abs() < 0.01
                    && (velocity - speed).abs() < 0.001)
        );
    }
}

const START: [f64; 3] = [8.5, 100., 8.5];
const AT: BlockPos = BlockPos::new(8, 100, 8);

fn rule(game: &mut Game, name: &str, value: bool) {
    game.world
        .set_game_rule(find_rule(name).unwrap(), RuleValue::Bool(value));
}

fn setup() -> (TestWorld, Game) {
    let (dir, mut game) = village();
    rule(&mut game, "spawn_mobs", false);
    (dir, game)
}

fn items(game: &Game, name: &str) -> i32 {
    (0..game.entities.len())
        .map(|i| game.entities.at(i))
        .filter(|s| s.pool() == ITEMS)
        .map(|s| &game.entities.item(s).stack)
        .filter(|s| s.item().name() == name)
        .map(ItemStack::count)
        .sum()
}

fn rose(plot: &str) -> (bool, i32, f32) {
    let (_dir, mut game) = setup();
    let at = AT.offset([4, 0, 0]);
    rule(
        &mut game,
        "mob_griefing",
        !matches!(plot, "grief" | "neither"),
    );
    rule(&mut game, "mob_drops", !matches!(plot, "drops" | "neither"));
    game.world.set_block(
        at.offset([0, -1, 0]),
        if plot == "rock" {
            block::STONE
        } else {
            block::DIRT
        },
    );
    if plot == "occupied" {
        game.world.set_block(at, block::SHORT_GRASS);
    }
    let boss = game
        .summon(wither::NAME, START, Compound::new().with("Health", 180_f32))
        .unwrap();
    let pig = game
        .summon(
            "minecraft:pig",
            [12.5, 100., 8.5],
            Compound::new().with("Health", 1_f32),
        )
        .unwrap();
    let owner = game.entities.mob(boss);
    if plot == "skull" {
        let shot = launch_skull(&mut game, boss);
        game.tick_fireball(shot);
    } else {
        assert!(game.damage_mob(
            pig,
            8.,
            "minecraft:mob_attack",
            Some((owner.id, owner.pos)),
            0,
            false
        ));
    }
    assert_eq!(game.entities.mob(pig).health, 0.);
    (
        game.world.block(at) == block::WITHER_ROSE,
        items(&game, "minecraft:wither_rose"),
        game.entities.mob(boss).health,
    )
}

#[test]
fn kills_plant_a_rose_or_drop_one_even_without_mob_loot() {
    assert_eq!(rose("drops"), (true, 0, 180.));
    assert_eq!(rose("neither"), (false, 1, 180.));
    assert_eq!(rose("occupied"), (false, 1, 180.));
}

fn rubble(plot: &str) -> (i32, i32, String) {
    let (_dir, mut game) = setup();
    rule(&mut game, "mob_griefing", plot != "late");
    let boss = game.summon(wither::NAME, START, Compound::new()).unwrap();
    let mut blocks = Vec::new();
    for z in -2..=2 {
        for y in -1..=4 {
            for x in -2..=2 {
                if x == 0 && z == 0 && y >= 0 {
                    continue;
                }
                let pos = AT.offset([x, y, z]);
                game.world.set_block(
                    pos,
                    if [x, y, z] == [1, 0, 0] {
                        block::BEDROCK
                    } else {
                        block::OBSIDIAN
                    },
                );
                blocks.push((pos, format!("{}{}{}", x + 2, y + 1, z + 2)));
            }
        }
    }
    let kind = if plot == "immune" {
        "minecraft:drown"
    } else {
        "minecraft:generic"
    };
    game.damage_mob(boss, 3., kind, None, 0, false);
    let mut first = 0;
    for tick in 1..=32 {
        if tick == 12 {
            if plot == "repeat" {
                assert!(game.damage_mob(boss, 3., kind, None, 0, false));
            }
            rule(&mut game, "mob_griefing", plot != "off");
        }
        let mob = game.entities.mob_mut(boss);
        mob.pos = START;
        mob.vel = [0.; 3];
        game.tick_mob(boss, 0);
        if first == 0 && game.world.block(AT.offset([-1, 0, 0])) == block::AIR {
            first = tick;
        }
    }
    let mut holes = String::from("-");
    for (pos, code) in blocks {
        if game.world.block(pos) == block::AIR {
            holes.push_str(&code);
        }
    }
    (first, items(&game, "minecraft:obsidian"), holes)
}

#[test]
fn damage_starts_one_break_timer_and_griefing_is_checked_at_expiry() {
    let (tick, count, _) = rubble("repeat");
    assert_eq!((tick, count), (20, 31));
    assert_eq!(rubble("off").0, 0);
    assert_eq!(rubble("late").0, 20);
}

#[test]
fn arrows_bounce_at_half_health_until_the_next_heal() {
    let (_dir, mut game) = setup();
    let boss = game
        .summon(wither::NAME, START, Compound::new().with("Health", 150_f32))
        .unwrap();
    assert!(!arrow_hit(&mut game, boss));
    for _ in 0..20 {
        game.tick_mob(boss, 0);
    }
    assert_eq!(game.entities.mob(boss).health, 151.);
    assert!(arrow_hit(&mut game, boss));
}

#[derive(Default)]
struct Volley {
    targets: Vec<(u32, u16)>,
    shots: [Vec<u32>; 3],
    blue: Vec<u32>,
    velocity: [[f64; 3]; 3],
}

impl Volley {
    fn shot(&mut self, tick: u32, x: f64, velocity: [f64; 3]) {
        let head = if x.abs() < 0.01 {
            0
        } else if x < 0. {
            1
        } else {
            2
        };
        self.shots[head].push(tick);
        self.velocity[head] = velocity;
    }
}

fn volley(game: &mut Game, plot: &str, seed: u64) -> Volley {
    game.entities.remove_where(|_, _| true);
    game.rng = crate::rng::Rng::seeded(seed * 7919 + 17);
    let boss = game.summon(wither::NAME, START, Compound::new()).unwrap();
    let kind = if plot == "undead" {
        "minecraft:zombie"
    } else {
        "minecraft:pig"
    };
    let pos = match plot {
        "high" => [8.5, 110., 14.5],
        "up" => [8.5, 112., 14.5],
        "above" => [8.5, 115., 14.5],
        "down" => [8.5, 90., 14.5],
        "diagonal" => [24.5, 100., 24.5],
        "side" => [8.5, 100., 28.5],
        "far" => [8.5, 100., 29.5],
        "long" => [8.5, 100., 38.5],
        "edge" => [8.5, 100., 48.5],
        "outside" => [8.5, 100., 49.5],
        _ => [8.5, 100., 14.5],
    };
    let mut target = 0;
    let mut second = 0;
    let mut result = Volley::default();
    let arrival = match plot {
        "late" => 25,
        "arrival" => 225,
        _ => 1,
    };
    let ticks = if plot == "arrival" { 275 } else { 140 };
    for t in 1..=ticks {
        if t == arrival {
            let pig = game.summon(kind, pos, Compound::new()).unwrap();
            target = game.entities.mob(pig).id;
        }
        if (t == 1 && plot == "pair") || (t == 25 && plot == "closer") {
            let z = if plot == "pair" { 0.5 } else { 5.5 };
            let pig = game.summon(kind, [8.5, 100., z], Compound::new()).unwrap();
            second = game.entities.mob(pig).id;
        }
        if t == 25 && plot == "invulnerable" {
            let s = game.entities.by_id(target).unwrap();
            game.entities.mob_mut(s).flags.set_invulnerable();
        }
        if t == 50 && plot == "lost" {
            game.entities
                .remove_where(|entities, s| entities.identity(s).0 == target);
        }
        if t == 50 && plot == "wall" {
            for y in 99..=105 {
                game.world.set_block(BlockPos::new(8, y, 11), block::STONE);
            }
        }
        let mob = game.entities.mob_mut(boss);
        mob.pos = START;
        mob.vel = [0.; 3];
        let before = game.entities.len();
        game.tick_mob(boss, 0);
        let ids = game
            .entities
            .mob(boss)
            .data::<wither::Heads>()
            .unwrap()
            .targets;
        let code = ids.into_iter().fold(0, |n, id| {
            n * 10
                + if id == 0 {
                    0
                } else if id == target {
                    1
                } else if id == second {
                    2
                } else {
                    3
                }
        });
        if result.targets.last().is_none_or(|&(_, last)| last != code) {
            result.targets.push((t, code));
        }
        for i in before..game.entities.len() {
            let s = game.entities.at(i);
            if s.pool() == LARGE_FIREBALLS {
                let shot = game.entities.fireball(s);
                if matches!(
                    shot.blast(),
                    Some(crate::entity::fireball::Blast::Skull { blue: true })
                ) {
                    result.blue.push(t);
                }
                result.shot(t, shot.pos[0] - START[0], shot.velocity);
            }
        }
    }
    if plot == "wall" {
        for y in 99..=105 {
            game.world.set_block(BlockPos::new(8, y, 11), block::AIR);
        }
    }
    result
}

#[test]
fn all_heads_keep_their_target_and_their_own_cadence() {
    let (_dir, mut game) = setup();
    let result = volley(&mut game, "closer", 42);
    assert_eq!(result.targets, [(1, 111)]);
    assert_eq!(result.shots[0], [41, 81, 121]);
    for shots in &result.shots[1..] {
        assert!((11..=20).contains(&shots[0]));
        assert!((40..=59).contains(&(shots[1] - shots[0])));
    }
    let result = volley(&mut game, "wall", 42);
    assert_eq!(result.targets.last().unwrap().1, 100);
    assert_eq!(result.shots[0], [41]);
    assert!(result.shots[1..].iter().all(|s| s.len() == 1));
}

#[derive(Default)]
struct Sample {
    first: Vec<u32>,
    next: Vec<u32>,
    pairs: [u32; 4],
}

impl Sample {
    fn add(&mut self, plot: &str, v: &Volley) {
        if plot == "pair" {
            let index = match v.targets.as_slice() {
                [(1, 111)] => 0,
                [(1, 112)] => 1,
                [(1, 121)] => 2,
                [(1, 122)] => 3,
                other => panic!("unexpected targets {other:?}"),
            };
            self.pairs[index] += 1;
        } else {
            for shots in &v.shots[1..] {
                self.first.push(shots[0]);
                self.next.push(shots[1] - shots[0]);
            }
        }
    }

    fn compare(&self, other: &Self) {
        // Compare complete first and second volleys. A cut-off at tick 140
        // would favour short third intervals.
        for (ours, vanilla) in [(&self.first, &other.first), (&self.next, &other.next)] {
            assert_eq!(vanilla.len(), 512);
            assert_eq!(ours.iter().min(), vanilla.iter().min());
            assert_eq!(ours.iter().max(), vanilla.iter().max());
            let mean = |a: &[u32]| f64::from(a.iter().sum::<u32>()) / a.len() as f64;
            let spread =
                f64::from(vanilla.iter().max().unwrap() - vanilla.iter().min().unwrap() + 1);
            // Four standard errors for two independent uniform samples.
            assert!(
                (mean(ours) - mean(vanilla)).abs() < 4. * spread / (6. * ours.len() as f64).sqrt()
            );
        }
        assert_eq!(other.pairs.iter().sum::<u32>(), 256);
        for (ours, vanilla) in self.pairs.iter().zip(other.pairs) {
            assert!(
                ours.abs_diff(vanilla) < 40,
                "{:?} vs {:?}",
                self.pairs,
                other.pairs
            );
        }
    }
}

#[test]
fn wither_fight_matches_vanilla() {
    let Ok(file) = std::env::var("GLOWBERRY_WITHER_FIGHT") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let mut plots = std::collections::BTreeMap::new();
    for line in trace.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        match row.as_slice() {
            ["rose", plot, planted, count, hp] => assert_eq!(
                rose(plot),
                (
                    planted.parse().unwrap(),
                    count.parse().unwrap(),
                    hp.parse().unwrap()
                ),
                "{line}"
            ),
            ["break", plot, tick, count, holes] => assert_eq!(
                rubble(plot),
                (
                    tick.parse().unwrap(),
                    count.parse().unwrap(),
                    holes.to_string()
                ),
                "{line}"
            ),
            ["chase", _, speed, hp] => {
                assert!(speed.parse::<f64>().unwrap() < 0.6);
                assert_eq!(*hp, "10.0");
            }
            ["idle", ..] => (),
            [kind, plot, seed, tick, rest @ ..] => {
                let v = plots
                    .entry((*plot, seed.parse::<u64>().unwrap()))
                    .or_insert_with(Volley::default);
                let tick = tick.parse().unwrap();
                match (*kind, rest) {
                    ("heads", [ids]) => v.targets.push((tick, ids.parse().unwrap())),
                    ("shot", [x, _, _, vx, vy, vz]) if tick <= 140 => v.shot(
                        tick,
                        x.parse().unwrap(),
                        [vx, vy, vz].map(|v| v.parse().unwrap()),
                    ),
                    ("shot", _) if tick > 140 => (),
                    _ => panic!("{line}"),
                }
            }
            _ => panic!("{line}"),
        }
    }
    let (_dir, mut game) = setup();
    for z in 1..=3 {
        load(&mut game, ChunkPos { x: 0, z });
    }
    load(&mut game, ChunkPos { x: 1, z: 1 });
    let _client = join_probe(&mut game, [8.5, 100., 16.5]);
    let mut ours = Sample::default();
    let mut vanilla = Sample::default();
    for ((plot, seed), expected) in plots {
        game.players[0].game_mode = match plot {
            "player" => GameMode::Survival,
            "creative" => GameMode::Creative,
            _ => GameMode::Spectator,
        };
        let actual = volley(&mut game, plot, seed);
        if matches!(plot, "pair" | "single") {
            ours.add(plot, &actual);
            vanilla.add(plot, &expected);
        }
        match plot {
            "pair" | "player" => (),
            "lost" | "wall" => {
                assert_eq!(actual.targets.first(), expected.targets.first());
                assert_eq!(
                    actual.targets.last().unwrap().1,
                    expected.targets.last().unwrap().1
                );
                for shots in &actual.shots[1..] {
                    assert_eq!(shots.len(), 1);
                }
            }
            "late" => {
                for v in [&actual, &expected] {
                    let acquired = v.targets.iter().find(|(_, ids)| *ids >= 100).unwrap().0;
                    assert_eq!(v.shots[0][0], acquired + 40);
                    assert_eq!(v.targets.last().unwrap().1, 111);
                }
                continue;
            }
            _ => assert_eq!(actual.targets, expected.targets, "{plot}"),
        }
        assert_eq!(actual.shots[0], expected.shots[0], "{plot}");
        if plot == "single" {
            for (a, b) in actual
                .velocity
                .into_iter()
                .flatten()
                .zip(expected.velocity.into_iter().flatten())
            {
                assert!((a - b).abs() < 0.000001, "aim {a} vs {b}");
            }
        }
    }
    ours.compare(&vanilla);
}

fn idle_pair(game: &mut Game, hits: usize, seed: u64) -> [u32; 2] {
    game.entities.remove_where(|_, _| true);
    game.rng = crate::rng::Rng::seeded(seed * 7919 + 17);
    let boss = game.summon(wither::NAME, START, Compound::new()).unwrap();
    let mut times = [0; 2];
    let mut count = 0;
    for t in 1..=400 {
        if (t == 1 && hits > 0) || (t == 15 && hits > 1) {
            assert!(game.damage_mob(boss, 1., "minecraft:generic", None, 0, false));
        }
        let mob = game.entities.mob_mut(boss);
        mob.pos = START;
        mob.vel = [0.; 3];
        let before = game.entities.len();
        game.tick_mob(boss, 0);
        for i in before..game.entities.len() {
            let shot = game.entities.fireball(game.entities.at(i));
            assert!(matches!(
                shot.blast(),
                Some(crate::entity::fireball::Blast::Skull { blue: true })
            ));
            times[count] = t;
            count += 1;
            if count == 2 {
                return times;
            }
        }
    }
    panic!("missing idle shots after {hits} hits")
}

#[test]
fn hits_bring_idle_blue_skulls_forward() {
    let (_dir, mut game) = setup();
    let normal = idle_pair(&mut game, 0, 42);
    let hurt = idle_pair(&mut game, 2, 42);
    assert!(hurt[1] < normal[0]);
}

#[test]
fn wither_idle_matches_vanilla() {
    let Ok(file) = std::env::var("GLOWBERRY_WITHER_FIGHT") else {
        return;
    };
    let (_dir, mut game) = setup();
    game.world.set_difficulty(Difficulty::Normal);
    let mut samples = [[0u32; 3]; 3];
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let Some(row) = line.strip_prefix("idle ") else {
            continue;
        };
        let mut fields = row.split_whitespace();
        let hits = fields.next().unwrap().parse::<usize>().unwrap();
        let seed = fields.next().unwrap().parse().unwrap();
        let [count, vanilla, ours] = &mut samples[hits];
        *count += 2;
        *vanilla += fields.map(|s| s.parse::<u32>().unwrap()).sum::<u32>();
        *ours += idle_pair(&mut game, hits, seed).into_iter().sum::<u32>();
    }
    for [count, vanilla, ours] in samples {
        assert_eq!(count, 256);
        // Across two recordings the standard deviation was at most 12 ticks.
        // Four standard errors of the difference between the two means.
        let margin = 4. * 12. * (2. / f64::from(count)).sqrt();
        assert!(
            f64::from(ours.abs_diff(vanilla)) / f64::from(count) < margin,
            "{ours} vs {vanilla} over {count} shots"
        );
    }
}

// Loose diamonds, packed diamonds, loose books, the block itself and experience.
fn broken_contents(game: &mut Game, name: &str, seed: u64) -> [i32; 5] {
    game.entities.remove_where(|_, _| true);
    game.rng = crate::rng::Rng::seeded(seed * 7919 + 17);
    let data = match name {
        "diamond_ore" => "",
        "lectern" => "[has_book=true]{Book:{id:writable_book,count:1}}",
        _ => "{Items:[{Slot:0b,id:diamond,count:7}]}",
    };
    crate::game::commands::console(game, &format!("setblock 9 100 8 {name}{data}"));
    let at = AT.offset([1, 0, 0]);
    assert_ne!(game.world.block(at), block::AIR);
    let boss = game.summon(wither::NAME, START, Compound::new()).unwrap();
    assert!(game.damage_mob(boss, 2., "minecraft:generic", None, 0, false));
    for _ in 0..20 {
        let mob = game.entities.mob_mut(boss);
        mob.pos = START;
        mob.vel = [0.; 3];
        game.tick_entities();
    }
    assert_eq!(game.world.block(at), block::AIR);
    assert!(game.world.block_entity(at).is_none());
    let mut packed = 0;
    for s in game.entities.all_slots().filter(|s| s.pool() == ITEMS) {
        let stack = &game.entities.item(s).stack;
        if stack.item().name() == "minecraft:shulker_box" {
            let nbt = stack.to_nbt(|_| panic!()).unwrap();
            let contents = nbt
                .compound("components")
                .unwrap()
                .list("minecraft:container")
                .unwrap();
            assert_eq!(contents.len(), 1);
            let item = contents[0].as_compound().unwrap().compound("item").unwrap();
            assert_eq!(item.str("id"), Some("minecraft:diamond"));
            packed += item.int("count").unwrap();
        }
    }
    let xp = game
        .entities
        .orb_slots()
        .map(|s| {
            let orb = game.entities.orb(s);
            orb.points * orb.count
        })
        .sum();
    [
        items(game, "minecraft:diamond"),
        packed,
        items(game, "minecraft:writable_book"),
        items(game, &format!("minecraft:{name}")),
        xp,
    ]
}

#[test]
fn breaking_free_empties_chests_and_packs_shulkers() {
    let (_dir, mut game) = setup();
    assert_eq!(broken_contents(&mut game, "chest", 1), [7, 0, 0, 1, 0]);
    assert_eq!(
        broken_contents(&mut game, "shulker_box", 1),
        [0, 7, 0, 1, 0]
    );
}

fn fatal_hit(plot: &str) -> (String, i32, i32) {
    let (_dir, mut game) = setup();
    game.world.forced.set(ChunkPos { x: 0, z: 0 }, true);
    game.world.set_difficulty(Difficulty::Normal);
    rule(&mut game, "mob_griefing", false);
    let pos = [12.5, 100., 8.5];
    let spawn = plot == "spawn";
    let boss = game
        .summon(
            wither::NAME,
            START,
            if spawn {
                Compound::new().with("Invul", 1)
            } else {
                Compound::new().with("NoAI", 1_i8).with("NoGravity", 1_i8)
            },
        )
        .unwrap();
    let _client;
    let victim = if spawn || plot.contains("player") {
        _client = join_probe(&mut game, pos);
        let player = &mut game.players[0];
        player.game_mode = GameMode::Survival;
        player.spawn_protection = 0;
        player.vitals.health = match plot {
            "player-effect" => 11.,
            "player-late" => 15.,
            "spawn" => 20.,
            _ => 1.,
        };
        Living::Player(0)
    } else {
        let (name, hp) = match plot {
            "sheep" => ("minecraft:sheep", 8.),
            "cow" => ("minecraft:cow", 14.),
            "late" => ("minecraft:pig", 17.),
            "peaceful" => ("minecraft:pig", 1.),
            "pig" => ("minecraft:pig", 10.),
            _ => panic!("{plot}"),
        };
        let mut nbt = Compound::new()
            .with("Health", hp as f32)
            .with("NoAI", 1_i8)
            .with("NoGravity", 1_i8);
        if hp > 10. {
            let attr = Compound::new()
                .with("id", "minecraft:max_health")
                .with("base", hp);
            nbt = nbt.with(
                "attributes",
                vec![glowberry_nbt::Tag::Compound(Box::new(attr))],
            );
        }
        let s = game.summon(name, pos, nbt).unwrap();
        if plot != "peaceful" {
            assert_eq!(game.entities.mob(s).max_health(), hp as f32);
        }
        Living::Mob(s)
    };
    if !spawn {
        launch_skull(&mut game, boss);
    }
    if plot.starts_with("peaceful") {
        game.world.set_difficulty(Difficulty::Peaceful);
    }
    game.tick_entities();
    let hp = format!("{:.1}", victim.health(&game));
    let mut ticks = 0;
    while victim.health(&game) > 0. && ticks < 201 {
        if let Living::Mob(s) = victim {
            let mob = game.entities.mob_mut(s);
            mob.pos = pos;
            mob.vel = [0.; 3];
        }
        game.tick_entities();
        if let Living::Player(i) = victim {
            game.tick_combat(i);
            game.tick_player_suffocation(i);
            game.tick_player_effects(i);
        }
        ticks += 1;
    }
    (
        hp,
        if victim.health(&game) > 0. { -1 } else { ticks },
        items(&game, "minecraft:wither_rose"),
    )
}

#[test]
fn a_player_leaves_one_rose_for_a_skull_or_the_spawn_blast() {
    for plot in ["player", "spawn"] {
        assert_eq!(fatal_hit(plot), ("0.0".into(), 0, 1), "{plot}");
    }
}

#[test]
fn the_effect_leaves_one_rose_only_while_the_boss_has_credit() {
    for (plot, ticks, roses) in [
        ("pig", 21, 1),
        ("player-effect", 21, 1),
        ("cow", 101, 0),
        ("player-late", 101, 0),
    ] {
        let (_, death, count) = fatal_hit(plot);
        assert_eq!((death, count), (ticks, roses), "{plot}");
    }
}

fn check_release(v: &Volley) {
    assert_eq!(v.targets[0], (1, 111));
    assert_eq!(v.targets[1], (25, 11));
    assert_eq!(v.targets.last().unwrap().1, 0);
    assert!(v.shots[0].is_empty());
    for (head, digit) in [(1, 10), (2, 1)] {
        let [first] = v.shots[head][..] else {
            panic!("expected one shot")
        };
        let release = v
            .targets
            .iter()
            .find(|(_, code)| code / digit % 10 == 0)
            .unwrap()
            .0;
        assert!((40..60).contains(&(release - first)));
    }
}

#[test]
fn invulnerability_releases_each_head_on_its_next_check() {
    let (_dir, mut game) = setup();
    check_release(&volley(&mut game, "invulnerable", 0));
}

#[derive(Default)]
struct Arrival {
    blue: u32,
    ticks: u32,
    on_lock: u32,
    with_aimed: u32,
}

impl Arrival {
    fn add(&mut self, v: &Volley) {
        for &tick in &v.blue {
            self.blue += 1;
            self.ticks += tick;
            self.on_lock += u32::from(v.targets.iter().any(|&(t, _)| t == tick));
            let shots = v.shots.iter().flatten().filter(|&&t| t == tick).count();
            self.with_aimed += u32::from(shots > v.blue.iter().filter(|&&t| t == tick).count());
        }
    }
}

#[test]
fn side_heads_can_fire_blue_as_they_lock_on_or_shoot() {
    let (_dir, mut game) = setup();
    let mut sample = Arrival::default();
    for seed in 0..16 {
        sample.add(&volley(&mut game, "arrival", seed));
    }
    assert!(sample.on_lock > 0 && sample.with_aimed > 0);
}

#[test]
fn wither_outcomes_match_vanilla() {
    let Ok(file) = std::env::var("GLOWBERRY_WITHER_OUTCOMES") else {
        return;
    };
    let (_dir, mut game) = setup();
    game.world.set_difficulty(Difficulty::Normal);
    let mut ore = 0;
    let mut experience = [0; 2];
    let mut arrivals = std::collections::BTreeMap::<u64, Volley>::new();
    let mut locked = Volley::default();
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        match row.as_slice() {
            ["contents", name, "true", loose, packed, books, shells, xp] => {
                let actual = broken_contents(&mut game, name, ore);
                let expected =
                    [loose, packed, books, shells, xp].map(|x| x.parse::<i32>().unwrap());
                if *name == "diamond_ore" {
                    assert_eq!(actual[..4], expected[..4]);
                    for (sum, value) in experience.iter_mut().zip([actual[4], expected[4]]) {
                        assert!((3..=7).contains(&value));
                        *sum += value;
                    }
                    ore += 1;
                } else {
                    assert_eq!(actual, expected, "{line}");
                }
            }
            ["death", plot, hp, tick, roses] => assert_eq!(
                fatal_hit(plot),
                (
                    hp.to_string(),
                    tick.parse().unwrap(),
                    roses.parse().unwrap()
                ),
                "{line}"
            ),
            ["soil", ..] => (),
            ["blue", seed, tick] => arrivals
                .entry(seed.parse().unwrap())
                .or_default()
                .blue
                .push(tick.parse().unwrap()),
            [kind, plot, seed, tick, fields @ ..] => {
                let v = match *plot {
                    "invulnerable" => &mut locked,
                    "arrival" => arrivals.entry(seed.parse().unwrap()).or_default(),
                    _ => panic!("{line}"),
                };
                let tick = tick.parse().unwrap();
                match (*kind, fields) {
                    ("heads", [ids]) => v.targets.push((tick, ids.parse().unwrap())),
                    ("shot", [x, ..]) => v.shot(tick, x.parse().unwrap(), [0.; 3]),
                    _ => panic!("{line}"),
                }
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(ore, 128);
    assert!(experience[0].abs_diff(experience[1]) < 64, "{experience:?}");
    check_release(&locked);
    check_release(&volley(&mut game, "invulnerable", 0));
    let mut ours = Arrival::default();
    let mut vanilla = Arrival::default();
    assert_eq!(arrivals.len(), 256);
    for (seed, v) in arrivals {
        vanilla.add(&v);
        ours.add(&volley(&mut game, "arrival", seed));
    }
    for (a, b) in [
        (ours.blue, vanilla.blue),
        (ours.on_lock, vanilla.on_lock),
        (ours.with_aimed, vanilla.with_aimed),
    ] {
        // Compare rates across 512 independent side heads.
        assert!(a.abs_diff(b) < 52, "{a} vs {b}");
    }
    assert!((ours.ticks / ours.blue).abs_diff(vanilla.ticks / vanilla.blue) <= 4);
}
