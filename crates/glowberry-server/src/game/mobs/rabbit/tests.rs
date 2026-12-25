use super::*;
use crate::{
    entity::mob::{test_type, vanilla::rabbit::NAME},
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    rng::Rng,
};
use glowberry_anvil::gamerules::{RuleValue, find_rule};
use glowberry_data::{ItemId, SoundEventId, packets::play::clientbound as ids};
use glowberry_protocol::Reader;
use std::collections::{BTreeMap, BTreeSet};

const CROP: BlockPos = BlockPos::new(8, 80, 8);
const CHUNK: ChunkPos = ChunkPos { x: 0, z: 0 };

fn garden() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    load(&mut game, CHUNK);
    for x in 0..16 {
        for z in 0..16 {
            game.world
                .set_block(BlockPos::new(x, 79, z), block::GRASS_BLOCK);
        }
    }
    game.world
        .set_block(BlockPos::new(8, 79, 8), block::FARMLAND);
    game.world
        .set_block(CROP, block::CARROTS.with(AGE, 7).unwrap());
    game.rng = Rng::seeded(42);
    (dir, game)
}

#[test]
fn rabbit_keeps_its_coat_and_waits_between_raids_across_reload() {
    let (dir, mut game) = garden();
    let slot = game
        .summon(
            NAME,
            [8.5, 80., 7.75],
            Compound::new().with("RabbitType", 3_i32),
        )
        .unwrap();
    for _ in 0..160 {
        game.tick_mob(slot, 0);
        if game.world.block(CROP).get(AGE) == Some(6) {
            break;
        }
    }
    assert_eq!(game.world.block(CROP).get(AGE), Some(6));
    let mob = game.entities.mob(slot);
    let (uuid, saved_delay) = (mob.uuid, delay(mob));
    assert!((38..=40).contains(&saved_delay));
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, CHUNK);
    let slot = game
        .entities
        .mob_slots()
        .find(|&s| game.entities.mob(s).uuid == uuid)
        .unwrap();
    let mob = game.entities.mob(slot);
    assert_eq!((mob.variant, delay(mob)), (3, saved_delay));
    game.world
        .set_block(CROP, block::CARROTS.with(AGE, 7).unwrap());
    game.tick_mob(slot, 0);
    assert_eq!(game.world.block(CROP).get(AGE), Some(7));
    game.world.shutdown();
}

fn sounds_and_events(rx: &mut crate::net::OutboundReceiver) -> String {
    let mut events = Vec::new();
    while let Ok(body) = rx.try_recv() {
        let mut reader = Reader::new(&body);
        match reader.varint().unwrap() {
            ids::SOUND => {
                let sound = SoundEventId((reader.varint().unwrap() - 1) as u16);
                events.push(sound.name().trim_start_matches("minecraft:").to_owned());
            }
            ids::ENTITY_EVENT => {
                reader.bytes(4).unwrap();
                events.push(format!("event:{}", reader.u8().unwrap()));
            }
            ids::LEVEL_EVENT => {
                let id = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                let pos = reader.i64().unwrap();
                let data = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                events.push(format!("level:{id}:{data}:{pos}"));
            }
            _ => {}
        }
    }
    if events.is_empty() {
        "-".to_owned()
    } else {
        events.join("/")
    }
}

fn check_motion(
    mob: &Mob,
    fields: &[&str],
    row: &str,
    previous_yaw: Option<f32>,
    detour: bool,
) -> bool {
    // Small differences in heading can round to neighbouring 16-bit
    // directions on a winding route.
    let tolerance = if detour { 1e-4 } else { 1e-5 };
    for (value, expected) in mob.pos.into_iter().chain(mob.vel).zip(&fields[3..9]) {
        assert!(
            (value - expected.parse::<f64>().unwrap()).abs() < tolerance,
            "{row} {:?} {:?}",
            mob.pos,
            mob.vel
        );
    }
    let yaw = fields[9].parse::<f32>().unwrap();
    let angle = |a, b| crate::game::commands::wrap_degrees(a - b).abs();
    // Exactly opposite waypoints can turn either way for one tick.
    // Both turns must still be 90 degrees and agree on the next tick.
    let reversal = previous_yaw.is_some_and(|last| {
        angle(mob.yaw, yaw) == 180. && angle(last, yaw) == 90. && angle(last, mob.yaw) == 90.
    });
    // When sliding to rest close to a waypoint, a tiny position error
    // subtends a larger angle. Keep the tighter bound during a hop. The
    // grounded bound also covers a yaw one f32 rounding step from vanilla's.
    let yaw_tolerance = match (detour, mob.on_ground) {
        (false, _) => 0.001,
        (true, false) => 0.01,
        (true, true) => 0.02,
    };
    assert!(
        reversal || angle(mob.yaw, yaw) < yaw_tolerance,
        "{row} {}",
        mob.yaw
    );
    reversal
}

