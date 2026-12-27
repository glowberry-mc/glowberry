use super::*;
use crate::{
    entity::{
        ARROWS,
        mob::{block_at, test_type},
    },
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
};
use glowberry_anvil::Difficulty;
use glowberry_data::{ItemId, block};
use glowberry_protocol::packets::block::BlockPos;

fn trident() -> Compound {
    Compound::new().with(
        "equipment",
        Compound::new().with(
            "mainhand",
            Compound::new()
                .with("id", "minecraft:trident")
                .with("count", 1_i32),
        ),
    )
}

#[test]
fn zombie_variants_keep_their_name_and_gear_through_both_water_conversions() {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for y in 80..83 {
        game.world.set_block(BlockPos::new(4, y, 4), block::WATER);
    }
    let mut slot = game
        .summon(
            "minecraft:husk",
            [4.5, 80., 4.5],
            trident().with("CustomName", "Reef"),
        )
        .unwrap();
    for expected in ["minecraft:zombie", "minecraft:drowned"] {
        for tick in 1..=901 {
            assert_eq!(
                game.tick_environment_conversion(slot, false),
                tick == 901,
                "{expected} {tick}"
            );
            if tick == 665 {
                let saved = StoredEntity::Mob(game.entities.mob(slot).clone())
                    .into_nbt()
                    .unwrap();
                assert_eq!(saved.int("DrownedConversionTime"), Some(235));
                let StoredEntity::Mob(restored) = StoredEntity::read_counting(
                    saved,
                    game.world.mob_registry(),
                    &mut Default::default(),
                )
                .unwrap() else {
                    panic!("dormant conversion")
                };
                let id = game.entities.mob(slot).id;
                *game.entities.mob_mut(slot) = restored;
                game.entities.mob_mut(slot).id = id;
            }
        }
        slot = game
            .entities
            .mob_slots()
            .find(|&s| game.entities.mob(s).type_id.name() == expected)
            .unwrap();
        let mob = game.entities.mob(slot);
        assert_eq!(mob.equipment("mainhand").item().name(), "minecraft:trident");
        assert_eq!(mob.extra.as_ref().unwrap().str("CustomName"), Some("Reef"));
    }
    game.world.shutdown();
}

#[test]
fn zombie_variants_drowned_burn_on_land_and_go_out_in_water() {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    game.world.set_day_time(6000);
    game.world.set_difficulty(Difficulty::Normal);
    game.rng = crate::rng::Rng::seeded(42);
    for x in 0..16 {
        for z in 0..16 {
            game.world.set_block(BlockPos::new(x, 109, z), block::STONE);
        }
    }
    let slot = game
        .summon("minecraft:drowned", [8.5, 110., 8.5], Compound::new())
        .unwrap();
    assert!((0..640).any(|_| {
        game.world.tick();
        game.tick_entities();
        game.entities.mob(slot).fire > 0
    }));
    let feet = block_at(game.entities.mob(slot).pos);
    for y in feet.y..=feet.y + 1 {
        game.world
            .set_block(BlockPos::new(feet.x, y, feet.z), block::WATER);
    }
    game.world.tick();
    game.tick_entities();
    assert!(game.entities.mob(slot).fire <= 0);
    game.world.shutdown();
}

