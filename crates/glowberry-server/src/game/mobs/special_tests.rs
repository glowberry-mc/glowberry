use super::*;
use crate::{
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    rng::Rng,
};
use glowberry_anvil::Difficulty;
use glowberry_data::{
    ItemId, SoundEventId, block,
    property::{AXIS, Axis, Direction},
};
use vanilla::{creaking, phantom};

const CHUNK: ChunkPos = ChunkPos { x: 0, z: 0 };
const HEART: BlockPos = BlockPos::new(8, -59, 8);

fn plot() -> (TestWorld, Game, crate::net::OutboundReceiver) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-special-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, CHUNK);
    game.world.set_day_time(18000);
    game.world.set_difficulty(Difficulty::Hard);
    game.rng = Rng::seeded(42);
    let client = join_probe(&mut game, [8.5, -60., 3.5]);
    game.players[0].game_mode = GameMode::Survival;
    (dir, game, client)
}

fn strike(game: &mut Game, slot: Slot) {
    let p = &game.players[0];
    assert!(game.damage_mob(
        slot,
        1.,
        "minecraft:player_attack",
        Some((p.entity_id, p.position)),
        0,
        false
    ));
}

fn place_heart(game: &mut Game, axis: Axis) {
    game.world.set_block(HEART, block::CREAKING_HEART);
    game.world
        .set_block(BlockPos::new(8, -60, 8), block::PALE_OAK_LOG);
    game.world.set_block(
        BlockPos::new(8, -58, 8),
        block::PALE_OAK_LOG.with(AXIS, axis).unwrap(),
    );
    game.tick_heart(HEART);
}

fn linked_tree(game: &mut Game) -> Slot {
    place_heart(game, Axis::Y);
    for _ in 0..1000 {
        if let Some(slot) = game
            .entities
            .mob_slots()
            .find(|&s| creaking::home(game.entities.mob(s)) == Some(HEART))
        {
            return slot;
        }
        game.tick_hearts();
    }
    panic!("no creaking");
}

#[test]
fn encounters_reload_and_dawn_unlinks_the_heart() {
    let (dir, mut game, _client) = plot();
    let tree = linked_tree(&mut game);
    let mut ids = vec![game.entities.mob(tree).uuid.as_u128()];
    for kind in [phantom::NAME, "minecraft:endermite", "minecraft:silverfish"] {
        let slot = game
            .summon(kind, [4., -56., 4.], Compound::new().with("Lifetime", 2399))
            .unwrap();
        ids.push(game.entities.mob(slot).uuid.as_u128());
    }
    game.shutdown_entities();
    game.world.shutdown();
    let mut game = open_game(&dir.0);
    load(&mut game, CHUNK);
    let slots: Vec<_> = ids
        .iter()
        .map(|&id| game.entities.find_mob_by_uuid(id).unwrap())
        .collect();
    assert_eq!(creaking::home(game.entities.mob(slots[0])), Some(HEART));
    assert!(!game.unlink_creaking(slots[0]));
    game.tick_mob(slots[2], 11);
    assert_eq!(game.entities.mob(slots[2]).death_ticks, 20);
    game.world.set_day_time(6000);
    game.tick_hearts();
    assert_eq!(game.entities.mob(slots[0]).death_ticks, 20);
    assert!(game.world.block_entity(HEART).is_none());
}

#[test]
fn watched_creaking_stops_until_the_view_is_blocked() {
    let (_dir, mut game, _client) = plot();
    let tree = linked_tree(&mut game);
    game.entities.mob_mut(tree).pos = [8.5, -60., 6.5];
    game.players[0].yaw = 0.;
    game.players[0].pitch = 0.;
    let hostile = game.entities.mob(tree).ty.hostile.as_ref().unwrap();
    game.creaking_goal(tree, hostile);
    assert_eq!(game.entities.mob(tree).state[..2], [1, 1]);
    for y in -60..=-58 {
        game.world.set_block(BlockPos::new(8, y, 5), block::STONE);
    }
    game.creaking_goal(tree, hostile);
    assert_eq!(game.entities.mob(tree).state[..2], [0, 1]);
}