#[test]
fn rabbit_plots_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_RABBIT_TRACE") else {
        return;
    };
    let (_dir, mut game) = garden();
    let mut rx = join_probe(&mut game, [8.5, 80., 16.5]);
    let mut slot = None;
    let mut loot_sets: [BTreeSet<String>; 2] = Default::default();
    let mut frames = 0;
    let mut feeds = 0;
    let mut coats = 0;
    let mut offspring = false;
    let mut last = 40_i32;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let f = line.split_whitespace().collect::<Vec<_>>();
        match f[0] {
            "hop" => {
                let approach = f[1] == "approach";
                if f[2] == "0" {
                    game.entities.remove_where(|_, s| s.is_mob());
                    game.world.set_game_rule(
                        find_rule("mob_griefing").unwrap(),
                        RuleValue::Bool(f[1] != "protected"),
                    );
                    game.world.set_block(
                        CROP,
                        block::CARROTS
                            .with(AGE, if f[1] == "young" { 6 } else { 7 })
                            .unwrap(),
                    );
                    let at = [8.5, 80., if approach { 3.5 } else { 7.75 }];
                    let new = game.spawn_from_id(test_type(NAME), at, 0.);
                    game.entities.mob_mut(new).on_ground = true;
                    game.players[0].tracking.insert(game.entities.mob(new).id);
                    slot = Some(new);
                    sounds_and_events(&mut rx);
                }
                let slot = slot.unwrap();
                game.entities.mob_mut(slot).hush();
                game.tick_mob(slot, 0);
                let mob = game.entities.mob(slot);
                check_motion(mob, &f, line, None, false);
                assert_eq!(
                    game.world.block(CROP).get(AGE),
                    Some(f[10].parse().unwrap()),
                    "{line}"
                );
                let remaining = f[11].parse::<i32>().unwrap();
                if remaining == 0 {
                    assert_eq!(delay(mob), 0, "{line}");
                } else {
                    // The shared stream picks a different decrement each tick.
                    assert!(
                        (last.saturating_sub(2)..=last).contains(&delay(mob)),
                        "{line}"
                    );
                    last = delay(mob);
                }
                assert_eq!(sounds_and_events(&mut rx), f[12], "{line}");
                frames += 1;
            }
            "loot" => {
                loot_sets[usize::from(f[1] == "true")].insert(f[2].to_owned());
            }
            "feed" => {
                game.entities.remove_where(|_, s| s.is_mob());
                game.players[0].position = [8.5, 80., 5.5];
                let slot = game.summon(NAME, [8.5, 80., 3.5], Compound::new()).unwrap();
                let mob = game.entities.mob_mut(slot);
                if f[2] == "true" {
                    mob.set_age(-24000);
                }
                let id = mob.id;
                game.players[0].tracking.insert(id);
                game.players[0].inventory.set_slot(
                    HOTBAR.start,
                    ItemStack::new(ItemId::from_name(f[1]).unwrap(), 1, None),
                );
                sounds_and_events(&mut rx);
                game.interact_mob(0, id, Hand::Main);
                let mob = game.entities.mob(slot);
                let stats = mob.dimensions().into_iter().chain([
                    f64::from(mob.health),
                    mob.speed(),
                    mob.follow_range(),
                    mob.attribute("minecraft:jump_strength", 0.42_f32 as f64),
                ]);
                for (value, expected) in stats.zip(&f[3..10]) {
                    assert!(
                        (value - expected.parse::<f64>().unwrap()).abs() < 1e-6,
                        "{line}: {value}"
                    );
                }
                assert_eq!(mob.age, f[10].parse::<i32>().unwrap(), "{line}");
                assert_eq!(mob.goals.in_love(), f[11].parse::<i32>().unwrap(), "{line}");
                assert_eq!(
                    game.players[0].inventory.main_hand().is_empty(),
                    f[12] == "true",
                    "{line}"
                );
                assert_eq!(sounds_and_events(&mut rx), f[13], "{line}");
                feeds += 1;
            }
            "coat" => {
                let slot = game
                    .summon(
                        NAME,
                        [8.5, 80., 3.5],
                        Compound::new()
                            .with("RabbitType", f[1].parse::<i32>().unwrap())
                            .with(
                                "MoreCarrotTicks",
                                match f[1] {
                                    "42" => -12_i32,
                                    "99" => 12345,
                                    _ => 33,
                                },
                            ),
                    )
                    .unwrap();
                let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
                let mob = game.entities.mob(slot);
                assert_eq!(saved.int("RabbitType"), f[2].parse().ok(), "{line}");
                assert_eq!(saved.int("MoreCarrotTicks"), f[3].parse().ok(), "{line}");
                let mut values = Metadata::new();
                mob.ty.hooks.metadata.unwrap()(mob, &mut values);
                let [(index, EntityData::VarInt(kind))] = values.as_slice() else {
                    panic!("{line}")
                };
                let data = if *kind == 0 {
                    "[]".to_owned()
                } else {
                    format!("[{index}={kind}]")
                };
                assert_eq!(data, f[4]);
                assert_eq!(
                    mob.attribute("minecraft:attack_damage", 0.),
                    f[5].parse::<f64>().unwrap()
                );
                assert_eq!(
                    mob.attribute("minecraft:armor", 0.),
                    f[6].parse::<f64>().unwrap()
                );
                assert_eq!(mob.ty.hooks.cluster_limit, f[7].parse::<u8>().unwrap());
                assert_eq!(mob.ty.tracking_range, 16. * f[8].parse::<f64>().unwrap());
                coats += 1;
            }
            "offspring" => {
                let mut a = Mob::new(test_type(NAME), 1, [0.; 3]);
                let mut b = Mob::new(test_type(NAME), 2, [0.; 3]);
                a.variant = 1;
                b.variant = 4;
                let mut counts = [0_i32; 6];
                let mut rng = Rng::seeded(42);
                let biome = game.world.biome([8, 80, 8]);
                for _ in 0..4096 {
                    counts[usize::from(vanilla::rabbit::offspring(&a, &b, biome, &mut rng))] += 1;
                }
                for (actual, expected) in counts.into_iter().zip(&f[1..]) {
                    let expected = expected.parse::<i32>().unwrap();
                    assert_eq!(actual == 0, expected == 0);
                    assert!(
                        actual.abs_diff(expected) <= if expected > 1000 { 100 } else { 32 },
                        "{line}: {counts:?}"
                    );
                }
                offspring = true;
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!((frames, feeds, coats), (120, 8, 8));
    assert!(offspring);
    for (age, expected) in [0, -24000].into_iter().zip(loot_sets) {
        let mut mob = Mob::new(test_type(NAME), 1, [0.; 3]);
        mob.set_age(age);
        let mut actual = BTreeSet::new();
        for _ in 0..128 {
            let mut items = BTreeMap::new();
            for stack in loot::mob_drops(&mob, 0, &mut game.rng) {
                *items.entry(stack.item().name()).or_insert(0) += stack.count();
            }
            let drops = items
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(",");
            actual.insert(format!("{{{drops}}}"));
        }
        assert_eq!(actual, expected);
    }
    game.world.shutdown();
}

// Vanilla uses a private stream per rabbit. Replay just the input draws,
// independently of the game's shared random stream and sound effects.
thread_local! {
    static DRAWS: std::cell::RefCell<Option<Vec<(u32, u32)>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn aligned_draw(bound: u32) -> Option<u32> {
    DRAWS.with_borrow_mut(|draws| {
        let draws = draws.as_mut()?;
        let (expected, value) = draws.pop().expect("unexpected rabbit roll");
        assert_eq!(bound, expected, "rabbit roll");
        Some(value)
    })
}

#[test]
fn rabbit_gardens_match_vanilla() {
    if let Some(path) = std::env::var_os("GLOWBERRY_RABBIT_GARDENS") {
        replay_gardens(path, None);
    }
}

#[test]
fn rabbit_farms_match_vanilla() {
    let Some(root) = std::env::var_os("GLOWBERRY_RABBIT_FARMS") else {
        return;
    };
    let root = std::path::Path::new(&root);
    for (name, mode) in [
        ("creative", GameMode::Creative),
        ("spectator", GameMode::Spectator),
    ] {
        replay_gardens(root.join(name).join("mobs.txt"), Some(mode));
    }
}

fn replay_gardens(path: impl AsRef<std::path::Path>, watcher: Option<GameMode>) {
    let (_dir, mut game) = garden();
    let mut rx = join_probe(&mut game, [8.5, 80., 13.5]);
    game.players[0].game_mode = GameMode::Creative;
    let input = std::fs::read_to_string(path).unwrap();
    let mut rows = input.lines().peekable();
    let mut plots = 0;
    let mut seeds = BTreeSet::new();
    // A stroll can cross a chunk boundary. Give the whole sample area the
    // probe's two layers of soil, including under the starting chunk.
    for x in -3..=3 {
        for z in -3..=3 {
            if x != 0 || z != 0 {
                load(&mut game, ChunkPos { x, z });
            }
        }
    }
    for x in -48..64 {
        for z in -48..64 {
            game.world.set_block(BlockPos::new(x, 78, z), block::DIRT);
            game.world
                .set_block(BlockPos::new(x, 79, z), block::GRASS_BLOCK);
        }
    }
    let mut threats = 0;
    game.world.set_block(CROP, block::AIR);

    while let Some(line) = rows.next_if(|s| s.starts_with("flee ")) {
        check_flight(&mut game, &line.split_whitespace().collect::<Vec<_>>());
        threats += 1;
    }
    assert_eq!(threats, if watcher.is_some() { 0 } else { 16 });
    game.players[0].game_mode = watcher.unwrap_or(GameMode::Spectator);
    game.players[0].position = if watcher == Some(GameMode::Creative) {
        [8.5, 80., 30.5]
    } else {
        [8.5, 80., 13.5]
    };
    while let Some(line) = rows.next() {
        let f: Vec<_> = line.split_whitespace().collect();
        assert_eq!(f[0], "garden");
        game.entities.remove_where(|_, s| s.is_mob());
        if f[1] == "step" {
            for x in 0..16 {
                for z in 6..16 {
                    game.world
                        .set_block(BlockPos::new(x, 80, z), block::GRASS_BLOCK);
                }
            }
        }
        let (positions, remainder) = f[6..].as_chunks::<3>();
        assert!(remainder.is_empty(), "{line}");
        let crops: Vec<_> = positions
            .iter()
            .map(|c| {
                let p = BlockPos::new(
                    c[0].parse().unwrap(),
                    c[1].parse().unwrap(),
                    c[2].parse().unwrap(),
                );
                if p.y == 78 {
                    game.world
                        .set_block(BlockPos::new(p.x, 79, p.z), block::AIR);
                }
                game.world
                    .set_block(BlockPos::new(p.x, p.y - 1, p.z), block::FARMLAND);
                game.world
                    .set_block(p, block::CARROTS.with(AGE, 7).unwrap());
                p
            })
            .collect();
        let destination: Vec<_> = rows.next().unwrap().split_whitespace().collect();
        assert_eq!(destination[0], "destination");
        game.next_entity_id = destination[1].parse().unwrap();
        let slot = game.spawn_from_id(
            test_type(NAME),
            [f[2].parse().unwrap(), 80., f[3].parse().unwrap()],
            f[4].parse().unwrap(),
        );
        let mob = game.entities.mob_mut(slot);
        mob.variant = if f[1] == "killer" { 99 } else { 0 };
        mob.on_ground = true;
        game.players[0].tracking.insert(mob.id);
        sounds_and_events(&mut rx);
        let seed = destination[2].parse().unwrap();
        let mut random = glowberry_features::random::CarverRandom::new(seed);
        seeds.insert((f[2], f[3], seed));
        let mut bitten = false;
        let mut detour = false;
        let mut previous_yaw = None;
        let mut frames = 0;
        while let Some(row) = rows.next_if(|s| s.starts_with("rr ") || s.starts_with("tracking ")) {
            if let Some(tracked) = row.strip_prefix("tracking ") {
                let id = game.entities.mob(slot).id;
                if tracked.parse::<bool>().unwrap() {
                    game.players[0].tracking.insert(id);
                } else {
                    game.players[0].tracking.remove(&id);
                }
                continue;
            }
            let r: Vec<_> = row.split_whitespace().collect();
            if f[1] == "patchRegrow" && frames % 100 == 0 {
                game.world
                    .set_block(crops[0], block::CARROTS.with(AGE, 7).unwrap());
            }
            let mut draws = Vec::new();
            for field in &r[13..] {
                let bound = field.parse::<i32>().unwrap();
                if bound == 0 {
                    random.next_f32();
                } else {
                    let value = random.below(bound);
                    detour |= bound == 21;
                    if matches!(bound, 200 | 60 | 21 | 15 | 3) {
                        draws.push((bound as u32, value as u32));
                    }
                }
            }
            draws.reverse();
            DRAWS.set(Some(draws));
            game.entities.mob_mut(slot).hush();
            game.tick_mob(slot, 0);
            let mob = game.entities.mob(slot);
            let ages: String = crops
                .iter()
                .map(|&p| game.world.block(p).get(AGE).unwrap().to_string())
                .collect();
            let ev = sounds_and_events(&mut rx);
            assert_eq!(r[1], f[1]);
            assert_eq!(frames, r[2].parse::<usize>().unwrap());
            assert!(DRAWS.take().unwrap().is_empty(), "missed roll at {row}");
            assert_eq!(ages, r[10], "{row}");
            assert_eq!(ev, r[12], "{row}");
            assert_eq!(delay(mob), r[11].parse::<i32>().unwrap(), "{row}");
            let reversed = check_motion(mob, &r, row, previous_yaw, detour);
            previous_yaw = (!reversed).then_some(mob.yaw);
            if frames == 0 {
                if let Some(crop) = mob.path_target() {
                    assert_eq!(crop.packed().to_string(), destination[3], "{line}");
                } else if destination[3] != "-" {
                    let crop = BlockPos::from_packed(destination[3].parse().unwrap());
                    assert!(
                        crops.contains(&crop)
                            && (crop.x - block_at(mob.pos).x).abs()
                                + (crop.z - block_at(mob.pos).z).abs()
                                <= 1,
                        "{line}"
                    );
                }
            }

            bitten = ages.contains('6');
            frames += 1;
        }
        if !bitten || f[1].starts_with("patch") {
            assert_eq!(frames, f[5].parse::<usize>().unwrap(), "{line}");
        }
        for crop in crops {
            for (y, block) in [
                (crop.y, block::AIR),
                (crop.y - 1, block::AIR),
                (78, block::DIRT),
                (79, block::GRASS_BLOCK),
            ] {
                game.world
                    .set_block(BlockPos::new(crop.x, y, crop.z), block);
            }
        }
        plots += 1;
    }
    if watcher.is_some() {
        assert_eq!(plots, 368);
        for seed in 1000..1100 {
            for (x, z) in [("6.0", "3.5"), ("13.5", "9.5"), ("3.5", "12.0")] {
                assert!(seeds.contains(&(x, z, seed)));
            }
        }
    } else {
        assert_eq!(plots, 250);
        for seed in 0..100 {
            assert!(seeds.contains(&("8.5", "5.0", seed)));
            assert!(seeds.contains(&("12.5", "12.5", seed)));
        }
    }
    game.world.shutdown();
}

fn check_flight(game: &mut Game, fields: &[&str]) {
    game.entities.remove_where(|_, s| s.is_mob());
    let distance = fields[2].parse::<f64>().unwrap();
    let player = fields[1] == "player";
    game.players[0].game_mode = if player {
        GameMode::Survival
    } else {
        GameMode::Creative
    };
    if !player {
        let other = game.spawn_from_id(
            test_type(&format!("minecraft:{}", fields[1])),
            [8.5, 80., 8.5 + distance],
            0.,
        );
        game.entities.mob_mut(other).no_ai = true;
    }
    let slot = game.spawn_from_id(test_type(NAME), [8.5, 80., 8.5], 0.);
    game.entities.mob_mut(slot).on_ground = true;
    // The random escape point differs. Check that the rabbit moves away
    // from the threat, including the controls just outside each range.
    game.rng = Rng::seeded(42);
    for tick in 0..40 {
        if player {
            game.players[0].position = [8.5, 80., 8.5 + distance.max(12. - f64::from(tick) * 0.5)];
        }
        game.tick_mob(slot, 0);
    }
    let x = fields[3].parse::<f64>().unwrap();
    let z = fields[4].parse::<f64>().unwrap();
    assert_eq!(
        game.entities.mob(slot).pos[2] < 8.5,
        (x - 8.5).hypot(z - 8.5 - distance) > distance,
        "{fields:?}"
    );
}

#[test]
fn rabbit_flees_the_nearer_player() {
    let (_dir, mut game) = garden();
    let _far = join_probe(&mut game, [8.5, 80., 2.5]);
    let _near = join_probe(&mut game, [8.5, 80., 11.5]);
    let slot = game.spawn_from_id(test_type(NAME), [8.5, 80., 8.5], 0.);
    assert!(game.rabbit_goal(slot, None).unwrap().feet[2] < 8.5);
    game.world.shutdown();
}