#[test]
fn zombie_variants_replay_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_ZOMBIE_VARIANTS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(18000);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let feet = [10.5, 90., 2.5];
    let _packets = join_probe(&mut game, feet);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    let husk = game
        .summon("minecraft:husk", [9.5, 90., 2.5], Compound::new())
        .unwrap();
    assert!(game.strike_living(husk, super::super::effects::Living::Player(0), 3.0));
    let hunger = game.players[0].effects.iter().next().unwrap();
    assert!(trace.contains(&format!(
        "hunger [effect.minecraft.hunger, Duration: {}]",
        hunger.duration
    )));
    let mut ruins = 0;
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["stats", name, health, speed, range, width, height, eye] => {
                let mob = Mob::new(test_type(name), 1, [0.; 3]);
                let [w, h, e] = mob.dimensions();
                for (value, saved) in [mob.health as f64, mob.speed(), mob.follow_range(), w, h, e]
                    .into_iter()
                    .zip([health, speed, range, width, height, eye])
                {
                    assert!(
                        (value - saved.parse::<f64>().unwrap()).abs() < 0.00001,
                        "{line} {value}"
                    );
                }
            }
            ["sun", name, burns] => {
                let mob = Mob::new(test_type(name), 1, [0.; 3]);
                assert_eq!(
                    mob.ty.hostile.as_ref().unwrap().burns_in_daylight,
                    burns == "true"
                );
            }
            ["water", name, tick, exposure, countdown, removed] if name != "minecraft:drowned" => {
                let mut mob = Mob::new(test_type(name), 1, [0.; 3]);
                let mut done = false;
                for _ in 0..tick.parse::<usize>().unwrap() {
                    done = vanilla::zombie::tick_conversion(&mut mob, 600, true);
                }
                assert_eq!(done, removed == "true");
                if !done {
                    let data = StoredEntity::Mob(mob).into_nbt().unwrap();
                    assert_eq!(data.int("InWaterTime"), exposure.parse().ok());
                    assert_eq!(data.int("DrownedConversionTime"), countdown.parse().ok());
                }
            }
            ["loot", name, ..] => {
                let mob = Mob::new(test_type(name), 1, [0.; 3]);
                let mut rng = crate::rng::Rng::seeded(42);
                let mut maxima = std::collections::BTreeMap::new();
                for _ in 0..64 {
                    for stack in loot::mob_drops(&mob, 0, &mut rng) {
                        let max = maxima.entry(stack.item().name()).or_insert(0);
                        *max = (*max).max(stack.count());
                    }
                }
                assert_eq!(maxima.len(), 2);
                for (key, count) in maxima {
                    assert!(
                        line.contains(&format!("{}={count}", key.trim_start_matches("minecraft:")))
                    );
                }
            }
            ["shear", ..] => {
                let mut mob = Mob::new(test_type("minecraft:bogged"), 1, [0.; 3]);
                let shear = mob.ty.hooks.interact.unwrap();
                let result = shear(
                    &mut mob,
                    ItemId::from_name("minecraft:shears").unwrap(),
                    &mut crate::rng::Rng::seeded(1),
                )
                .unwrap();
                assert_eq!(
                    result.drops.len(),
                    trace
                        .lines()
                        .filter(|row| row.starts_with("mushroom "))
                        .count()
                );
                let data = StoredEntity::Mob(mob).into_nbt().unwrap();
                assert_eq!(data.bool("sheared"), Some(line.contains("sheared:1b")));
            }
            ["ruin", hex] => {
                let bytes: Vec<_> = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect();
                let data = glowberry_nbt::read_disk_compound_slice(
                    &mut &bytes[..],
                    glowberry_nbt::Limits::unlimited(),
                )
                .unwrap();
                let entry = StoredEntity::read_counting(
                    data,
                    game.world.mob_registry(),
                    &mut Default::default(),
                )
                .unwrap();
                let id = game.next_entity_id;
                game.next_entity_id += 1;
                let root = game.install_entity(entry, id);
                let rider = game
                    .entities
                    .links
                    .riders(id)
                    .next()
                    .and_then(|child| game.entities.by_id(child))
                    .unwrap_or(root);
                let mob = game.entities.mob(rider);
                assert_eq!(mob.type_id.name(), "minecraft:drowned");
                let chunk = ChunkPos::containing(mob.pos[0], mob.pos[2]);
                load(&mut game, chunk);
                game.tick_mob(rider, 11);
                assert!(game.entities.mob(rider).ticks > 0);
                ruins += 1;
            }
            _ => {}
        }
    }
    assert!(ruins > 0);
    for (label, difficulty) in [("NORMAL", Difficulty::Normal), ("HARD", Difficulty::Hard)] {
        game.world.set_difficulty(difficulty);
        for name in ["minecraft:bogged", "minecraft:parched", "minecraft:drowned"] {
            let gear = if name == "minecraft:drowned" {
                trident()
            } else {
                Compound::new()
            };
            let slot = game.summon(name, [2.5, 90., 2.5], gear).unwrap();
            let ranged = game
                .entities
                .mob(slot)
                .ty
                .hostile
                .as_ref()
                .unwrap()
                .ranged
                .as_ref()
                .unwrap();
            let prefix = format!("shot {label} {name} ");
            let mut shots = trace.lines().filter_map(|line| line.strip_prefix(&prefix));
            for tick in 1..=150 {
                let before = game.entities.len();
                game.ranged_goal(
                    slot,
                    crate::game::effects::Living::Player(0),
                    ranged,
                    Hand::Main,
                    true,
                    Target {
                        feet,
                        eyes: None,
                        pursuit: None,
                    },
                );
                if game.entities.len() == before {
                    continue;
                }
                let shot = shots.next().expect("extra projectile");
                assert!(
                    shot.starts_with(&format!("{tick} ")),
                    "{name} {tick} {shot}"
                );
                let arrow = game.entities.at(before);
                assert_eq!(arrow.pool(), ARROWS);
                let stack = &game.entities.arrow(arrow).stack;
                assert!(shot.contains(stack.item().name()));
                if name != "minecraft:drowned" {
                    let effects = crate::potion::scaled(stack);
                    let effect = &effects[0];
                    assert!(
                        shot.contains(effect.id.name())
                            && shot.contains(&format!("duration:{}", effect.duration))
                    );
                }
            }
            assert_eq!(shots.next(), None);
        }
    }
    game.world.shutdown();
}