#[test]
fn special_mobs_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_SPECIAL_TRACE") else {
        return;
    };
    let (_dir, mut game, _client) = plot();
    let tree = linked_tree(&mut game);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["size", name, w, h, eye, hp] => {
                let ty = crate::entity::mob::test_type(name);
                let mob = Mob::new(ty, 1, [0.; 3]);
                assert_eq!(
                    mob.dimensions().map(|v| v as f32),
                    [w, h, eye].map(|v| v.parse::<f32>().unwrap())
                );
                assert_eq!(mob.health, hp.parse::<f32>().unwrap());
            }
            ["expire", ticks] => {
                let slot = game
                    .summon(
                        "minecraft:endermite",
                        [1., -60., 1.],
                        Compound::new().with("NoAI", 1i8),
                    )
                    .unwrap();
                for tick in 1..=ticks.parse::<i32>().unwrap() {
                    game.tick_mob(slot, 11);
                    assert_eq!(
                        game.entities.mob(slot).death_ticks == 20,
                        tick == ticks.parse::<i32>().unwrap()
                    );
                }
            }
            ["call", ticks] => {
                let pos = BlockPos::new(2, -61, 2);
                game.world.set_block(pos, block::INFESTED_STONE);
                let fish = game
                    .summon("minecraft:silverfish", [2., -60., 2.], Compound::new())
                    .unwrap();
                strike(&mut game, fish);
                for _ in 0..ticks.parse::<usize>().unwrap() {
                    assert_eq!(game.world.block(pos), block::INFESTED_STONE);
                    game.tick_silverfish(fish);
                }
                assert_eq!(game.world.block(pos), block::AIR);
            }
            ["sight", blocked, moving, active] => {
                game.entities.mob_mut(tree).pos = [8.5, -60., 6.5];
                game.players[0].yaw = 0.;
                game.players[0].pitch = 0.;
                if *blocked == "true" {
                    for y in -60..=-58 {
                        game.world.set_block(BlockPos::new(8, y, 5), block::STONE);
                    }
                }
                let hostile = game.entities.mob(tree).ty.hostile.as_ref().unwrap();
                game.creaking_goal(tree, hostile);
                let flags = game.entities.mob(tree).state;
                assert_eq!(
                    (flags[0] == 0, flags[1] != 0),
                    (*moving == "true", *active == "true"),
                    "{line}"
                );
            }
            ["linked", hp, resin] => {
                strike(&mut game, tree);
                assert_eq!(game.entities.mob(tree).health, hp.parse::<f32>().unwrap());
                let mut count = 0;
                game.world.loaded(CHUNK).unwrap().find_blocks(
                    -61..=-57,
                    |s| s.block() == block::RESIN_CLUMP.block(),
                    |_, _, _| count += 1,
                );
                assert_eq!(count > 0, *resin == "true");
            }
            ["dawn", removed] => {
                let (_dir, mut day, _client) = plot();
                let second = linked_tree(&mut day);
                day.world.set_day_time(1000);
                for tick in 1..=26 {
                    day.tick_hearts();
                    if tick < 22 {
                        assert_ne!(day.entities.mob(second).death_ticks, 20);
                    }
                }
                assert_eq!(
                    day.entities.mob(second).death_ticks == 20,
                    *removed == "true"
                );
            }
            ["break", "0"] => {
                game.world.set_block(HEART, block::AIR);
                assert!(game.unlink_creaking(tree));
            }
            _ => panic!("{line}"),
        }
    }
}

#[test]
fn special_blocks_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_SPECIAL_BLOCKS") else {
        return;
    };
    let (_dir, mut game, _client) = plot();
    game.world.set_difficulty(Difficulty::Peaceful);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        match line.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["heart", time, axis, state] => {
                game.world
                    .set_day_time(if *time == "noon" { 6000 } else { 18000 });
                place_heart(
                    &mut game,
                    match *axis {
                        "x" => Axis::X,
                        "y" => Axis::Y,
                        _ => Axis::Z,
                    },
                );
                assert_eq!(
                    game.world.block(HEART).0,
                    state.parse::<u16>().unwrap(),
                    "{line}"
                );
            }
            ["mine", mode, count] => {
                game.world.set_difficulty(Difficulty::Normal);
                game.players[0].game_mode = if *mode == "creative" {
                    GameMode::Creative
                } else {
                    GameMode::Survival
                };
                game.players[0].inventory.set_slot(
                    HOTBAR.start,
                    ItemStack::new(
                        ItemId::from_name("minecraft:diamond_pickaxe").unwrap(),
                        1,
                        None,
                    ),
                );
                game.world.set_block(HEART, block::INFESTED_STONE);
                assert!(game.destroy_block(0, HEART));
                assert_eq!(
                    game.entities.mob_slots().count(),
                    count.parse::<usize>().unwrap()
                );
            }
            _ => panic!("{line}"),
        }
    }
}

#[test]
#[ignore = "generates a stronghold and nine carved chunks"]
fn portal_room_spawns_silverfish() {
    let (_dir, mut game, _client) = plot();
    let (centre, mut chunk, pos) = crate::world::portal_room(42);
    load(&mut game, centre);
    for y in pos.y - 4..=pos.y + 4 {
        for x in 0..16 {
            for z in 0..16 {
                game.world.set_block(
                    BlockPos::new(centre.x * 16 + x, y, centre.z * 16 + z),
                    chunk.block(x as usize, y, z as usize),
                );
            }
        }
    }
    let data = chunk
        .remove_block_entity(crate::block_entity::LocalPos::from_block(pos).unwrap())
        .unwrap();
    game.world.set_block_entity(pos, data);
    game.players[0].position = [pos.x as f64 + 7., pos.y as f64, pos.z as f64];
    for _ in 0..100 {
        game.tick_spawners();
        if game
            .entities
            .mob_slots()
            .any(|s| game.entities.mob(s).type_id.name() == "minecraft:silverfish")
        {
            return;
        }
    }
    panic!("no silverfish from portal room at {pos:?}");
}

#[test]
fn a_cat_breaks_a_dive_and_daylight_burns_the_phantom() {
    let (_dir, mut game, _client) = plot();
    let bird = game
        .summon(phantom::NAME, [8.5, -50., 3.5], Compound::new())
        .unwrap();
    let player = game.players[0].entity_id;
    game.entities.mob_mut(bird).goal_target = player;
    game.fly_phantom(bird);
    assert!(game.entities.mob(bird).vel[1] < 0.);
    game.summon("minecraft:cat", [7.5, -60., 3.5], Compound::new())
        .unwrap();
    game.fly_phantom(bird);
    assert_eq!(game.entities.mob(bird).goal_target, 0);
    game.world.set_day_time(6000);
    for _ in 0..300 {
        game.tick_exposed_fire(bird);
        if game.entities.mob(bird).fire > 0 {
            return;
        }
    }
    panic!("exposed phantom never caught fire");
}

#[test]
fn player_kills_drop_membranes() {
    let (_dir, mut game, _client) = plot();
    let p = &game.players[0];
    let attacker = Some((p.entity_id, p.position));
    for _ in 0..32 {
        let slot = game
            .summon(phantom::NAME, [8., -58., 3.], Compound::new())
            .unwrap();
        game.damage_mob(slot, 40., "minecraft:player_attack", attacker, 0, false);
        if game.entities.slots().any(|item| {
            game.entities.item(item).stack.item().name() == "minecraft:phantom_membrane"
        }) {
            return;
        }
    }
    panic!("no phantom membrane");
}

#[test]
fn an_invulnerable_mite_does_not_lure_endermen() {
    let (_dir, mut game, _client) = plot();
    game.players[0].game_mode = GameMode::Creative;
    let mite = game
        .summon("minecraft:endermite", [7., -60., 8.], Compound::new())
        .unwrap();
    game.entities.mob_mut(mite).flags.set_invulnerable();
    let hunter = game
        .summon("minecraft:enderman", [8., -60., 8.], Compound::new())
        .unwrap();
    for _ in 0..100 {
        game.tick();
        assert_eq!(game.entities.mob(hunter).goal_target, 0);
    }
}

#[test]
fn an_enderman_bites_a_visible_mite() {
    let (_dir, mut game, _client) = plot();
    game.players[0].game_mode = GameMode::Creative;
    let mite = game
        .summon("minecraft:endermite", [7., -60., 8.], Compound::new())
        .unwrap();
    let hunter = game
        .summon("minecraft:enderman", [8., -60., 8.], Compound::new())
        .unwrap();
    let hostile = game.entities.mob(hunter).ty.hostile.as_ref().unwrap();
    for _ in 0..100 {
        game.enderman_goal(hunter, hostile);
        if game.entities.mob(mite).health < 8. {
            break;
        }
    }
    assert!(game.entities.mob(mite).health < 8.);
}