#[test]
fn zombie_variants_shear_once_even_after_reload() {
    let mut mob = Mob::new(test_type("minecraft:bogged"), 42, [0.; 3]);
    let shear = mob.ty.hooks.interact.unwrap();
    let shears = ItemId::from_name("minecraft:shears").unwrap();
    let mut rng = crate::rng::Rng::seeded(42);
    let result = shear(&mut mob, shears, &mut rng).unwrap();
    assert_eq!(result.drops.len(), 2);
    assert!(result.drops.iter().all(|item| matches!(
        item.item().name(),
        "minecraft:red_mushroom" | "minecraft:brown_mushroom"
    )));
    let data = StoredEntity::Mob(mob).into_nbt().unwrap();
    let StoredEntity::Mob(mut mob) = StoredEntity::read_counting(
        data,
        &crate::entity::mob::MobRegistry::vanilla(),
        &mut Default::default(),
    )
    .unwrap() else {
        panic!()
    };
    assert!(shear(&mut mob, shears, &mut rng).is_none());
}

#[test]
fn zombie_variants_pursue_a_submerged_target() {
    let Some(path) = std::env::var_os("GLOWBERRY_ZOMBIE_VARIANTS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(6000);
    for x in 1..=14 {
        for z in 1..=5 {
            for y in 69..=76 {
                game.world.set_block(
                    BlockPos::new(x, y, z),
                    if y == 69 { block::STONE } else { block::WATER },
                );
            }
        }
    }
    let _packets = join_probe(&mut game, [11.5, 74., 3.5]);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    let slot = game
        .summon("minecraft:drowned", [2.5, 71., 3.5], Compound::new())
        .unwrap();
    game.entities.mob_mut(slot).goal_target = game.players[0].entity_id;
    for tick in 1..=80 {
        game.tick_mob(slot, 0);
        if tick % 20 != 0 {
            continue;
        }
        let [x, y, _] = game.entities.mob(slot).pos;
        let mut samples = Vec::new();
        for row in trace.lines() {
            let mut fields = row.split_whitespace();
            if fields.next() == Some("swim")
                && fields.nth(1).unwrap().parse::<i32>().unwrap() == tick
            {
                samples.push([
                    fields.next().unwrap().parse::<f64>().unwrap(),
                    fields.next().unwrap().parse::<f64>().unwrap(),
                ]);
            }
        }
        samples.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let [expected_x, expected_y] = samples[samples.len() / 2];
        assert!(
            (x - expected_x).abs() < 0.6 && (y - expected_y).abs() < 1.0,
            "tick {tick}: {x}, {y} expected {expected_x}, {expected_y}"
        );
    }
    game.world.shutdown();
}

#[test]
fn zombie_variants_replay_groups() {
    let Some(path) = std::env::var_os("GLOWBERRY_VARIANT_GROUPS") else {
        return;
    };
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let _packets = join_probe(&mut game, [10.5, 90., 2.5]);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].spawn_protection = 0;
    let mut rows = [0; 3];
    let mut rng = crate::rng::Rng::seeded(42);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["target", hour, weather, name, bright, first, _] => {
                game.world
                    .set_weather(0, 10000, weather != "clear", weather == "thunder");
                for _ in 0..105 {
                    game.world.step_time_and_weather();
                }
                game.world.set_day_time(match hour {
                    "noon" => 6000,
                    "midnight" => 18000,
                    _ => hour.parse().unwrap(),
                });
                game.world.step_time_and_weather();
                assert_eq!(
                    game.world.sky_darken() < 4,
                    bright == "bright=true",
                    "{line}"
                );
                let slot = game.summon(name, [4.5, 90., 2.5], Compound::new()).unwrap();
                let hostile = game.entities.mob(slot).ty.hostile.as_ref().unwrap();
                let targeted = (0..60).any(|_| {
                    game.hostile_goal(slot, hostile);
                    game.entities.mob(slot).goal_target != 0
                });
                assert_eq!(targeted, first != "first=-1", "{line}");
                rows[0] += 1;
            }
            ["seat", kind, yaw, ref riders @ ..] => {
                let name = if kind == "nautilus" {
                    "minecraft:zombie_nautilus"
                } else {
                    "minecraft:camel_husk"
                };
                let mount = game.summon(name, [0., 90., 0.], Compound::new()).unwrap();
                game.entities.mob_mut(mount).yaw = yaw[4..].parse().unwrap();
                for rider in riders {
                    let (name, offset) = rider.split_once('=').unwrap();
                    let slot = game
                        .summon(&format!("minecraft:{name}"), [0., 90., 0.], Compound::new())
                        .unwrap();
                    game.entities.mount(mount, slot);
                    let [x, y, z] = game.entities.mob(slot).pos;
                    for (got, expected) in [x, y - 90., z].into_iter().zip(offset.split(',')) {
                        assert!(
                            (got - expected.parse::<f64>().unwrap()).abs() < 0.0001,
                            "{line} {got}"
                        );
                    }
                }
                rows[1] += 1;
            }
            ["drops", name, mounted, ..] => {
                let mut mob = Mob::new(test_type(name), 1, [0.; 3]);
                let vehicle = (mounted == "mounted=true").then_some("minecraft:camel_husk");
                if name == "minecraft:zombie_nautilus" {
                    assert_eq!(loot::death_drops(&mob, None, 0, &mut rng).count(), 0);
                }
                mob.player_damage_ticks = 100;
                let mut totals = std::collections::HashMap::new();
                for _ in 0..256 {
                    for stack in loot::death_drops(&mob, vehicle, 0, &mut rng) {
                        *totals
                            .entry(stack.item().name().trim_start_matches("minecraft:"))
                            .or_insert(0) += stack.count();
                    }
                    *totals.entry("xp").or_insert(0) += loot::mob_experience(&mob, &mut rng);
                }
                for key in ["rotten_flesh", "xp", "rabbit_foot"] {
                    let expected = line.split_once(&format!("{key}=")).map_or(0, |(_, s)| {
                        s.split([',', '}']).next().unwrap().parse::<i32>().unwrap()
                    });
                    let got = totals.get(key).copied().unwrap_or(0);
                    assert!(
                        (got - expected).abs() <= if expected == 0 { 0 } else { 60 },
                        "{line} {key} {got}"
                    );
                }
                rows[2] += 1;
            }
            _ => {}
        }
    }
    assert_eq!(rows, [24, 9, 4]);
    game.world.shutdown();
}