#[test]
fn hiding_preserves_the_axis_and_griefing_controls_the_call() {
    use glowberry_anvil::gamerules::{RuleValue, find_rule};
    let (_dir, mut game, _client) = plot();
    let pos = BlockPos::new(8, -61, 8);
    let rock = block::DEEPSLATE.with(AXIS, Axis::X).unwrap();
    game.world.set_block(pos, rock);
    let fish = game
        .summon("minecraft:silverfish", [8.5, -60., 8.5], Compound::new())
        .unwrap();
    for _ in 0..400 {
        if game.tick_silverfish(fish) {
            break;
        }
    }
    assert_eq!(
        game.world.block(pos),
        block::INFESTED_DEEPSLATE.with(AXIS, Axis::X).unwrap()
    );
    game.world
        .set_game_rule(find_rule("mob_griefing").unwrap(), RuleValue::Bool(false));
    let caller = game
        .summon("minecraft:silverfish", [8.5, -60., 8.5], Compound::new())
        .unwrap();
    strike(&mut game, caller);
    for _ in 0..10 {
        game.tick_silverfish(caller);
    }
    assert_eq!(game.world.block(pos), rock);
    assert_eq!(game.entities.mob_slots().count(), 2);
}

#[test]
fn heart_encounters_match_vanilla() {
    let Ok(path) = std::env::var("GLOWBERRY_HEART_TRACE") else {
        return;
    };
    let (_dir, mut game, _client) = plot();
    let tree = linked_tree(&mut game);
    let hostile = game.entities.mob(tree).ty.hostile.as_ref().unwrap();
    game.players[0].yaw = 0.;
    game.players[0].pitch = 0.;
    game.players[0].position = [7.5, -60., 2.5];
    let mut now = 0;
    let mut last_resin = 0;
    let mut previous_count = 0;
    let mut rows = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        rows += 1;
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["cone", deg, result] | ["wall", deg, result] => {
                let (angle, wall) = if fields[0] == "cone" {
                    (deg.parse::<f64>().unwrap().to_radians(), block::AIR)
                } else {
                    (
                        0.,
                        match *deg {
                            "minecraft:air" => block::AIR,
                            "minecraft:glass" => block::GLASS,
                            "minecraft:stone" => block::STONE,
                            _ => panic!("{line}"),
                        },
                    )
                };
                for y in -60..=-58 {
                    game.world.set_block(BlockPos::new(7, y, 4), wall);
                }
                let mob = game.entities.mob_mut(tree);
                mob.pos = [7.5 - 6. * angle.sin(), -60., 2.5 + 6. * angle.cos()];
                mob.state[..2].fill(0);
                game.creaking_goal(tree, hostile);
                assert_eq!(
                    game.entities.mob(tree).state[0] == 0,
                    result.ends_with("=true"),
                    "{line}"
                );
            }
            ["time", time, expected] => {
                game.world.set_day_time(time.parse().unwrap());
                game.tick_heart(HEART);
                assert_eq!(
                    game.world.block(HEART).get_str("creaking_heart_state"),
                    Some(*expected),
                    "{line}"
                );
            }
            ["root", kind, expected] => {
                let log = match *kind {
                    "minecraft:stripped_pale_oak_log" => block::STRIPPED_PALE_OAK_LOG,
                    "minecraft:pale_oak_wood" => block::PALE_OAK_WOOD,
                    _ => panic!("{line}"),
                };
                let pos = BlockPos::new(12, -59, 12);
                for y in [-60, -58] {
                    game.world.set_block(BlockPos::new(12, y, 12), log);
                }
                game.world.set_block(pos, block::CREAKING_HEART);
                game.tick_heart(pos);
                assert_eq!(
                    game.world.block(pos).get_str("creaking_heart_state"),
                    Some(*expected),
                    "{line}"
                );
                game.world.set_block(pos, block::AIR);
            }
            ["hit", tick, accepted, resin] => {
                game.world.set_day_time(18000);
                game.entities.mob_mut(tree).pos = [8.5, -60., 12.5];
                if now == 0 {
                    game.tick_heart(HEART);
                }
                while now < tick.parse::<usize>().unwrap() {
                    game.unlink_creaking(tree);
                    game.tick_hearts();
                    now += 1;
                }
                let player = &game.players[0];
                let ok = game.damage_mob(
                    tree,
                    1.,
                    "minecraft:player_attack",
                    Some((player.entity_id, player.position)),
                    0,
                    false,
                );
                assert_eq!(ok, *accepted == "accepted=true", "{line}");
                let expected = resin
                    .strip_prefix("resin_faces=")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut count = 0;
                game.world.loaded(CHUNK).unwrap().find_blocks(
                    -63..=-55,
                    |s| s.block() == block::RESIN_CLUMP.block(),
                    |_, _, _| count += 1,
                );
                assert_eq!(count > previous_count, expected > last_resin, "{line}");
                previous_count = count;
                last_resin = expected;
            }
            ["comparator" | "level", offset, signal] => {
                let offset = offset.parse::<f64>().unwrap();
                game.entities.mob_mut(tree).pos = if fields[0] == "level" {
                    [8.5 + offset, -59., 8.5]
                } else {
                    [8.5, -60., 8.5 + offset]
                };
                game.tick_hearts();
                let level = blocks!(game);
                let state = level.block(HEART);
                assert_eq!(
                    (level.behaviour(state).comparator_output)(
                        &level,
                        HEART,
                        state,
                        Direction::North
                    ),
                    signal.parse::<u8>().unwrap(),
                    "{line}"
                );
            }
            ["leash35" | "leash34.2", removed] => {
                let (_dir, mut game, _client) = plot();
                let tree = linked_tree(&mut game);
                game.entities.mob_mut(tree).pos = if fields[0] == "leash35" {
                    [8.5, -60., 43.5]
                } else {
                    [8.5, -59., 42.7]
                };
                for _ in 0..30 {
                    game.tick_hearts();
                }
                assert_eq!(
                    game.entities.mob(tree).death_ticks == 20,
                    *removed == "removed=true"
                );
            }
            ["phantom" | "fixed", side, target] => {
                let (_dir, mut flight, _client) = plot();
                let offset = side.trim_start_matches("side").parse::<f64>().unwrap();
                flight.players[0].position = [8.5, -60., 3.5 + offset];
                let bird = flight
                    .summon(phantom::NAME, [8.5, -40., 3.5], Compound::new())
                    .unwrap();
                for _ in 0..200 {
                    flight.fly_phantom(bird);
                    let mob = flight.entities.mob_mut(bird);
                    mob.ticks += 1;
                    if fields[0] == "phantom" {
                        for a in 0..3 {
                            mob.pos[a] += mob.vel[a];
                        }
                    } else {
                        mob.vel = [0.; 3];
                    }
                }
                assert_eq!(
                    flight.entities.mob(bird).goal_target != 0,
                    *target == "target=true",
                    "{line}"
                );
            }
            _ => panic!("{line}"),
        }
    }
    assert!(matches!(rows, 50 | 53), "{rows} rows");
}

#[test]
fn mining_a_heart_credits_one_kill_before_the_body_crumbles() {
    use glowberry_data::{advancements as tree, stat_type};
    let (_dir, mut game, _client) = plot();
    let slot = linked_tree(&mut game);
    assert!(game.destroy_block(0, HEART));
    let p = &game.players[0];
    assert_eq!(
        p.statistics
            .get(stat_type::KILLED, game.entities.mob(slot).type_id.0),
        1
    );
    assert!(
        p.progress
            .done(tree::find("minecraft:adventure/kill_a_mob").unwrap())
    );
    assert!(
        tree::get(tree::find("minecraft:adventure/kill_all_mobs").unwrap())
            .criteria()
            .any(|id| tree::criterion_name(id) == creaking::NAME && p.progress.saved.has(id))
    );
    for tick in 1..=45 {
        game.tick_mob(slot, 0);
        assert_eq!(game.entities.mob(slot).death_ticks == 20, tick == 45);
    }
}

#[test]
fn natural_heart_still_rewards_mining_with_monsters_disabled() {
    use glowberry_anvil::gamerules::{RuleValue, find_rule};
    use glowberry_data::property::NATURAL;
    let (_dir, mut game, _client) = plot();
    assert!(
        game.world
            .set_game_rule(find_rule("spawn_monsters").unwrap(), RuleValue::Bool(false))
    );
    place_heart(&mut game, Axis::Y);
    let state = game.world.block(HEART).with(NATURAL, true).unwrap();
    game.world.set_block(HEART, state);
    for _ in 0..200 {
        game.tick_hearts();
    }
    assert!(game.world.block_entity(HEART).is_none());
    game.players[0].game_mode = GameMode::Creative;
    assert!(game.destroy_block(0, HEART));
    assert_eq!(game.entities.orb_slots().count(), 0);
    game.world.set_block(HEART, state);
    game.players[0].game_mode = GameMode::Survival;
    assert!(game.destroy_block(0, HEART));
    assert!((20..=24).contains(&orb_points(&game)));
}