fn bank_plot() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    game.rng = crate::rng::Rng::seeded(7);
    for cx in -2..=1 {
        for cz in -2..=1 {
            load(&mut game, ChunkPos { x: cx, z: cz });
        }
    }
    for x in -24..=24 {
        for z in -24..=24 {
            game.world.set_block(BlockPos::new(x, 59, z), block::STONE);
            for y in 60..71 {
                let state = if y >= 63 {
                    block::AIR
                } else if x < 0 {
                    block::STONE
                } else {
                    block::WATER
                };
                game.world.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
    super::frog::tests::rule(&mut game, "minecraft:spawn_mobs", false);
    (dir, game)
}

#[test]
fn a_drowned_at_rest_on_slime_does_not_bounce() {
    let (_dir, mut game) = bank_plot();
    game.world
        .set_block(BlockPos::new(-3, 62, 0), block::SLIME_BLOCK);
    let at = [-2.5, 63., 0.5];
    let mut mob = Mob::new(test_type("drowned"), 1, at);
    for tick in 1..=10 {
        let result = mob.tick(&game.world, None, None, &mut game.rng);
        assert!(!result.bounced, "bounce on tick {tick}");
        assert!(mob.on_ground);
        assert_eq!(mob.pos, at);
    }
    game.world.shutdown();
}

#[test]
fn drowned_swimming_routes_match_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_SWIMMING_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let (_dir, mut game) = bank_plot();
    let _packets = join_probe(&mut game, [-3.5, 63., 0.5]);
    game.players[0].spawn_protection = 0;
    game.players[0].game_mode = GameMode::Spectator;
    let walker = game
        .summon("minecraft:drowned", [-8.5, 63., 0.5], Compound::new())
        .unwrap();
    game.tick_mob(walker, 0);
    assert!(trace.contains("land true") && game.entities.mob(walker).on_ground);
    let mut depth = 3;
    let mut checked = 0;
    let mut mismatches = Vec::new();
    for line in trace.lines().filter(|row| row.starts_with("bank ")) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [_, water, sky, chase, distance, count, median] = fields[..] else {
            panic!("{line}")
        };
        if depth != water.parse::<i32>().unwrap() {
            depth = 1;
            for x in 0..=24 {
                for z in -24..=24 {
                    game.world.set_block(BlockPos::new(x, 61, z), block::STONE);
                }
            }
        }
        let storm = sky == "storm";
        game.world.set_weather(0, 10000, storm, storm);
        for _ in 0..105 {
            game.world.step_time_and_weather();
        }
        game.world
            .set_day_time(if sky == "night" { 18000 } else { 6000 });
        game.world.step_time_and_weather();
        game.players[0].game_mode = if chase == "true" {
            GameMode::Survival
        } else {
            GameMode::Spectator
        };
        let x = distance.parse().unwrap();
        let mut ticks = vec![];
        let mut targeted = 0;
        for seed in 1..=64 {
            game.entities.remove_where(|_, _| true);
            game.rng = crate::rng::Rng::seeded(seed);
            let slot = game
                .summon("minecraft:drowned", [x, 62., 0.5], Compound::new())
                .unwrap();
            for t in 1..=400 {
                game.tick_mob(slot, game.world.sky_darken());
                let mob = game.entities.mob(slot);
                if mob.pos[0] < 0. {
                    ticks.push(t);
                    break;
                }
            }
            targeted += usize::from(game.entities.mob(slot).goal_target != 0);
        }
        ticks.sort_unstable();
        let expected = count.parse::<usize>().unwrap();
        let time = ticks.get(ticks.len() / 2).copied().unwrap_or(0_i32);
        assert_eq!(
            targeted,
            if chase == "true" && sky != "day" {
                64
            } else {
                0
            },
            "{line}"
        );
        // Daylight crossings from shallow water range from zero to two
        // between recordings. There is no stable median for those trials.
        let variation = if sky == "day" { 2 } else { 5 };
        if ticks.len().abs_diff(expected) > variation
            || (expected >= 32 && time.abs_diff(median.parse().unwrap()) > 4)
            || (x > 9. && !ticks.is_empty())
        {
            mismatches.push((line, ticks.len(), time));
        }
        checked += 1;
    }
    game.world.shutdown();
    assert_eq!(checked, 24);
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

#[test]
fn zombie_variants_cross_the_bank() {
    let Some(path) = std::env::var_os("GLOWBERRY_VARIANT_GROUPS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = bank_plot();
    let mut rows = 0;
    for line in trace.lines().filter(|line| line.starts_with("shore ")) {
        let name = line.split_whitespace().nth(1).unwrap();
        let (time, storm, to_land) = match name {
            "near-day-land" => (6000, false, false),
            "near-night-water" => (18000, false, true),
            "near-night-land" => (18000, false, false),
            "storm-noon-land" => (6000, true, false),
            _ => continue,
        };
        let expected = line
            .split_once("crossed=")
            .unwrap()
            .1
            .split_once("/64")
            .unwrap()
            .0
            .parse::<usize>()
            .unwrap();
        let start = if to_land {
            [3.5, 62., 0.5]
        } else {
            [-3.5, 63., 0.5]
        };
        game.world.set_weather(0, 10000, storm, storm);
        for _ in 0..105 {
            game.world.step_time_and_weather();
        }
        game.world.set_day_time(time);
        game.world.step_time_and_weather();
        let mut crossed = 0_usize;
        for _ in 0..64 {
            let slot = game
                .summon("minecraft:drowned", start, Compound::new())
                .unwrap();
            for _ in 0..400 {
                game.tick_mob(slot, game.world.sky_darken());
                let px = game.entities.mob(slot).pos[0];
                if (px < 0.) == to_land {
                    crossed += 1;
                    break;
                }
            }
            game.entities.mob_mut(slot).health = 0.;
        }
        rows += 1;
        // Independent samples of 64. In darkness both outcomes must occur.
        if matches!(name, "near-night-land" | "storm-noon-land") {
            assert!((1..64).contains(&crossed), "{line} crossed {crossed}");
        }
        assert!(crossed.abs_diff(expected) <= 16, "{line} crossed {crossed}");
    }
    assert_eq!(rows, 4);
    game.world.shutdown();
}

#[test]
fn drowned_chase_starts_from_ground_and_mid_air_like_vanilla() {
    // Rows from the vanilla chase probe (rc-chase4 / amph-air):
    // ground y=80 (move 2, attack 60), air y=84 (move 11, attack 70),
    // air y=88 (move 16, attack 74), and air y=84 over a water pool.
    for (name, start_y, max_move, max_attack) in [
        ("drowned_land", 80.0, 2, 61),
        ("drowned_air_84", 84.0, 12, 71),
        ("drowned_air_88", 88.0, 17, 76),
    ] {
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        game.world.set_difficulty(Difficulty::Normal);
        game.world.set_day_time(18_000);
        game.world.step_time_and_weather();
        for cx in 0..=1 {
            load(&mut game, ChunkPos { x: cx, z: 0 });
        }
        for x in 0..=20 {
            for z in 4..=12 {
                game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
                for y in 80..=92 {
                    game.world.set_block(BlockPos::new(x, y, z), block::AIR);
                }
            }
        }
        let target = game
            .summon(
                "minecraft:villager",
                [12.5, 80.0, 8.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        game.entities.mob_mut(target).health = 1024.0;
        let drowned = game
            .summon("minecraft:drowned", [4.5, start_y, 8.5], Compound::new())
            .unwrap();
        game.entities.mob_mut(drowned).goal_target = game.entities.mob(target).id;
        game.rng = crate::rng::Rng::seeded(42);

        let mut first_move = -1;
        let mut first_attack = -1;
        for tick in 1..=120 {
            game.world.tick();
            game.tick_entities();
            game.sweep_entities();
            if first_move < 0 && (game.entities.mob(drowned).pos[0] - 4.5).abs() > 0.01 {
                first_move = tick;
            }
            if first_attack < 0 && game.entities.mob(target).health < 1024.0 {
                first_attack = tick;
                break;
            }
        }
        assert!(
            first_move > 0 && first_move <= max_move,
            "{name}: firstMove={first_move}, expected <= {max_move}"
        );
        assert!(
            first_attack > 0 && first_attack <= max_attack,
            "{name}: firstAttack={first_attack}, expected <= {max_attack}"
        );
        game.world.shutdown();
    }

    // Drowned summoned in mid-air over water plans on its first tick instead
    // of taking the 15-tick failed-search penalty.
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    game.world.set_difficulty(Difficulty::Normal);
    game.world.set_day_time(18_000);
    game.world.step_time_and_weather();
    load(&mut game, ChunkPos { x: 0, z: 0 });
    for x in 0..16 {
        for z in 2..=14 {
            game.world.set_block(BlockPos::new(x, 75, z), block::STONE);
            for y in 76..=79 {
                game.world.set_block(BlockPos::new(x, y, z), block::WATER);
            }
            for y in 80..=90 {
                game.world.set_block(BlockPos::new(x, y, z), block::AIR);
            }
        }
    }
    let target = game
        .summon(
            "minecraft:villager",
            [11.5, 77.0, 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    let drowned = game
        .summon("minecraft:drowned", [3.5, 84.0, 8.5], Compound::new())
        .unwrap();
    game.entities.mob_mut(drowned).goal_target = game.entities.mob(target).id;
    game.rng = crate::rng::Rng::seeded(42);
    game.world.tick();
    game.tick_entities();
    game.sweep_entities();
    assert!(
        game.entities.mob(drowned).has_path(),
        "drowned over water should plan a route on tick 1 instead of failing"
    );
    game.world.shutdown();
}