#[test]
fn player_tnt_breaks_a_natural_heart_and_credits_its_creaking() {
    use glowberry_data::{property::NATURAL, stat_type};
    let (_dir, mut game, _client) = plot();
    let tree = linked_tree(&mut game);
    let state = game.world.block(HEART).with(NATURAL, true).unwrap();
    game.world.set_block(HEART, state);
    game.players[0].position = [0., -60., 0.];
    let id = game.next_entity_id;
    game.prime_tnt(
        BlockPos::new(9, -59, 8),
        1,
        0.,
        Some(game.players[0].entity_id),
    );
    game.tick_tnt(game.entities.by_id(id).unwrap());
    assert!(game.world.block(HEART).data().is_air());
    assert_eq!(game.entities.mob(tree).state[3], 45);
    assert_eq!(
        game.players[0]
            .statistics
            .get(stat_type::KILLED, game.entities.mob(tree).type_id.0),
        1
    );
    assert!((20..=24).contains(&orb_points(&game)));
}

fn orb_points(game: &Game) -> i32 {
    game.entities
        .orb_slots()
        .map(|slot| {
            let orb = game.entities.orb(slot);
            orb.points * orb.count
        })
        .sum()
}

#[test]
fn loaded_heart_waits_thirty_ticks_for_a_missing_creaking() {
    let (_dir, mut game, _client) = plot();
    game.players[0].game_mode = GameMode::Spectator;
    place_heart(&mut game, Axis::Y);
    for _ in 0..200 {
        game.tick_hearts();
    }
    assert!(game.world.block_entity(HEART).is_none());
    game.players[0].game_mode = GameMode::Creative;
    let slot = linked_tree(&mut game);
    game.entities.mob_mut(slot).death_ticks = 20;
    for tick in 1..=30 {
        game.tick_hearts();
        assert_eq!(game.world.block_entity(HEART).is_some(), tick < 30);
    }
}

#[test]
fn heart_feedback_outlasts_the_hit_cooldown() {
    use glowberry_data::packets::play::clientbound as ids;
    use glowberry_protocol::Reader;
    let (_dir, mut game, mut out) = plot();
    let tree = linked_tree(&mut game);
    let id = game.entities.mob(tree).id;
    game.entities.mob_mut(tree).pos = [8.5, -60., 12.5];
    game.players[0].tracking.insert(id);
    while out.try_recv().is_ok() {}
    game.sync_mob(tree, true);
    let mut events = Vec::new();
    let mut sounds = Vec::new();
    let trail = StaticRegistry::get("minecraft:particle_type")
        .unwrap()
        .id_of("minecraft:trail")
        .unwrap() as i32;
    for tick in 0..=100 {
        if tick > 0 {
            game.unlink_creaking(tree);
            game.tick_hearts();
        }
        if matches!(tick, 0 | 8) {
            strike(&mut game, tree);
        }
        let mut particles = 0;
        while let Ok(body) = out.try_recv() {
            let mut r = Reader::new(&body);
            match r.varint().unwrap() {
                ids::LEVEL_PARTICLES if r.varint().unwrap() == trail => {
                    r.bytes(24).unwrap();
                    let colour = u32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap());
                    assert_eq!(colour, if particles == 0 { 0x5f5f5f } else { 0xfc7812 });
                    assert!(r.varint().unwrap() > 0);
                    assert!(r.bool().unwrap());
                    r.bytes(49).unwrap();
                    particles += r.varint().unwrap();
                }
                ids::ENTITY_EVENT => {
                    r.bytes(4).unwrap();
                    events.push((tick, r.u8().unwrap()));
                }
                ids::SOUND
                    if SoundEventId((r.varint().unwrap() - 1) as u16).name()
                        == "minecraft:block.creaking_heart.hurt" =>
                {
                    sounds.push(tick)
                }
                _ => {}
            }
        }
        assert_eq!(
            particles,
            match tick {
                0 => 20,
                1..=50 => 2,
                _ => 0,
            },
            "tick {tick}"
        );
    }
    assert_eq!(events, [(0, 60), (0, 66), (8, 66)]);
    assert_eq!(sounds, [1, 11, 21, 31, 41, 51, 61, 71, 81, 91]);
}

#[test]
fn awake_heart_spreads_waterlogged_resin_on_stripped_wood() {
    use glowberry_data::property::{CREAKING_HEART_STATE, HeartActivity, WATERLOGGED};
    let (_dir, mut game, _client) = plot();
    let slot = linked_tree(&mut game);
    for y in [-60, -58] {
        let at = BlockPos::new(8, y, 8);
        game.world.set_block(at, block::STRIPPED_PALE_OAK_WOOD);
        for dir in glowberry_protocol::packets::block::DIRECTIONS_3D {
            let next = crate::block::relative(at, dir);
            if next != HEART {
                game.world.set_block(next, block::WATER);
            }
        }
    }
    for activity in [HeartActivity::Dormant, HeartActivity::Awake] {
        game.world.set_block(
            HEART,
            block::CREAKING_HEART
                .with(CREAKING_HEART_STATE, activity)
                .unwrap(),
        );
        strike(&mut game, slot);
        let mut clumps = 0;
        game.world.loaded(CHUNK).unwrap().find_blocks(
            -61..=-57,
            |s| s.block() == block::RESIN_CLUMP.block() && s.get(WATERLOGGED) == Some(true),
            |_, _, _| clumps += 1,
        );
        assert_eq!(clumps > 0, activity == HeartActivity::Awake);
        for _ in 0..100 {
            game.unlink_creaking(slot);
            game.tick_hearts();
        }
    }
}

#[test]
fn phantom_search_uses_scaled_bounds_and_sixty_tick_intervals() {
    let (_dir, mut game, _client) = plot();
    let slot = game
        .summon(
            phantom::NAME,
            [8.5, -40., 3.5],
            Compound::new().with("size", 5),
        )
        .unwrap();
    let width = game.entities.mob(slot).dimensions()[0];
    assert!((width - 0.9 * 1.75).abs() < 1e-6);
    game.players[0].position[0] += 17.2;
    game.fly_phantom(slot);
    assert_eq!(game.entities.mob(slot).goal_target, 0);
    game.players[0].position[0] -= 0.2;
    for tick in 1..=60 {
        game.entities.mob_mut(slot).ticks = tick;
        game.fly_phantom(slot);
        assert_eq!(game.entities.mob(slot).goal_target != 0, tick == 60);
    }
}

#[test]
fn only_magic_calls_silverfish_without_an_attacker() {
    let (_dir, mut game, _client) = plot();
    for (source, wait) in [("minecraft:magic", 10), ("minecraft:indirect_magic", 0)] {
        let slot = game
            .summon("minecraft:silverfish", [8.5, -60., 3.5], Compound::new())
            .unwrap();
        assert!(game.damage_mob(slot, 1., source, None, 0, false));
        assert_eq!(game.entities.mob(slot).state[0], wait);
    }
}

#[test]
fn shore_zombie_horses_need_body_armour_in_daylight() {
    use super::{aquatic::tests::Sample, dolphin::tests::group, frog::tests::run};
    use crate::loot::farm_stack;

    let Some(text) = super::aquatic::tests::shore() else {
        return;
    };
    let (_dir, mut game) = super::frog::tests::arena();
    for ((how, _), lines) in group(&text, "sun", 1) {
        game.world
            .set_day_time(if how == "night" { 18000 } else { 6000 });
        let mut times = Sample::default();
        for f in lines {
            game.entities.remove_where(|_, _| true);
            let slot = game
                .summon("minecraft:zombie_horse", [8.5, 80., 8.5], Compound::new())
                .unwrap();
            let horse = game.entities.mob_mut(slot);
            horse.no_ai = true;
            match how {
                "helmet" => horse.equip_loot("head", &farm_stack("iron_helmet", 1)),
                "armour" => horse.equip_loot("body", &farm_stack("iron_horse_armor", 1)),
                "saddle" => horse.equip_loot("saddle", &farm_stack("saddle", 1)),
                _ => {}
            }
            let ticks = (1..=160).find(|_| {
                run(&mut game, slot);
                game.entities.mob(slot).fire > 0
            });
            if let Some(t) = ticks {
                assert_eq!(game.entities.mob(slot).fire, 160);
                assert_ne!(f[4], "0", "{how} lit at {t}");
            }
            times.record(f64::from(ticks.unwrap_or(160)), f[3].parse().unwrap());
        }
        times.compare(how, 0., 15.);
    }
}
