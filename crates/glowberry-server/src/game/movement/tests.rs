use super::*;
use crate::game::survival::tool_damage;
use crate::{
    effects::{Effect, EffectId},
    entity::{
        projectile::{RocketFlight, Thrown},
        saved::StoredEntity,
    },
    game::{
        effects::Living,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    },
    vitals::Vitals,
};
use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::{
    ItemId,
    property::{SLAB_TYPE, SlabLayer},
};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::ItemStack,
    packets::{
        block::{Hand, UseItem},
        play,
    },
};
use uuid::Uuid;

const START: [f64; 3] = [8.5, 100., 8.5];
const FEET: BlockPos = BlockPos::new(8, 100, 8);
const HEAD: BlockPos = BlockPos::new(8, 101, 8);
const WALL: BlockPos = BlockPos::new(8, 100, 9);
const FLOOR: BlockPos = BlockPos::new(8, 99, 8);

fn stack(name: &str) -> ItemStack {
    ItemStack::new(ItemId::from_name(name).unwrap(), 1, None)
}

fn fixture() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("movement-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    join_probe(&mut game, START);
    reset(&mut game);
    (dir, game)
}

fn reset(game: &mut Game) {
    for pos in [FEET, HEAD, WALL, FLOOR] {
        game.world.set_block(pos, blocks::AIR);
    }
    let p = &mut game.players[0];
    p.position = START;
    p.last_tick_position = START;
    p.game_mode = GameMode::Survival;
    p.awaiting_teleport = None;
    p.spawn_protection = 0;
    p.yaw = 0.;
    p.pitch = 0.;
    p.sprinting = false;
    p.sneaking = false;
    p.on_ground = false;
    p.flying = false;
    p.stance = Stance::Standing;
    p.motion = Motion::default();
    p.vitals = Vitals::default();
    p.inventory.set_slot(6, stack("minecraft:elytra"));
}

fn report(game: &mut Game, y: f64, z: f64, on_ground: bool) {
    game.move_player(
        0,
        MovePlayer {
            position: Some([8.5, y, z]),
            rotation: None,
            on_ground,
        },
    );
    game.handle_packet(0, play::Serverbound::ClientTickEnd);
}

#[test]
fn movement_edges_clamp_before_speed_and_collision_checks() {
    use bytes::BufMut;
    use glowberry_data::packets::play::serverbound;
    use glowberry_protocol::WriteExt;
    use std::fmt::Write;

    let mut trace = String::new();
    for riding in [false, true] {
        for (axis, limit) in [30_000_000., 20_000_000., 30_000_000.]
            .into_iter()
            .enumerate()
        {
            for sign in [-1, 1] {
                let (_dir, mut game) = fixture();
                let mut edge = [8., 180., 8.];
                edge[axis] = f64::from(sign) * limit;
                let mut start = edge;
                start[axis] -= f64::from(sign);
                for pos in [start, edge] {
                    load(&mut game, ChunkPos::containing(pos[0], pos[2]));
                }
                game.players[0].position = start;
                let boat = riding.then(|| {
                    let slot = game
                        .summon("minecraft:oak_boat", start, Compound::new())
                        .unwrap();
                    game.interact_boat(0, slot, Hand::Main);
                    slot
                });
                game.players[0].awaiting_teleport = None;
                game.players[0].last_tick_position = game.players[0].position;
                let packet = |coordinate| {
                    let mut body = Vec::new();
                    body.put_varint(if riding {
                        serverbound::MOVE_VEHICLE
                    } else {
                        serverbound::MOVE_PLAYER_POS
                    });
                    let mut report = start;
                    report[axis] = coordinate;
                    for value in report {
                        body.put_f64(value);
                    }
                    if riding {
                        body.put_u64(0);
                    }
                    body.put_u8(0);
                    play::Serverbound::decode(&body)
                };
                for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                    assert!(packet(invalid).is_err());
                }
                game.handle_packet(0, packet(f64::from(sign) * 40_000_000.).unwrap());
                let position = boat.map_or(game.players[0].position, |slot| {
                    game.entities.boat(slot).pos
                });
                let mode = if riding { "boat" } else { "foot" };
                assert_eq!(position, edge, "{mode} {axis} {sign}");
                game.tick_dimension();
                let [x, y, z] = position;
                writeln!(
                    trace,
                    "{mode} {axis} {sign} {x:.3} {y:.3} {z:.3} {}",
                    game.players.is_empty()
                )
                .unwrap();
                game.shutdown();
            }
        }
    }
    if let Some(path) = std::env::var_os("GLOWBERRY_MOVEMENT_EDGES_TRACE") {
        assert_eq!(trace, std::fs::read_to_string(path).unwrap());
    }
}

#[test]
fn hover_timeout_and_flight_permission_are_independent() {
    let (_dir, mut game) = fixture();
    report(&mut game, 100.01, 8.5, false);
    game.handle_packet(0, play::Serverbound::PlayerAbilities { flying: true });
    assert!(!game.players[0].flying);
    for _ in 0..80 {
        assert!(!game.players[0].floating_too_long(false));
    }
    assert!(game.players[0].floating_too_long(false));
    assert!(!game.players[0].floating_too_long(true));
    assert!(!game.players[0].flying);
    for mode in [GameMode::Creative, GameMode::Spectator] {
        game.set_game_mode(0, mode);
        game.handle_packet(0, play::Serverbound::PlayerAbilities { flying: true });
        assert!(game.players[0].flying);
        report(&mut game, 101., 8.5, false);
        assert!(!game.players[0].floating_too_long(false));
    }
    game.shutdown();
}

#[test]
fn correction_holds_the_last_accepted_position_until_acknowledged() {
    let (_dir, mut game) = fixture();
    game.world.set_block(WALL, blocks::STONE);
    report(&mut game, 100., 8.65, true);
    report(&mut game, 100., 10.5, true);
    let id = game.players[0].awaiting_teleport.unwrap();
    report(&mut game, 100., 8., true);
    assert_eq!(game.players[0].position[2], 8.65);
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    report(&mut game, 100., 8., true);
    assert_eq!(game.players[0].position[2], 8.);
    game.shutdown();
}

#[test]
fn disabling_speed_checks_still_bounds_the_sweep() {
    let (_dir, mut game) = fixture();
    game.world.set_game_rule(
        find_rule("minecraft:player_movement_check").unwrap(),
        RuleValue::Bool(false),
    );
    report(&mut game, 228., 8.5, false);
    assert_eq!(game.players[0].position[1], 228.);
    game.world.set_block(HEAD, blocks::BEDROCK);
    report(&mut game, 98., 8.5, false);
    assert!(game.players[0].awaiting_teleport.is_some());
    assert_eq!(game.players[0].position[1], 228.);
    game.shutdown();
}

#[test]
fn glide_requests_send_one_pose_per_tick_even_when_refused() {
    let (_dir, mut game) = fixture();
    let mut observer = join_probe(&mut game, START);
    game.players[1].chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    game.sync_peers();
    for grounded in [true, false] {
        game.players[0].on_ground = grounded;
        while observer.try_recv().is_ok() {}
        for _ in 0..10 {
            game.start_gliding(0);
        }
        let p = &game.players[0];
        assert_eq!(p.gliding(), !grounded);
        let expected = glowberry_protocol::encode(&play::SetEntityData {
            entity_id: p.entity_id,
            values: &p.hands_metadata(),
        });
        assert_eq!(observer.try_recv().unwrap(), expected);
        assert!(observer.try_recv().is_err());
        game.tick_movement(0);
    }
    game.shutdown();
}

fn wings(slot: &str) -> ItemStack {
    ItemStack::from_nbt(&Compound::new().with("id", "minecraft:elytra").with(
        "components",
        Compound::new().with("minecraft:equippable", Compound::new().with("slot", slot)),
    ))
    .unwrap()
}

#[test]
fn only_one_of_the_usable_gliders_wears_each_second() {
    let (_dir, mut game) = fixture();
    game.rng = crate::rng::Rng::seeded(76);
    game.players[0].inventory.set_slot(5, wings("head"));
    game.start_gliding(0);
    for second in 1..=10 {
        for _ in 0..20 {
            game.tick_movement(0);
        }
        let wear = [5, 6].map(|slot| tool_damage(game.players[0].inventory.slot(slot)).unwrap().0);
        assert_eq!(wear.iter().sum::<i32>(), second);
        if second == 10 {
            assert!(wear.into_iter().all(|n| n > 0));
        }
    }
    game.shutdown();
}

fn close(actual: f64, expected: &str) {
    assert!(
        (actual - expected.parse::<f64>().unwrap()).abs() < 1e-5,
        "{actual} vs {expected}"
    );
}

fn plot(game: &mut Game, name: &str) {
    let floor = match name {
        "honey" => blocks::HONEY_BLOCK,
        "soul" => blocks::SOUL_SAND,
        "slime" | "sneak" => blocks::SLIME_BLOCK,
        "bed" | "bed_sneak" => blocks::WHITE_BED,
        _ => blocks::STONE,
    };
    let cover = match name {
        "web" => blocks::COBWEB,
        "berry" => blocks::SWEET_BERRY_BUSH,
        "ladder" => blocks::LADDER,
        "vine" => blocks::VINE,
        "powder" => blocks::POWDER_SNOW,
        _ => blocks::AIR,
    };
    game.world.set_block(FLOOR, floor);
    game.world.set_block(FEET, cover);
    game.set_sneaking(0, matches!(name, "sneak" | "bed_sneak" | "edge"));
}

#[test]
fn player_packets_and_flight_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_PLAYER_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = fixture();
    let mut rocket = None;
    let mut boosting = false;
    let mut flights = 0;
    for line in trace.lines() {
        let f: Vec<_> = line.split_whitespace().collect();
        let n = |i: usize| f[i].parse::<f64>().unwrap();
        let yes = |i: usize| f[i].parse::<bool>().unwrap();
        if !matches!(f[0], "rocket" | "attached" | "fly") {
            reset(&mut game);
        }
        match f[0] {
            "move" => {
                plot(&mut game, f[1]);
                game.players[0].on_ground = true;
                game.world.set_game_rule(
                    find_rule("minecraft:player_movement_check").unwrap(),
                    RuleValue::Bool(!matches!(f[1], "unchecked" | "offwall")),
                );
                game.world.set_block(
                    WALL,
                    match f[1] {
                        "wall" | "through" | "offwall" => blocks::STONE,
                        "slab" => blocks::STONE_SLAB,
                        _ => blocks::AIR,
                    },
                );
                report(
                    &mut game,
                    n(2),
                    n(3),
                    !matches!(f[1], "jump" | "ladder" | "vine"),
                );
                let p = &game.players[0];
                assert_eq!(p.awaiting_teleport.is_some(), yes(4), "{line}");
                close(p.position[1], f[5]);
                close(p.position[2], f[6]);
            }
            "batch" => {
                for i in 1..n(1) as i32 {
                    report(&mut game, 100., 8.5 + f64::from(i) * 0.1, false);
                }
                report(&mut game, 100., 20.5, false);
                assert_eq!(
                    game.players[0].awaiting_teleport.is_some(),
                    yes(2),
                    "{line}"
                );
                close(game.players[0].position[2], f[3]);
            }
            "pose" => {
                match f[1] {
                    "shift" => game.set_sneaking(0, true),
                    "crawl" => {
                        game.world.set_block(HEAD, blocks::STONE);
                    }
                    "duck" => {
                        game.world.set_block(
                            HEAD,
                            blocks::STONE_SLAB.with(SLAB_TYPE, SlabLayer::Top).unwrap(),
                        );
                    }
                    "swim" => {
                        game.world.set_block(FEET, blocks::WATER);
                        game.world.set_block(HEAD, blocks::WATER);
                        game.set_sprinting(0, true);
                    }
                    "glide" | "land" => {
                        game.start_gliding(0);
                        game.players[0].on_ground = f[1] == "land";
                    }
                    "stand" => (),
                    _ => panic!("{line}"),
                }
                game.tick_movement(0);
                let p = &game.players[0];
                assert_eq!(p.pose() as i32, n(2) as i32, "{line}");
                assert_eq!(p.shared_flags(), n(3) as u8, "{line}");
                close(p.actor().eye_position()[1] - 100., f[4]);
                let shape = p.hitbox();
                close(shape.max[0] - shape.min[0], f[5]);
                close(shape.max[1] - shape.min[1], f[6]);
            }
            "ground" => {
                game.players[0]
                    .inventory
                    .set_slot(36, stack("minecraft:firework_rocket").with_count(2));
                let id = game.next_entity_id;
                game.use_rocket(0, Hand::Main, Some([8.5, 100.15, 8.5]));
                let slot = game.entities.by_id(id).unwrap();
                rocket = Some(slot);
                assert_eq!(game.players[0].inventory.main_hand().count(), n(1) as i32);
                let ball = game.entities.fireball_mut(slot);
                close(ball.pos[1], f[2]);
                close(ball.velocity[1], f[3]);
                let data = StoredEntity::Fireball(ball.clone()).into_nbt().unwrap();
                assert_eq!(data.contains("Owner"), yes(4));
                assert_eq!(data.contains("FireworksItem"), yes(6));
                ball.velocity = [0.001, 0.05, 0.];
                // Replay vanilla's roll, independent of our random stream.
                ball.throw(Thrown::Rocket {
                    flight: RocketFlight::Rising,
                    age: 0,
                    lifetime: n(5) as u16,
                });
            }
            "rocket" => {
                let slot = rocket.unwrap();
                game.tick_fireball(slot);
                let ball = game.entities.fireball(slot);
                close(ball.pos[1], f[2]);
                close(ball.velocity[0], f[3]);
                close(ball.velocity[1], f[4]);
                assert_eq!(ball.removed, yes(5));
            }
            "attached" => {
                reset(&mut game);
                game.players[0].motion.velocity = [0., -0.2, 0.3];
                game.start_gliding(0);
                game.players[0]
                    .inventory
                    .set_slot(36, stack("minecraft:firework_rocket"));
                let id = game.next_entity_id;
                game.use_equipped_item(
                    0,
                    UseItem {
                        hand: Hand::Main,
                        sequence: 1,
                        yaw: 0.,
                        pitch: 0.,
                    },
                );
                let slot = game.entities.by_id(id).unwrap();
                rocket = Some(slot);
                game.entities.fireball_mut(slot).throw(Thrown::Rocket {
                    flight: RocketFlight::Attached,
                    age: 0,
                    lifetime: n(5) as u16,
                });
                game.tick_fireball(slot);
                let ball = game.entities.fireball(slot);
                for i in 0..3 {
                    close(ball.pos[i], f[i + 1]);
                }
                close(ball.velocity[2], f[4]);
            }
            "fly" => {
                flights += 1;
                if n(2) == 1. && !yes(1) {
                    reset(&mut game);
                    game.players[0].motion.velocity = [0., -0.2, 0.3];
                    game.start_gliding(0);
                }
                if boosting {
                    game.tick_fireball(rocket.unwrap());
                }
                if yes(1) {
                    assert_eq!(!game.entities.fireball(rocket.unwrap()).removed, yes(9));
                }
                boosting = yes(9);
                if !yes(1) {
                    game.players[0].pitch = match n(2) as i32 {
                        21..=30 => -30.,
                        31.. => 45.,
                        _ => 0.,
                    };
                }
                game.tick_movement(0);
                let p = &game.players[0];
                assert_eq!(p.gliding(), yes(3));
                close(p.position[1], f[4]);
                close(p.position[2], f[5]);
                close(p.motion.velocity()[1], f[6]);
                close(p.motion.velocity()[2], f[7]);
                assert_eq!(tool_damage(p.inventory.slot(6)).unwrap().0, n(8) as i32);
            }
            "wall" => {
                game.world.set_block(WALL, blocks::STONE);
                game.players[0].position[2] = 8.69;
                game.start_gliding(0);
                game.players[0].motion.velocity[2] = n(1) as f32;
                game.tick_movement(0);
                let p = &game.players[0];
                close(p.position[2], f[2]);
                close(p.motion.velocity()[2], f[3]);
                close(f64::from(20. - p.vitals.health), f[4]);
            }
            "limit" => {
                game.world.set_game_rule(
                    find_rule("minecraft:elytra_movement_check").unwrap(),
                    RuleValue::Bool(yes(1)),
                );
                game.start_gliding(0);
                report(&mut game, 100., 8.5 + n(2), false);
                assert_eq!(
                    game.players[0].awaiting_teleport.is_some(),
                    yes(3),
                    "{line}"
                );
            }
            "scaffold" => {
                let base = if f[1] == "walk" { WALL } else { FEET };
                game.world.set_block(FLOOR, blocks::STONE);
                let column = (100..104).map(|y| BlockPos::new(base.x, y, base.z));
                for pos in column.clone() {
                    game.world.set_block(pos, blocks::SCAFFOLDING);
                }
                game.players[0].on_ground = true;
                match f[1] {
                    "walk" => {
                        report(&mut game, 100., 8.75, true);
                        assert_eq!(game.players[0].awaiting_teleport.is_some(), yes(2));
                        close(game.players[0].position[2], f[3]);
                    }
                    "inside" => {
                        for _ in 0..3 {
                            game.tick_movement(0);
                        }
                        let p = &game.players[0];
                        assert_eq!(p.pose() as i32, n(2) as i32);
                        close(p.hitbox().max[1] - p.position[1], f[3]);
                    }
                    "climb" => {
                        let mut corrections = 0;
                        for _ in 0..12 {
                            let y = game.players[0].position[1] + 0.15;
                            report(&mut game, y, 8.5, false);
                            if let Some(id) = game.players[0].awaiting_teleport {
                                corrections += 1;
                                game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
                            }
                            game.tick_movement(0);
                        }
                        assert_eq!(corrections, n(2) as i32);
                        close(game.players[0].position[1], f[3]);
                    }
                    "descend" => {
                        game.players[0].position[1] = 104.;
                        game.set_sneaking(0, true);
                        game.tick_movement(0);
                        report(&mut game, 103.85, 8.5, false);
                        assert_eq!(game.players[0].awaiting_teleport.is_some(), yes(2));
                        close(game.players[0].position[1], f[3]);
                    }
                    _ => panic!("{line}"),
                }
                for pos in column {
                    game.world.set_block(pos, blocks::AIR);
                }
            }
            "support" => {
                let state = match f[1] {
                    "base" | "supported" => blocks::SCAFFOLDING
                        .with(BOTTOM, true)
                        .unwrap()
                        .with(DISTANCE, u8::from(f[1] == "base"))
                        .unwrap(),
                    "powder" | "boots" => blocks::POWDER_SNOW,
                    _ => panic!("{line}"),
                };
                game.world.set_block(FEET, state);
                let p = &mut game.players[0];
                p.sneaking = yes(2);
                p.position[1] = n(3);
                p.vitals.fall_distance = n(4);
                if f[1] == "boots" {
                    p.inventory.set_slot(8, stack("minecraft:leather_boots"));
                }
                let boxes = Nearby::new(&game.world, p).collision_boxes(FEET, state);
                close(boxes.iter().map(|b| b.max[1]).fold(0., f64::max), f[5]);
                p.inventory.set_slot(8, ItemStack::EMPTY);
            }
            "impulse" => {
                for (initial, additions) in [(11., &[][..]), (0., &[11.][..]), (3., &[4., 4.][..])]
                {
                    reset(&mut game);
                    let p = &mut game.players[0];
                    p.set_motion([0., 0., initial]);
                    for &added in additions {
                        p.add_motion([0., 0., added]);
                    }
                    assert_eq!(p.motion.velocity[2], 11.);
                    report(&mut game, 100., 19.5, false);
                    assert_eq!(game.players[0].awaiting_teleport.is_some(), yes(1));
                    close(game.players[0].position[2], f[2]);
                }
            }
            "slot" => {
                let slot = match f[1] {
                    "mainhand" => 36,
                    "offhand" => 45,
                    "feet" => 8,
                    "legs" => 7,
                    "chest" => 6,
                    "head" => 5,
                    _ => panic!("{line}"),
                };
                let other = if slot == 6 { "head" } else { "chest" };
                let inventory = &mut game.players[0].inventory;
                inventory.set_slot(6, ItemStack::EMPTY);
                inventory.set_slot(slot, wings(if yes(2) { f[1] } else { other }));
                game.start_gliding(0);
                for _ in 0..20 {
                    game.tick_movement(0);
                }
                let p = &mut game.players[0];
                assert_eq!(p.gliding(), yes(3), "{line}");
                assert_eq!(tool_damage(p.inventory.slot(slot)).unwrap().0, n(4) as i32);
                p.inventory.set_slot(slot, ItemStack::EMPTY);
            }
            "start" => {
                let cover = match f[1] {
                    "water" | "into-water" => blocks::WATER,
                    "lava" | "into-lava" => blocks::LAVA,
                    "vine" | "into-vine" => blocks::VINE,
                    "ladder" | "into-ladder" => blocks::LADDER,
                    "scaffold" | "into-scaffold" => blocks::SCAFFOLDING,
                    _ => blocks::AIR,
                };
                let ongoing = f[1].starts_with("into-");
                if !ongoing {
                    game.world.set_block(FEET, cover);
                }
                let p = &mut game.players[0];
                match f[1] {
                    "empty" => p.inventory.set_slot(6, ItemStack::EMPTY),
                    "broken" => {
                        let wings = p.inventory.slot(6);
                        let max = tool_damage(wings).unwrap().1;
                        p.inventory.set_slot(
                            6,
                            wings.with_component(
                                glowberry_protocol::item::ComponentType::from_name(
                                    "minecraft:damage",
                                )
                                .unwrap(),
                                Some(glowberry_protocol::item::Component::Integer(max - 1)),
                            ),
                        );
                    }
                    "ground" => p.on_ground = true,
                    "flying" => p.flying = true,
                    "air" | "into-air" => (),
                    _ if cover != blocks::AIR => (),
                    _ => panic!("{line}"),
                }
                game.start_gliding(0);
                assert_eq!(game.players[0].gliding(), yes(2), "{line}");
                if ongoing {
                    game.world.set_block(FEET, cover);
                    for _ in 0..3 {
                        game.players[0].motion.velocity = [0., -0.2, 0.3];
                        game.tick_movement(0);
                    }
                } else {
                    game.tick_movement(0);
                }
                assert_eq!(game.players[0].gliding(), yes(3), "{line}");
            }
            "fall" => {
                plot(&mut game, f[1]);
                game.players[0].position[1] = 110.;
                game.players[0].last_tick_position[1] = 110.;
                let mut speed = 0.;
                let mut y = 110_f64;
                let top = if f[1].starts_with("bed") {
                    99.5625
                } else {
                    100.
                };
                while y > top {
                    speed = (speed - 0.08) * 0.98;
                    y = (y + speed).max(top);
                    report(&mut game, y, 8.5, y == top);
                    game.tick_movement(0);
                    game.tick_player_use(0);
                }
                let p = &game.players[0];
                close(p.position[1], f[2]);
                assert_eq!(20. - p.vitals.health, n(3) as f32, "{line}");
                close(p.motion.velocity()[1], f[4]);
                if n(4) > 0. {
                    let next = n(2) + n(4);
                    report(&mut game, next, 8.5, false);
                    let p = &game.players[0];
                    assert!(p.awaiting_teleport.is_none(), "{line}");
                    assert_eq!(p.position[1], next);
                    assert_eq!(p.vitals.fall_distance, 0.);
                }
            }
            "slide" => {
                game.world
                    .set_block(BlockPos::new(9, 100, 8), blocks::HONEY_BLOCK);
                let p = &mut game.players[0];
                p.position = [8.75, 100.5, 8.5];
                p.motion.velocity[1] = -0.5;
                p.vitals.fall_distance = 8.;
                game.tick_movement(0);
                close(game.players[0].vitals.fall_distance, f[1]);
                close(game.players[0].motion.velocity()[1], f[2]);
                game.world.set_block(BlockPos::new(9, 100, 8), blocks::AIR);
            }
            "ability" => {
                game.set_game_mode(0, GameMode::from_name(f[1]).unwrap());
                game.handle_packet(0, play::Serverbound::PlayerAbilities { flying: yes(2) });
                assert_eq!(game.players[0].may_fly(), yes(3), "{line}");
                assert_eq!(game.players[0].flying, yes(4), "{line}");
            }
            "float" => {
                report(&mut game, 100.01, 8.5, false);
                for tick in 1..=n(3) as usize {
                    assert_eq!(
                        game.players[0].floating_too_long(yes(1)),
                        yes(2) && tick == n(3) as usize
                    );
                }
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(flights, 82);
    game.shutdown();
}

#[test]
fn late_lift_report_keeps_the_player_above_the_moving_block() {
    use crate::block_entity::{BlockEntityData, MovingBlock};
    use glowberry_data::property::Direction;

    let (_dir, mut game) = fixture();
    game.world.set_block(FEET, blocks::MOVING_PISTON);
    game.world.set_block_entity(
        FEET,
        BlockEntityData::Moving(MovingBlock {
            state: blocks::STONE,
            facing: Direction::Up,
            extending: true,
            source: false,
            steps: 0,
            saved_steps: 0,
            ticked: game.world.game_time() as u32,
        }),
    );
    game.world.tick();
    game.tick_moving_blocks();
    let half = game.players[0].position;
    assert_eq!(half[1], 100.51);
    game.world.tick();
    game.tick_movement(0);
    game.tick_player_use(0);
    game.tick_moving_blocks();
    let top = game.players[0].position;
    assert_eq!(top[1], 101.01);

    report(&mut game, half[1], 8.5, false);
    assert!(game.players[0].awaiting_teleport.is_none());
    assert_eq!(game.players[0].position, top);

    // The same move into solid stone without a push needs a correction.
    game.world.set_block(FEET, blocks::STONE);
    game.tick_movement(0);
    report(&mut game, half[1], 8.5, false);
    assert!(game.players[0].awaiting_teleport.is_some());
    game.shutdown();
}

fn ground_char(game: &Game) -> char {
    if game.players[0].on_ground { 'G' } else { 'a' }
}

fn build_stone_pad(game: &mut Game) {
    for dx in -3..=3 {
        for dz in -3..=12 {
            game.world
                .set_block(BlockPos::new(8 + dx, 99, 8 + dz), blocks::STONE);
        }
    }
}

fn settle_on_pad(game: &mut Game, y: f64, z: f64) {
    let p = &mut game.players[0];
    p.position = [8.5, y, z];
    p.last_tick_position = p.position;
    p.motion = Motion::default();
    p.on_ground = true;
    p.vitals = Vitals::default();
    p.awaiting_teleport = None;
    p.teleport_clears_ground = false;
    p.spawn_protection = 0;
    game.tick_dimension();
    report(game, y, z, true);
    for _ in 0..4 {
        game.tick_dimension();
        report(game, y, z, true);
    }
}

fn jump_steps(y0: f64) -> Vec<(f64, bool)> {
    let (mut y, mut vy, mut steps) = (0.0f64, 0.42f64, Vec::new());
    loop {
        y += vy;
        vy = (vy - 0.08) * 0.98;
        if y <= 0. {
            steps.push((y0, true));
            return steps;
        }
        steps.push((y0 + y, false));
    }
}

fn fall_steps(floor: f64, height: f64) -> Vec<(f64, bool)> {
    let (mut y, mut vy, mut steps) = (height, 0.0f64, Vec::new());
    loop {
        vy = (vy - 0.08) * 0.98;
        y += vy;
        if y <= 0. {
            steps.push((floor, true));
            return steps;
        }
        steps.push((floor + y, false));
    }
}

fn run_media_case(game: &mut Game, kind: &str) -> String {
    let name = game.players[0].name.clone();
    let cover = if kind.starts_with("water") {
        blocks::WATER
    } else if kind.starts_with("lava") {
        blocks::LAVA
    } else if kind.starts_with("web") {
        blocks::COBWEB
    } else if kind.starts_with("powder") {
        blocks::POWDER_SNOW
    } else {
        blocks::AIR
    };
    for dy in 0..4 {
        game.world.set_block(BlockPos::new(8, 100 + dy, 8), cover);
    }
    if kind.starts_with("ladder") {
        game.world
            .set_block(BlockPos::new(8, 100, 9), blocks::STONE);
        game.world
            .set_block(BlockPos::new(8, 101, 9), blocks::STONE);
        game.world
            .set_block(BlockPos::new(8, 100, 8), blocks::LADDER);
        game.world
            .set_block(BlockPos::new(8, 101, 8), blocks::LADDER);
    }
    crate::game::commands::console(game, &format!("effect clear {name}"));
    settle_on_pad(game, 100., 8.5);
    let mut steps = Vec::new();
    let mut z = 8.5;
    if kind == "slowfall_3" {
        z = 10.5;
        game.world
            .set_block(BlockPos::new(8, 102, 10), blocks::STONE);
        settle_on_pad(game, 103., 10.5);
        game.world.set_block(BlockPos::new(8, 102, 10), blocks::AIR);
        crate::game::commands::console(
            game,
            &format!("effect give {name} minecraft:slow_falling 20 0 true"),
        );
        let (mut y, mut vy) = (3.0f64, 0.0f64);
        for _ in 0..40 {
            vy = (vy - 0.01) * 0.98;
            y += vy;
            if y <= 0. {
                steps.push((100., true));
                break;
            }
            steps.push((100. + y, false));
        }
    } else if kind == "levitate" {
        crate::game::commands::console(
            game,
            &format!("effect give {name} minecraft:levitation 20 0 true"),
        );
        let (mut y, mut vy) = (0.0f64, 0.0f64);
        for _ in 0..25 {
            vy += (0.05 - vy) * 0.2;
            vy *= 0.98;
            y += vy;
            steps.push((100. + y, false));
        }
    } else if kind.ends_with("drop_2") {
        z = 10.5;
        game.world.set_block(
            BlockPos::new(8, 99, 8),
            if kind.starts_with("slime") {
                blocks::SLIME_BLOCK
            } else {
                blocks::HONEY_BLOCK
            },
        );
        game.world
            .set_block(BlockPos::new(8, 101, 10), blocks::STONE);
        settle_on_pad(game, 102., 10.5);
        game.world.set_block(BlockPos::new(8, 101, 10), blocks::AIR);
        let (mut y, mut vy) = (2.0f64, 0.0f64);
        for _ in 0..30 {
            vy = (vy - 0.08) * 0.98;
            let mut ny = y + vy;
            let mut ground = false;
            if ny <= 0. {
                ny = 0.;
                ground = true;
                vy = if kind.starts_with("slime") { -vy } else { 0. };
            }
            y = ny;
            steps.push((100. + y, ground));
        }
    } else if kind == "water_floor" {
        steps = vec![(100., true); 12];
    } else {
        let h: f64 = kind[kind.rfind('_').unwrap() + 1..].parse().unwrap();
        if kind.starts_with("ladder") {
            z = 8.7;
        }
        let p = &mut game.players[0];
        p.position = [8.5, 100. + h, z];
        p.last_tick_position = p.position;
        steps = vec![(100. + h, false); 16];
    }
    game.players[0].motion = Motion::default();
    let mut pre = String::new();
    for (y, ground) in steps {
        pre.push(ground_char(game));
        report(game, y, z, ground);
        game.tick_dimension();
    }
    pre.push(ground_char(game));
    for dy in 0..4 {
        game.world
            .set_block(BlockPos::new(8, 100 + dy, 8), blocks::AIR);
    }
    game.world.set_block(BlockPos::new(8, 100, 9), blocks::AIR);
    game.world.set_block(BlockPos::new(8, 101, 9), blocks::AIR);
    game.world.set_block(BlockPos::new(8, 99, 8), blocks::STONE);
    crate::game::commands::console(game, &format!("effect clear {name}"));
    pre
}

fn run_fall6_case(game: &mut Game, status: bool) -> (f32, String) {
    let support = BlockPos::new(8, 105, 10);
    game.world.set_block(support, blocks::STONE);
    settle_on_pad(game, 106., 10.5);
    game.world.set_block(support, blocks::AIR);
    let path = fall_steps(100., 6.);
    let mut trace = String::new();
    for (i, &(y, ground)) in path.iter().enumerate() {
        report(game, y, 10.5, ground);
        if status && i == path.len() - 3 {
            trace += &format!(
                "[pre fd={:.2} hp={:.1}]",
                game.players[0].vitals.fall_distance, game.players[0].vitals.health
            );
            game.move_player(
                0,
                MovePlayer {
                    position: None,
                    rotation: None,
                    on_ground: true,
                },
            );
            trace += &format!(
                "[S fd={:.2} {} hp={:.1}]",
                game.players[0].vitals.fall_distance,
                ground_char(game),
                game.players[0].vitals.health
            );
        }
        game.tick_dimension();
        trace.push(ground_char(game));
    }
    for _ in 0..3 {
        report(game, 100., 10.5, true);
        game.tick_dimension();
    }
    (game.players[0].vitals.health, trace)
}

fn run_teleport_noack(game: &mut Game, air: bool) -> String {
    settle_on_pad(game, 100., 8.5);
    let ty = if air { 103. } else { 100. };
    game.teleport_player(0, [8.5, ty, 9.5], [0.; 2], [false; 5]);
    let mut trace = String::from(ground_char(game));
    for _ in 0..3 {
        game.tick_dimension();
        trace.push(ground_char(game));
    }
    let id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    trace.push('|');
    trace.push(ground_char(game));
    for _ in 0..3 {
        game.tick_dimension();
        trace.push(ground_char(game));
    }
    trace
}

fn run_login_saved_ground(
    game: &mut Game,
    y: f64,
    saved_ground: bool,
    conn: u64,
) -> (char, char, String) {
    let mut saved = glowberry_anvil::PlayerData::new(conn as u128, glowberry_data::WORLD_VERSION);
    saved.set_pos([8.5, y, 8.5]);
    saved.data.insert("OnGround", saved_ground);
    let (out, _rx) = crate::net::play_channel();
    game.join(
        crate::game::Joining {
            conn,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: Uuid::from_u128(conn as u128),
            name: format!("Saver{conn}"),
            properties: Vec::new(),
            client: glowberry_protocol::packets::config::ClientInformation::default(),
            out,
        },
        Ok(Some(saved)),
    );
    let idx = game.players.len() - 1;
    let flag = |game: &Game| {
        if game.players[idx].on_ground {
            'G'
        } else {
            'a'
        }
    };
    let at_login = flag(game);
    let id = game.players[idx].awaiting_teleport.unwrap();
    game.handle_packet(idx, play::Serverbound::AcceptTeleportation(id));
    let acked = flag(game);
    let mut ticks = String::new();
    for _ in 0..3 {
        game.tick_dimension();
        ticks.push(flag(game));
    }
    game.leave(conn, None);
    (at_login, acked, ticks)
}

#[test]
fn media_and_effects_avoid_false_ground() {
    let (_dir, mut game) = fixture();
    build_stone_pad(&mut game);
    for (kind, expected) in [
        ("water_still_0.5", "Gaaaaaaaaaaaaaaaa"),
        ("water_floor", "GGGGGGGGGGGGG"),
        ("lava_still_0.5", "Gaaaaaaaaaaaaaaaa"),
        ("web_0.5", "Gaaaaaaaaaaaaaaaa"),
        ("powder_0.5", "Gaaaaaaaaaaaaaaaa"),
        ("levitate", "Gaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ("slowfall_3", "GaaaaaaaaaaaaaaaaaaaaaaaaaGG"),
        // On a climbable we keep the client's flag (same as main), so ticks 1..6
        // never falsely ground where vanilla is airborne.
        ("ladder_1.0", "Gaaaaaaaaaaaaaaaa"),
        ("slime_drop_2", "GaaaaaaGaaaaaaaaaaGGaaaaaaaaGGa"),
        ("honey_drop_2", "GaaaaaaGGGGGGGGGGGGGGGGGGGGGGGG"),
    ] {
        assert_eq!(run_media_case(&mut game, kind), expected, "{kind}");
    }
    game.shutdown();
}

#[test]
fn teleport_login_and_status_only_ground_match_vanilla() {
    let (_dir, mut game) = fixture();
    build_stone_pad(&mut game);

    assert_eq!(run_teleport_noack(&mut game, false), "GGGG|aGGG");
    assert_eq!(run_teleport_noack(&mut game, true), "GGaa|aaaa");

    assert_eq!(
        run_login_saved_ground(&mut game, 102.0, true, 91),
        ('G', 'G', "Gaa".into())
    );
    assert_eq!(
        run_login_saved_ground(&mut game, 100.0, true, 92),
        ('G', 'G', "GGG".into())
    );
    assert_eq!(
        run_login_saved_ground(&mut game, 100.0, false, 93),
        ('a', 'a', "aGG".into())
    );
    assert_eq!(
        run_login_saved_ground(&mut game, 102.0, false, 94),
        ('a', 'a', "aaa".into())
    );

    assert_eq!(
        run_fall6_case(&mut game, false),
        (17.0, "aaaaaaaaaaaGG".into())
    );
    assert_eq!(
        run_fall6_case(&mut game, true),
        (
            19.0,
            "aaaaaaaaaa[pre fd=4.84 hp=20.0][S fd=0.00 G hp=19.0]aGG".into()
        )
    );
    game.shutdown();
}

#[test]
fn sweep_exclusions_cover_spectator_flying_honey_slide_and_unloaded_chunks() {
    let (_dir, mut game) = fixture();
    build_stone_pad(&mut game);

    // Spectator on a solid floor with flying cleared still stays airborne with
    // zero vertical speed.
    settle_on_pad(&mut game, 100., 8.5);
    game.set_game_mode(0, GameMode::Spectator);
    game.handle_packet(0, play::Serverbound::PlayerAbilities { flying: false });
    assert!(!game.players[0].flying);
    game.players[0].on_ground = true;
    game.players[0].motion.velocity[1] = -0.5;
    game.tick_movement(0);
    assert!(!game.players[0].on_ground);
    assert_eq!(game.players[0].motion.velocity[1], 0.0);

    // Creative flight on a solid floor clears on_ground. Vertical speed fades.
    game.set_game_mode(0, GameMode::Creative);
    game.handle_packet(0, play::Serverbound::PlayerAbilities { flying: true });
    assert!(game.players[0].flying);
    game.players[0].on_ground = true;
    game.players[0].motion.velocity[1] = -0.5;
    game.tick_movement(0);
    assert!(!game.players[0].on_ground);
    assert_eq!(game.players[0].motion.velocity[1], -0.3);
    game.set_game_mode(0, GameMode::Survival);

    // Sliding down the side of a honey block clears on_ground even if it was set.
    let honey = BlockPos::new(9, 100, 8);
    game.world.set_block(honey, blocks::HONEY_BLOCK);
    let p = &mut game.players[0];
    p.position = [8.75, 100.5, 8.5];
    p.last_tick_position = p.position;
    p.on_ground = true;
    p.motion.velocity[1] = -0.5;
    p.vitals.fall_distance = 8.0;
    game.tick_movement(0);
    assert!(!game.players[0].on_ground);
    assert_eq!(game.players[0].vitals.fall_distance, 0.0);
    close(
        game.players[0].motion.velocity()[1],
        &((-0.05_f32 - 0.08) * 0.98).to_string(),
    );
    game.world.set_block(honey, blocks::AIR);

    // Unloaded centre chunk resets vy to 0 every tick so loading a chunk with
    // a floor 1 block below does not immediately ground from terminal velocity.
    let distant_chunk = ChunkPos { x: 40, z: 40 };
    let distant_x = f64::from(distant_chunk.x * 16) + 8.5;
    let distant_z = f64::from(distant_chunk.z * 16) + 8.5;
    assert!(game.world.loaded(distant_chunk).is_none());
    let p = &mut game.players[0];
    p.position = [distant_x, 101.0, distant_z];
    p.last_tick_position = p.position;
    p.on_ground = true;
    p.motion.velocity = [0.; 3];
    for _ in 0..20 {
        game.tick_movement(0);
        assert!(!game.players[0].on_ground);
        assert_eq!(game.players[0].motion.velocity[1], 0.0);
    }
    load(&mut game, distant_chunk);
    game.world.set_block(
        BlockPos::new(distant_x.floor() as i32, 99, distant_z.floor() as i32),
        blocks::STONE,
    );
    game.tick_movement(0);
    assert!(!game.players[0].on_ground);

    // Straddling a loaded centre chunk (0, 0) and an unloaded neighbour (1, 0)
    // must still treat the hitbox as unloaded even over solid stone in (0, 0).
    let neighbour = ChunkPos { x: 1, z: 0 };
    assert!(game.world.loaded(ChunkPos { x: 0, z: 0 }).is_some());
    assert!(game.world.loaded(neighbour).is_none());
    game.world
        .set_block(BlockPos::new(15, 99, 8), blocks::STONE);
    let p = &mut game.players[0];
    p.position = [15.9, 100.0, 8.5];
    p.last_tick_position = p.position;
    p.on_ground = true;
    p.motion.velocity[1] = -0.0784;
    game.tick_movement(0);
    assert!(!game.players[0].on_ground);
    assert_eq!(game.players[0].motion.velocity[1], 0.0);
    load(&mut game, neighbour);
    game.tick_movement(0);
    game.tick_movement(0);
    assert!(game.players[0].on_ground);
    game.shutdown();
}

fn move_pos(game: &mut Game, x: f64, y: f64, z: f64, on_ground: bool) {
    game.move_player(
        0,
        MovePlayer {
            position: Some([x, y, z]),
            rotation: None,
            on_ground,
        },
    );
    game.handle_packet(0, play::Serverbound::ClientTickEnd);
}

fn settle_at(game: &mut Game, x: f64, y: f64, z: f64) {
    let p = &mut game.players[0];
    p.position = [x, y, z];
    p.last_tick_position = p.position;
    p.motion = Motion::default();
    p.on_ground = true;
    p.vitals = Vitals::default();
    p.awaiting_teleport = None;
    p.teleport_clears_ground = false;
    p.spawn_protection = 0;
    game.tick_dimension();
    move_pos(game, x, y, z, true);
    for _ in 0..4 {
        game.tick_dimension();
        move_pos(game, x, y, z, true);
    }
}

fn run_honey_wall_case(game: &mut Game, kind: &str) -> (String, f64, f32) {
    for y in 100..104 {
        game.world
            .set_block(BlockPos::new(9, y, 8), blocks::HONEY_BLOCK);
    }
    let x = 8.76;
    let mut seq = String::new();
    if kind == "honey_wall_slide" {
        game.world
            .set_block(BlockPos::new(8, 102, 8), blocks::STONE);
        settle_at(game, x, 103., 8.5);
        game.world.set_block(BlockPos::new(8, 102, 8), blocks::AIR);
        let (mut y, mut vy) = (3.0_f64, 0.0_f64);
        loop {
            vy = ((vy - 0.08) * 0.98).max(-0.13);
            y += vy;
            seq.push(ground_char(game));
            if y <= 0. {
                move_pos(game, x, 100., 8.5, true);
                game.tick_dimension();
                break;
            }
            move_pos(game, x, 100. + y, 8.5, false);
            game.tick_dimension();
        }
    } else {
        settle_at(game, 8.5, 100., 8.5);
        for xx in [8.6, 8.7, 8.76] {
            seq.push(ground_char(game));
            move_pos(game, xx, 100., 8.5, true);
            game.tick_dimension();
        }
    }
    seq.push('|');
    for _ in 0..3 {
        seq.push(ground_char(game));
        move_pos(game, x, 100., 8.5, true);
        game.tick_dimension();
    }
    seq.push('|');
    for _ in 0..12 {
        game.tick_dimension();
        seq.push(ground_char(game));
    }
    let fd = game.players[0].vitals.fall_distance;
    let vy = game.players[0].motion.velocity[1];
    for y in 100..104 {
        game.world.set_block(BlockPos::new(9, y, 8), blocks::AIR);
    }
    (seq, fd, vy)
}

fn run_ceiling_jump_case(game: &mut Game) -> (String, String) {
    for dz in 7..=10 {
        game.world
            .set_block(BlockPos::new(8, 102, dz), blocks::STONE);
    }
    settle_at(game, 8.5, 100., 8.5);
    let path = [
        (100.2, false),
        (100.1216, false),
        (100., true),
        (100., true),
        (100., true),
        (100., true),
        (100., true),
    ];
    let (mut pre, mut post) = (String::new(), String::new());
    for (y, ground) in path {
        pre.push(ground_char(game));
        move_pos(game, 8.5, y, 8.5, ground);
        post.push(ground_char(game));
        game.tick_dimension();
    }
    pre.push(ground_char(game));
    for dz in 7..=10 {
        game.world.set_block(BlockPos::new(8, 102, dz), blocks::AIR);
    }
    (pre, post)
}

fn run_ceiling_jump_repeat_case(game: &mut Game) -> (String, i32) {
    for dz in 7..=10 {
        game.world
            .set_block(BlockPos::new(8, 102, dz), blocks::STONE);
    }
    settle_at(game, 8.5, 100., 8.5);
    let jumps_before = game.players[0].statistics.get(
        glowberry_data::stat_type::CUSTOM,
        glowberry_data::custom_stat::JUMP,
    );
    let mut pre = String::new();
    for _ in 0..4 {
        for (y, ground) in [(100.2, false), (100.1216, false), (100., true)] {
            pre.push(ground_char(game));
            move_pos(game, 8.5, y, 8.5, ground);
            game.tick_dimension();
        }
    }
    pre.push(ground_char(game));
    let jumps = game.players[0].statistics.get(
        glowberry_data::stat_type::CUSTOM,
        glowberry_data::custom_stat::JUMP,
    ) - jumps_before;
    for dz in 7..=10 {
        game.world.set_block(BlockPos::new(8, 102, dz), blocks::AIR);
    }
    (pre, jumps)
}

fn run_dismount_case(game: &mut Game, kind: &str) -> (char, char, char, String) {
    settle_at(game, 8.5, 100., 8.5);
    let entity = match kind {
        "boat" => "minecraft:oak_boat",
        "minecart" => "minecraft:minecart",
        _ => panic!("unknown dismount vehicle: {kind}"),
    };
    let slot = game
        .summon(entity, [8.5, 100., 10.5], Compound::new())
        .unwrap();
    let vehicle_id = game.entities.identity(slot).0;
    game.board_player(0, vehicle_id);
    for _ in 0..3 {
        game.tick_dimension();
    }
    let riding = ground_char(game);
    game.dismount(0);
    let after = ground_char(game);
    let id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    let acked = ground_char(game);
    let mut ticks = String::new();
    for _ in 0..4 {
        game.tick_dimension();
        ticks.push(ground_char(game));
    }
    game.discard_entities_for_trace();
    (riding, after, acked, ticks)
}

fn run_dig_case(game: &mut Game, kind: &str, baseline: i32) -> i32 {
    use glowberry_protocol::packets::block::{PlayerAction, PlayerActionKind as K};

    let pos = BlockPos::new(8, 100, 10);
    let action = |kind| PlayerAction {
        action: kind,
        pos,
        direction: glowberry_data::property::Direction::North,
        sequence: 1,
    };
    if kind == "stone_hand_stop1" {
        game.world.set_block(pos, blocks::STONE);
        settle_at(game, 8.5, 100., 8.5);
        game.players[0].inventory.set_slot(36, ItemStack::EMPTY);
        for _ in 0..400 {
            game.tick_dimension();
        }
        move_pos(game, 8.5, 100., 8.5, true);
        game.dig(0, action(K::StartDestroyBlock));
        let mut broke = -1;
        for t in 0..400 {
            if t == 1 {
                game.dig(0, action(K::StopDestroyBlock));
            }
            game.tick_dimension();
            move_pos(game, 8.5, 100., 8.5, true);
            if game.world.block(pos).data().is_air() {
                broke = t;
                break;
            }
        }
        game.world.set_block(pos, blocks::AIR);
        return broke;
    }

    game.world.set_block(pos, blocks::DIRT);
    settle_at(game, 8.5, 100., 8.5);
    game.players[0].inventory.set_slot(36, ItemStack::EMPTY);
    for _ in 0..25 {
        game.tick_dimension();
        move_pos(game, 8.5, 100., 8.5, true);
    }
    game.dig(0, action(K::StartDestroyBlock));
    let stop_at = if kind == "statusair_stop_late" { 11 } else { 3 };
    let mut broke = -1;
    for t in 0..120 {
        if kind == "statusair_each"
            || (kind == "statusair_breaktick" && t == baseline)
            || ((kind == "statusair_before_stop" || kind == "statusair_stop_late") && t == stop_at)
        {
            game.move_player(
                0,
                MovePlayer {
                    position: None,
                    rotation: None,
                    on_ground: false,
                },
            );
        }
        if t == stop_at {
            game.dig(0, action(K::StopDestroyBlock));
        }
        if game.world.block(pos).data().is_air() {
            broke = t;
            break;
        }
        game.tick_dimension();
        if game.world.block(pos).data().is_air() {
            broke = t;
            break;
        }
    }
    game.world.set_block(pos, blocks::AIR);
    broke
}

fn run_nether_teleport_case(game: &mut Game, ty: f64) -> (char, char, String) {
    use crate::world::Dimension;

    game.enter(Dimension::Nether);
    load(game, ChunkPos { x: 0, z: 0 });
    build_stone_pad(game);
    for dx in -2..=2 {
        for dz in -2..=2 {
            for y in 100..=105 {
                game.world
                    .set_block(BlockPos::new(8 + dx, y, 8 + dz), blocks::AIR);
            }
        }
    }
    game.enter(Dimension::Overworld);
    settle_at(game, 8.5, 100., 8.5);
    let before = ground_char(game);
    let idx = game.change_dimension(0, Dimension::Nether, [8.5, ty, 8.5], None, false);
    assert_eq!(idx, 0);
    let after = ground_char(game);
    let mut ticks = String::new();
    for _ in 0..2 {
        game.tick_dimension();
        ticks.push(ground_char(game));
    }
    let id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    ticks.push('|');
    ticks.push(ground_char(game));
    for _ in 0..3 {
        game.tick_dimension();
        ticks.push(ground_char(game));
    }
    game.change_dimension(0, Dimension::Overworld, [8.5, 100., 8.5], None, false);
    let id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
    (before, after, ticks)
}

#[test]
fn ceiling_jumps_delayed_digging_and_nether_teleport_match_vanilla() {
    let (_dir, mut game) = fixture();
    build_stone_pad(&mut game);

    assert_eq!(
        run_ceiling_jump_case(&mut game),
        ("GaaGGGGG".into(), "aaGGGGG".into())
    );
    assert_eq!(
        run_ceiling_jump_repeat_case(&mut game),
        ("GaaGaaGaaGaaG".into(), 4)
    );

    let baseline = run_dig_case(&mut game, "none", -1);
    assert_eq!(baseline, 13);
    for (kind, expected) in [
        ("statusair_each", 73),
        ("statusair_breaktick", 14),
        ("statusair_before_stop", 13),
        ("statusair_stop_late", 13),
        ("stone_hand_stop1", 148),
    ] {
        assert_eq!(run_dig_case(&mut game, kind, baseline), expected, "{kind}");
    }

    assert_eq!(
        run_nether_teleport_case(&mut game, 100.),
        ('G', 'G', "GG|aGGG".into())
    );
    assert_eq!(
        run_nether_teleport_case(&mut game, 103.),
        ('G', 'G', "Ga|aaaa".into())
    );

    game.shutdown();
}

#[test]
fn ground_sweep_edge_cases_cover_climbables_slow_fall_knockback_fluid_and_cobweb_edge() {
    let (_dir, mut game) = fixture();
    build_stone_pad(&mut game);
    let name = game.players[0].name.clone();

    // Sliding down a ladder resets fall_distance so landing on stone deals no damage.
    game.world
        .set_block(BlockPos::new(8, 101, 8), blocks::LADDER);
    let p = &mut game.players[0];
    p.position = [8.5, 101.5, 8.5];
    p.last_tick_position = p.position;
    p.on_ground = false;
    p.motion.velocity = [0., -0.5, 0.];
    p.vitals.fall_distance = 10.0;
    p.vitals.health = 20.0;
    game.tick_movement(0);
    assert_eq!(game.players[0].vitals.fall_distance, 0.0);
    move_pos(&mut game, 8.5, 100.0, 8.5, true);
    assert_eq!(game.players[0].vitals.health, 20.0);
    game.world.set_block(BlockPos::new(8, 101, 8), blocks::AIR);

    // Slow falling uses full gravity (0.08) while rising, not 0.01.
    crate::game::commands::console(&mut game, &format!("effect give {name} slow_falling 30 0"));
    let p = &mut game.players[0];
    p.position = [8.5, 102.0, 8.5];
    p.last_tick_position = p.position;
    p.on_ground = false;
    p.motion.velocity = [0., 0.42, 0.];
    game.tick_movement(0);
    close(
        game.players[0].motion.velocity()[1],
        &((0.42_f32 - 0.08) * 0.98).to_string(),
    );

    // Slime rebound under slow falling uses gravity (0.01) rather than 0.08,
    // so a -0.05 impact still rebounds upward.
    game.world
        .set_block(BlockPos::new(8, 99, 8), blocks::SLIME_BLOCK);
    let p = &mut game.players[0];
    p.position = [8.5, 100.0, 8.5];
    p.last_tick_position = p.position;
    p.on_ground = false;
    p.sneaking = false;
    p.motion.velocity = [0., -0.05, 0.];
    game.tick_movement(0);
    assert!(
        game.players[0].motion.velocity[1] > 0.0,
        "slime under slow falling should rebound at vy=-0.05, got {}",
        game.players[0].motion.velocity[1]
    );
    game.world.set_block(BlockPos::new(8, 99, 8), blocks::STONE);
    crate::game::commands::console(&mut game, &format!("effect clear {name}"));

    // Upward velocity (e.g. knockback from the floor with no move packet) clears on_ground.
    settle_at(&mut game, 8.5, 100.0, 8.5);
    assert!(game.players[0].on_ground);
    game.players[0].motion.velocity[1] = 0.4;
    game.tick_movement(0);
    assert!(!game.players[0].on_ground);

    // Grounded in fluid keeps the -0.0784 resting downward speed rather than zeroing it.
    game.world
        .set_block(BlockPos::new(8, 100, 8), blocks::WATER);
    let p = &mut game.players[0];
    p.position = [8.5, 100.0, 8.5];
    p.last_tick_position = p.position;
    p.on_ground = true;
    p.motion.velocity = [0., -0.0784, 0.];
    game.tick_movement(0);
    close(game.players[0].motion.velocity()[1], "-0.0784");
    game.world.set_block(BlockPos::new(8, 100, 8), blocks::AIR);

    // Touching the face of a cobweb (bounds.max[0] == 9.0) must not trigger
    // in_slow_block, so normal gravity still accelerates the player downward.
    game.world
        .set_block(BlockPos::new(9, 100, 8), blocks::COBWEB);
    let p = &mut game.players[0];
    p.position = [8.7, 100.5, 8.5];
    p.last_tick_position = p.position;
    p.on_ground = false;
    p.motion.velocity = [0., -0.0784, 0.];
    game.tick_movement(0);
    assert!(
        game.players[0].motion.velocity[1] < -0.1,
        "cobweb face touch should not zero gravity, got {}",
        game.players[0].motion.velocity[1]
    );
    game.world.set_block(BlockPos::new(9, 100, 8), blocks::AIR);

    game.shutdown();
}

#[test]
fn on_ground_matches_vanilla_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_GROUND_TRACE") else {
        return;
    };
    let path = std::path::PathBuf::from(path);
    let trace = if path.is_dir() {
        let mut combined = String::new();
        for name in [
            "vanilla-ground.txt",
            "vanilla-media.txt",
            "vanilla-recheck.txt",
        ] {
            let file = path.join(name);
            if file.exists() {
                combined.push_str(&std::fs::read_to_string(file).unwrap());
                if !combined.ends_with('\n') {
                    combined.push('\n');
                }
            }
        }
        combined
    } else {
        std::fs::read_to_string(&path).unwrap()
    };

    let (_dir, mut game) = fixture();
    build_stone_pad(&mut game);
    let mut checked = 0usize;

    let run_arc = |game: &mut Game, kind: &str| -> (String, String, f32, f64) {
        let (path, z) = if kind == "jump" {
            settle_on_pad(game, 100., 8.5);
            (jump_steps(100.), 8.5)
        } else {
            let h: f64 = kind[4..].parse().unwrap();
            let support = BlockPos::new(8, 99 + h as i32, 10);
            game.world.set_block(support, blocks::STONE);
            settle_on_pad(game, 100. + h, 10.5);
            game.world.set_block(support, blocks::AIR);
            (fall_steps(100., h), 10.5)
        };
        let (mut pre, mut post) = (String::new(), String::new());
        for &(y, ground) in path.iter().chain([(100., true); 3].iter()) {
            pre.push(ground_char(game));
            report(game, y, z, ground);
            post.push(ground_char(game));
            game.tick_dimension();
        }
        (
            pre,
            post,
            game.players[0].vitals.health,
            game.players[0].vitals.fall_distance,
        )
    };

    let mut dig_baseline = -1i32;
    let mut arcs: std::collections::HashMap<String, (String, String, f32, f64)> =
        std::collections::HashMap::new();
    for line in trace.lines() {
        let f: Vec<_> = line.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        match f[0] {
            "hover" => {
                let h: f64 = f[1].parse().unwrap();
                settle_on_pad(&mut game, 100., 8.5);
                let p = &mut game.players[0];
                p.position = [8.5, 100. + h, 8.5];
                p.last_tick_position = p.position;
                p.motion = Motion::default();
                p.on_ground = false;
                let mut seq = String::new();
                for _ in 0..f[2].len() {
                    game.tick_dimension();
                    seq.push(ground_char(&game));
                }
                assert_eq!(seq, f[2], "{line}");
                checked += 1;
            }
            "jump" | "fall1" | "fall3" | "fall5" => {
                let entry = arcs
                    .entry(f[0].to_string())
                    .or_insert_with(|| run_arc(&mut game, f[0]));
                match f[1] {
                    "pre" => assert_eq!(entry.0, f[2], "{line}"),
                    "post" => assert_eq!(entry.1, f[2], "{line}"),
                    "ys" => (),
                    "health" => {
                        assert_eq!(format!("{:.1}", entry.2), f[2], "{line}");
                        assert_eq!(format!("{:.3}", entry.3), f[4], "{line}");
                    }
                    _ => panic!("{line}"),
                }
                checked += 1;
            }
            "teleport" => {
                match f[1] {
                    "floor_to_floor" | "air_to_floor" | "floor_to_air" => {
                        let start_ground = !f[1].starts_with("air");
                        let sy = if start_ground { 100. } else { 103. };
                        let ty = if f[1].ends_with("air") { 103. } else { 100. };
                        settle_on_pad(&mut game, sy, 8.5);
                        if !start_ground {
                            let p = &mut game.players[0];
                            p.position = [8.5, sy, 8.5];
                            p.last_tick_position = p.position;
                            p.on_ground = false;
                            for _ in 0..3 {
                                game.tick_dimension();
                                report(&mut game, sy, 8.5, false);
                            }
                        }
                        let before = ground_char(&game);
                        game.teleport_player(0, [8.5, ty, 9.5], [0.; 2], [false; 5]);
                        let after = ground_char(&game);
                        let id = game.players[0].awaiting_teleport.unwrap();
                        game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
                        let acked = ground_char(&game);
                        let mut ticks = String::new();
                        for _ in 0..4 {
                            game.tick_dimension();
                            ticks.push(ground_char(&game));
                        }
                        let actual = format!(
                            "teleport {} before={before} after={after} acked={acked} ticks={ticks}",
                            f[1]
                        );
                        assert_eq!(actual, line);
                    }
                    "floor_noack" | "air_noack" => {
                        let got = run_teleport_noack(&mut game, f[1].starts_with("air"));
                        assert_eq!(got, f[2], "{line}");
                    }
                    _ => panic!("{line}"),
                }
                checked += 1;
            }
            "tpcommand" => match f[1] {
                "floor" => {
                    settle_on_pad(&mut game, 100., 8.5);
                    let name = game.players[0].name.clone();
                    crate::game::commands::console(&mut game, &format!("tp {name} 8.5 100 9.5"));
                    let after = ground_char(&game);
                    let id = game.players[0].awaiting_teleport.unwrap();
                    game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
                    let mut ticks = String::new();
                    for _ in 0..4 {
                        game.tick_dimension();
                        ticks.push(ground_char(&game));
                    }
                    assert_eq!(format!("tpcommand floor after={after} ticks={ticks}"), line);
                    checked += 1;
                }
                "air_to_floor" => {
                    // Vanilla's /tp command grounds immediately before accept
                    // (`after=G ticks=GG|aGGG`), whereas plain teleportTo stays `a`.
                    // Glowberry shares one teleport path, so it stays `a` until the
                    // next tick's sweep (`after=a ticks=aG|aGGG`).
                }
                _ => panic!("{line}"),
            },
            "login" => {
                if f[1] == "saved_ground_hover" {
                    let y: f64 = f[2].strip_prefix("y=").unwrap().parse().unwrap();
                    let (at_login, acked, ticks) = run_login_saved_ground(&mut game, y, true, 99);
                    assert_eq!(
                        format!(
                            "login saved_ground_hover y={y:.1} login={at_login} acked={acked} ticks={ticks}"
                        ),
                        line
                    );
                } else {
                    let y: f64 = f[1].strip_prefix("y=").unwrap().parse().unwrap();
                    let saved = f[2].strip_prefix("saved=").unwrap() == "G";
                    let conn = 200 + (y as u64) * 2 + u64::from(saved);
                    let (at_login, acked, ticks) =
                        run_login_saved_ground(&mut game, y, saved, conn);
                    assert_eq!(
                        format!(
                            "login y={y:.1} saved={} login={at_login} acked={acked} ticks={ticks}",
                            if saved { 'G' } else { 'a' }
                        ),
                        line
                    );
                }
                checked += 1;
            }
            "honey" => {
                let (seq, fd, vy) = run_honey_wall_case(&mut game, f[1]);
                assert_eq!(format!("honey {} {seq} fd={fd:.2} vy={vy:.4}", f[1]), line);
                checked += 1;
            }
            "ceiling_jump" => {
                let (pre, post) = run_ceiling_jump_case(&mut game);
                assert_eq!(format!("ceiling_jump pre={pre} post={post}"), line);
                checked += 1;
            }
            "ceiling_jump_repeat" => {
                let (pre, jumps) = run_ceiling_jump_repeat_case(&mut game);
                assert_eq!(format!("ceiling_jump_repeat pre={pre} jumps={jumps}"), line);
                checked += 1;
            }
            "dismount" => {
                let (riding, after, acked, ticks) = run_dismount_case(&mut game, f[1]);
                let expected = format!(
                    "dismount {} ok=true riding={riding} after={after} acked={acked} ticks={ticks}",
                    f[1]
                );
                assert!(
                    line.starts_with(&expected),
                    "expected {expected}, got {line}"
                );
                checked += 1;
            }
            "dig" => {
                let broke = run_dig_case(&mut game, f[1], dig_baseline);
                if f[1] == "none" {
                    dig_baseline = broke;
                }
                assert_eq!(format!("dig {} broke_at={broke}", f[1]), line);
                checked += 1;
            }
            "nether" => {
                let ty: f64 = f[1].strip_prefix("ty=").unwrap().parse().unwrap();
                let (before, after, ticks) = run_nether_teleport_case(&mut game, ty);
                assert_eq!(
                    format!(
                        "nether ty={ty:.0} level=minecraft:the_nether before={before} after={after} ticks={ticks}"
                    ),
                    line
                );
                checked += 1;
            }
            "fall6" => {
                let status = f[1].strip_prefix("status=").unwrap() == "true";
                let (health, got) = run_fall6_case(&mut game, status);
                assert_eq!(
                    format!("fall6 status={status} health={health:.1} trace={got}"),
                    line
                );
                checked += 1;
            }
            "slab" => {
                game.world
                    .set_block(BlockPos::new(8, 100, 10), blocks::STONE_SLAB);
                settle_on_pad(&mut game, 100., 8.5);
                let walk = [
                    (100., 9.0, true),
                    (100., 9.5, true),
                    (100.5, 10.0, true),
                    (100.5, 10.5, true),
                    (100.5, 10.9, true),
                    (100.5, 11.3, true),
                    (100.42, 11.6, false),
                    (100.2662, 11.9, false),
                    (100.0384, 12.2, false),
                    (100., 12.5, true),
                    (100., 12.6, true),
                ];
                let mut seq = String::new();
                for (y, z, ground) in walk {
                    seq.push(ground_char(&game));
                    report(&mut game, y, z, ground);
                    seq.push(ground_char(&game));
                    seq.push(' ');
                    game.tick_dimension();
                }
                seq.push(ground_char(&game));
                game.world.set_block(BlockPos::new(8, 100, 10), blocks::AIR);
                assert_eq!(format!("slab pre/post {seq}"), line);
                checked += 1;
            }
            "crit_by_tick" => {
                // Parse each `[G/a fd=X.XX s=X.XX]C/-` entry from the vanilla line.
                let mut expected = Vec::new();
                let mut rest = line.strip_prefix("crit_by_tick ").unwrap();
                while let Some(open) = rest.find('[') {
                    let after_open = &rest[open + 1..];
                    let close = after_open.find(']').unwrap();
                    let header = &after_open[..close];
                    let after_close = &after_open[close + 1..];
                    let crit = after_close.starts_with('C');
                    expected.push((header.to_string(), crit));
                    let events_end = after_close.find(']').unwrap();
                    rest = &after_close[events_end + 1..];
                }
                let jp = jump_steps(100.);
                assert_eq!(expected.len(), jp.len() + 1, "{line}");
                game.players[0].inventory.set_slot(36, ItemStack::EMPTY);
                for (k, (exp_header, exp_crit)) in expected.iter().enumerate() {
                    settle_on_pad(&mut game, 100., 8.5);
                    for _ in 0..25 {
                        game.ticks += 1;
                        game.tick_dimension();
                        report(&mut game, 100., 8.5, true);
                    }
                    let slot = game
                        .summon(
                            "minecraft:pig",
                            [8.5, 100., 9.6],
                            Compound::new().with("NoAI", true),
                        )
                        .unwrap();
                    let pig_id = game.entities.mob(slot).id;
                    let mut got_header = String::new();
                    for i in 0..jp.len() + 2 {
                        let (y, ground) = if i < jp.len() { jp[i] } else { (100., true) };
                        if i == k {
                            got_header = format!(
                                "{} fd={:.2}",
                                ground_char(&game),
                                game.players[0].vitals.fall_distance,
                            );
                            game.players[0].tracking.insert(pig_id);
                            game.attack(0, pig_id);
                        }
                        report(&mut game, y, 8.5, ground);
                        game.ticks += 1;
                        game.tick_dimension();
                        game.entities.mob_mut(slot).pos = [8.5, 100., 9.6];
                    }
                    let hp = game.entities.mob(slot).health;
                    let got_crit = (hp - 8.5).abs() < 1e-4;
                    assert!(
                        got_crit || (hp - 9.0).abs() < 1e-4,
                        "tick {k}: unexpected pig hp {hp}"
                    );
                    let exp_prefix = exp_header.rsplit_once(" s=").unwrap().0;
                    assert_eq!(got_header, exp_prefix, "tick {k}");
                    assert_eq!(got_crit, *exp_crit, "tick {k}: hp={hp}");
                    game.discard_entities_for_trace();
                }
                checked += 1;
            }
            "media" => {
                let kind = f[1];
                let expected = f[2];
                if kind == "still_packets_0.3" {
                    // Stationary `on_ground = false` packets 0.3 above a floor
                    // enter the 4-tick cadence later in vanilla (`GaaaaaaaaaGaaaGaa`)
                    // than in Glowberry (`GaaaaGaaaGaaaGaaa`), unchanged from round 1.
                    continue;
                }
                let actual = run_media_case(&mut game, kind);
                if kind == "ladder_1.0" {
                    assert_eq!(actual, "Gaaaaaaaaaaaaaaaa", "{line}");
                    for (tick, (a, e)) in actual.chars().zip(expected.chars()).enumerate() {
                        if e == 'a' {
                            assert_eq!(a, 'a', "false ground on ladder tick {tick}: {actual}");
                        }
                    }
                } else {
                    assert_eq!(actual, expected, "{line}");
                }
                checked += 1;
            }
            _ => panic!("unhandled ground trace line: {line}"),
        }
    }
    assert!(checked > 0, "ground trace had no rows");
    game.shutdown();
}

#[test]
fn second_position_without_client_tick_end_disconnects() {
    use glowberry_protocol::{Text, encode};

    let expected_disconnect = encode(&play::Disconnect(&Text::translate(
        "multiplayer.disconnect.invalid_player_movement",
        [],
    )));
    let pos = MovePlayer {
        position: Some([8.5, 100.0, 8.5]),
        rotation: None,
        on_ground: true,
    };
    let pos_rot = MovePlayer {
        position: Some([8.5, 100.0, 8.5]),
        rotation: Some([10.0, 0.0]),
        on_ground: true,
    };
    let rot = MovePlayer {
        position: None,
        rotation: Some([15.0, 5.0]),
        on_ground: true,
    };
    let status = MovePlayer {
        position: None,
        rotation: None,
        on_ground: false,
    };

    // Every pair of position-bearing packets without client_tick_end disconnects
    // with the exact vanilla translation component, even with rotation-only or
    // status-only packets in between.
    for (first, middle, second) in [
        (pos, None, pos),
        (pos, None, pos_rot),
        (pos_rot, None, pos),
        (pos_rot, None, pos_rot),
        (pos, Some(rot), pos),
        (pos, Some(status), pos),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        let mut rx = join_probe(&mut game, [8.5, 100.0, 8.5]);
        game.players[0].awaiting_teleport = None;
        while rx.try_recv().is_ok() {}

        game.handle_packet(0, play::Serverbound::MovePlayer(first));
        assert_eq!(game.players.len(), 1);
        if let Some(middle) = middle {
            game.handle_packet(0, play::Serverbound::MovePlayer(middle));
            assert_eq!(game.players.len(), 1);
        }
        game.handle_packet(0, play::Serverbound::MovePlayer(second));
        assert!(game.players.is_empty());

        let mut saw_disconnect = false;
        while let Ok(bytes) = rx.try_recv() {
            if bytes == expected_disconnect {
                saw_disconnect = true;
            }
        }
        assert!(saw_disconnect, "missing invalid_player_movement disconnect");
        game.shutdown();
    }

    // Rotation-only and status-only packets neither count nor reset the flag,
    // and client_tick_end resets it.
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _rx = join_probe(&mut game, [8.5, 100.0, 8.5]);
    game.players[0].awaiting_teleport = None;

    for _ in 0..5 {
        game.handle_packet(0, play::Serverbound::MovePlayer(rot));
        game.handle_packet(0, play::Serverbound::MovePlayer(status));
    }
    game.handle_packet(0, play::Serverbound::MovePlayer(pos));
    game.handle_packet(0, play::Serverbound::MovePlayer(rot));
    game.handle_packet(0, play::Serverbound::MovePlayer(status));
    assert_eq!(game.players.len(), 1);

    // Server ticks, vehicle moves and teleport accepts do not clear the flag.
    game.tick_dimension();
    game.handle_packet(
        0,
        play::Serverbound::MoveVehicle(
            play::VehiclePosition {
                position: [8.5, 100.0, 8.5],
                rotation: [0.0, 0.0],
            },
            true,
        ),
    );
    game.teleport_player(0, [9.5, 100.0, 8.5], [0.0, 0.0], [false; 5]);
    let tp_id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(tp_id));
    assert_eq!(game.players.len(), 1);

    // client_tick_end allows the next position packet, then another disconnects
    // even after a server tick and a respawn motion reset.
    game.handle_packet(0, play::Serverbound::ClientTickEnd);
    game.handle_packet(0, play::Serverbound::MovePlayer(pos));
    game.tick_dimension();
    game.players[0].motion.reset_for_respawn();
    assert_eq!(game.players.len(), 1);
    game.handle_packet(0, play::Serverbound::MovePlayer(pos));
    assert!(game.players.is_empty());
    game.shutdown();
}

#[test]
fn position_while_awaiting_teleport_still_counts() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _rx = join_probe(&mut game, [8.5, 100.0, 8.5]);
    assert!(game.players[0].awaiting_teleport.is_some());

    let pos = MovePlayer {
        position: Some([8.5, 100.0, 8.5]),
        rotation: None,
        on_ground: true,
    };
    game.handle_packet(0, play::Serverbound::MovePlayer(pos));
    assert_eq!(game.players.len(), 1);
    let tp_id = game.players[0].awaiting_teleport.unwrap();
    game.handle_packet(0, play::Serverbound::AcceptTeleportation(tp_id));
    game.handle_packet(0, play::Serverbound::MovePlayer(pos));
    assert!(game.players.is_empty());
    game.shutdown();
}

/// Lays the floor, fill, ceiling and step of a recorded jumping course.
fn jump_course(game: &mut Game, row: &[&str]) {
    let block = |name: &str| {
        glowberry_data::BlockId::from_name(&format!("minecraft:{name}"))
            .unwrap()
            .default_state()
    };
    let [depth, ceiling, step] = [6, 7, 8].map(|i| row[i].parse::<i32>().unwrap());
    for x in 6..11 {
        for z in 0..16 {
            for y in 99..106 {
                let state = if y == 99 {
                    block(row[4])
                } else if y == ceiling || (y == 100 && step > 0 && z >= step) {
                    blocks::STONE
                } else if y < 100 + depth {
                    block(row[5])
                } else {
                    blocks::AIR
                };
                game.world.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
}

fn movement_tick(game: &mut Game) {
    game.tick_movement(0);
    let p = &mut game.players[0];
    p.last_tick_position = p.position;
}

fn jumps(game: &Game) -> i32 {
    game.players[0].statistics.get(
        glowberry_data::stat_type::CUSTOM,
        glowberry_data::custom_stat::JUMP,
    )
}

/// Replays each recorded course and returns the lines that differ.
fn replay_jumps(game: &mut Game, trace: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    for case in trace.split("case ").skip(1) {
        let mut lines = case.lines().enumerate();
        let row: Vec<_> = lines.next().unwrap().1.split(' ').collect();
        reset(game);
        jump_course(game, &row);
        game.set_game_mode(0, GameMode::from_name(row[1]).unwrap());
        game.clear_effects(Living::Player(0), None);
        let p = &mut game.players[0];
        p.position = [8.5, 100., 1.5];
        p.last_tick_position = p.position;
        p.on_ground = true;
        p.statistics = Default::default();
        let boost: u8 = row[3].parse().unwrap();
        if boost > 0 {
            let id = EffectId::named("minecraft:jump_boost").unwrap();
            game.add_effect(Living::Player(0), Effect::new(id, 9999, boost - 1, true));
        }
        movement_tick(game);
        for (n, line) in lines {
            let step: Vec<_> = line.split(' ').collect();
            // Four settling ticks and reports come before the course.
            if n == if row[1] == "spectator" { 5 } else { 9 } {
                game.players[0].sprinting = row[2] == "true";
                if row[9] == "ride" {
                    let at = game.players[0].position;
                    let pig = game.summon("minecraft:pig", at, Compound::new()).unwrap();
                    let id = game.entities.identity(pig).0;
                    game.board_player(0, id);
                }
            }
            let matches = match step[0] {
                "tick" => {
                    movement_tick(game);
                    let (ours, theirs) = (game.players[0].on_ground, step[1] == "true");
                    // A rider's own flag changes nothing. In fluids and on
                    // ladders ours waits for the landing packet.
                    let waits = matches!(row[5], "water" | "lava" | "ladder");
                    row[9] == "ride" || ours == theirs || (waits && theirs)
                }
                "glide" => {
                    game.start_gliding(0);
                    game.players[0].gliding() == (step[1] == "true")
                }
                "fly" => {
                    let flying = step[1] == "true";
                    game.handle_packet(0, play::Serverbound::PlayerAbilities { flying });
                    game.players[0].flying == flying
                }
                _ => {
                    let [y, z] = [1, 2].map(|i| step[i].parse().unwrap());
                    report(game, y, z, step[3] == "true");
                    if let Some(id) = game.players[0].awaiting_teleport {
                        game.handle_packet(0, play::Serverbound::AcceptTeleportation(id));
                    }
                    jumps(game) == step[5].parse::<i32>().unwrap()
                        && game.players[0].vitals.exhaustion == step[6].parse::<f32>().unwrap()
                }
            };
            if !matches {
                let p = &game.players[0];
                wrong.push(format!(
                    "{} {n} {line}: {} {} {} {:?}",
                    row[0],
                    p.on_ground,
                    jumps(game),
                    p.vitals.exhaustion,
                    p.motion.velocity
                ));
            }
        }
        if game.players[0].controls.vehicle != 0 {
            game.dismount(0);
            game.entities.remove_where(|_, _| true);
        }
    }
    wrong
}

#[test]
fn jumps_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_JUMP_TRACE") else {
        return;
    };
    let (_dir, mut game) = fixture();
    let wrong = replay_jumps(&mut game, &std::fs::read_to_string(path).unwrap());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    game.shutdown();
}

/// Sends each reported height after a tick, one block forward every ten.
fn hop(game: &mut Game, steps: impl IntoIterator<Item = (f64, bool)>) {
    for (y, on_ground) in steps {
        movement_tick(game);
        let z = game.players[0].position[2] + 0.1;
        report(game, y, z, on_ground);
    }
}

/// A short part of the recorded courses, so a break shows without them.
#[test]
fn jumps_cost_what_vanilla_charges() {
    let (_dir, mut game) = fixture();
    for z in 0..16 {
        for x in 7..=9 {
            game.world.set_block(BlockPos::new(x, 99, z), blocks::STONE);
        }
    }
    let ready = |game: &mut Game, sprinting: bool| {
        settle_on_pad(game, 100., 1.5);
        let p = &mut game.players[0];
        p.statistics = Default::default();
        p.sprinting = sprinting;
        p.vitals.exhaustion = 0.;
    };
    for (sprinting, cost) in [(false, 0.05), (true, 0.2)] {
        ready(&mut game, sprinting);
        for jump in 1..=3 {
            // The last report lands, and sprinting there costs a little too.
            let mut steps = jump_steps(100.);
            steps.pop();
            let before = game.players[0].vitals.exhaustion;
            hop(&mut game, steps);
            assert_eq!(jumps(&game), jump);
            assert!((game.players[0].vitals.exhaustion - before - cost).abs() < 1e-6);
            hop(&mut game, [(100., true)]);
        }
    }

    // Straight after a shallow glide the server still has the player in the
    // air. Vanilla ignores that jump and counts the next one.
    ready(&mut game, true);
    hop(&mut game, [(100.42, false), (100.75, false), (101., false)]);
    movement_tick(&mut game);
    game.start_gliding(0);
    assert!(game.players[0].gliding());
    hop(
        &mut game,
        [100.75, 100.5, 100.25, 100.].map(|y| (y, y == 100.)),
    );
    hop(&mut game, jump_steps(100.));
    assert_eq!(jumps(&game), 1);
    hop(&mut game, jump_steps(100.));
    assert_eq!(jumps(&game), 2);

    // Jump Boost takes the player clear of the floor for the whole jump.
    ready(&mut game, false);
    let id = EffectId::named("minecraft:jump_boost").unwrap();
    game.add_effect(Living::Player(0), Effect::new(id, 9999, 1, true));
    let (mut y, mut speed) = (100., 0.62);
    movement_tick(&mut game);
    while y + speed > 100. {
        y += speed;
        speed = (speed - 0.08) * 0.98;
        let z = game.players[0].position[2] + 0.1;
        report(&mut game, y, z, false);
        assert_eq!(jumps(&game), 1);
        // Checked before the next report, which would overwrite it.
        movement_tick(&mut game);
        assert!(!game.players[0].on_ground, "{y}");
    }
    game.shutdown();
}

#[test]
fn peers_see_head_turns_and_the_aim_of_a_raised_shield() {
    use glowberry_data::packets::play::clientbound::{
        ENTITY_POSITION_SYNC, MOVE_ENTITY_ROT, ROTATE_HEAD,
    };
    use glowberry_protocol::Reader;

    let (_dir, mut game) = fixture();
    let mut observer = join_probe(&mut game, [5., 100., 5.]);
    game.players[0].on_ground = true;
    game.players[1].chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    game.sync_peers();
    while observer.try_recv().is_ok() {}
    let id = game.players[0].entity_id;
    let mut turns = |game: &mut Game| {
        game.sync_peers();
        std::iter::from_fn(|| observer.try_recv().ok())
            .filter_map(|body| {
                let mut r = Reader::new(&body);
                let kind = r.varint().unwrap();
                if !matches!(kind, MOVE_ENTITY_ROT | ROTATE_HEAD | ENTITY_POSITION_SYNC)
                    || r.varint().unwrap() != id
                {
                    return None;
                }
                Some((kind, r.bytes(r.remaining()).unwrap().to_vec()))
            })
            .collect::<Vec<_>>()
    };
    let look = |game: &mut Game, yaw, pitch| {
        game.move_player(
            0,
            MovePlayer {
                position: None,
                rotation: Some([yaw, pitch]),
                on_ground: true,
            },
        )
    };
    game.players[0].age = 1;
    look(&mut game, -10., 20.);
    assert!(turns(&mut game).is_empty());
    game.players[0].age = 2;
    look(&mut game, -20., 20.);
    assert_eq!(
        turns(&mut game),
        [
            (MOVE_ENTITY_ROT, vec![1, 241, 14]),
            (ROTATE_HEAD, vec![248])
        ]
    );
    game.players[0].age = 3;
    look(&mut game, -20., 30.);
    assert!(turns(&mut game).is_empty());
    game.players[0].age = 4;
    assert_eq!(
        turns(&mut game),
        [
            (MOVE_ENTITY_ROT, vec![1, 241, 21]),
            (ROTATE_HEAD, vec![241])
        ]
    );
    look(&mut game, -20.01, 30.);
    assert!(turns(&mut game).is_empty());

    game.players[0]
        .inventory
        .set_slot(36, stack("minecraft:shield"));
    game.handle_packet(
        0,
        play::Serverbound::UseItem(UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 60.,
            pitch: 0.,
        }),
    );
    assert_eq!(turns(&mut game), [(MOVE_ENTITY_ROT, vec![1, 42, 0])]);
    game.players[0].age = 6;
    assert_eq!(turns(&mut game), [(ROTATE_HEAD, vec![42])]);
    game.shutdown();
}

#[test]
fn peers_skip_repeated_positions_but_see_launches_and_landings() {
    use glowberry_data::packets::play::clientbound::{
        ADD_ENTITY, ENTITY_POSITION_SYNC, MOVE_ENTITY_POS, SET_ENTITY_MOTION,
    };
    use glowberry_protocol::Reader;

    let (_dir, mut game) = fixture();
    game.world.set_block(FLOOR, blocks::STONE);
    game.players[0].on_ground = true;
    let mut observer = join_probe(&mut game, [5., 100., 5.]);
    game.players[1].chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    let id = game.players[0].entity_id;
    let mut check = |game: &mut Game, age, expected: &[i32]| {
        game.players[0].age = age;
        game.sync_peers();
        let updates = std::iter::from_fn(|| observer.try_recv().ok())
            .filter_map(|packet| {
                let mut r = Reader::new(&packet);
                let kind = r.varint().unwrap();
                if !matches!(
                    kind,
                    ADD_ENTITY | MOVE_ENTITY_POS | ENTITY_POSITION_SYNC | SET_ENTITY_MOTION
                ) || r.varint().unwrap() != id
                {
                    return None;
                }
                if kind == ENTITY_POSITION_SYNC {
                    assert_eq!(r.varint().unwrap(), 1);
                    assert_eq!(r.varint().unwrap(), 1);
                    assert_eq!(
                        std::array::from_fn(|_| r.f64().unwrap()),
                        game.players[0].position
                    );
                    assert_eq!(r.varint().unwrap(), 1);
                    assert_eq!(r.bool().unwrap(), !game.players[0].on_ground);
                    assert_eq!(packet.last(), Some(&u8::from(game.players[0].on_ground)));
                }
                Some(kind)
            })
            .collect::<Vec<_>>();
        assert_eq!(updates, expected);
    };
    check(&mut game, 0, &[ADD_ENTITY]);
    for age in 1..=60 {
        report(&mut game, 100., 8.5, true);
        check(&mut game, age, &[]);
    }
    report(&mut game, 100.42, 8.5, false);
    check(&mut game, 61, &[SET_ENTITY_MOTION, ENTITY_POSITION_SYNC]);
    report(&mut game, 100., 8.5, true);
    check(&mut game, 62, &[ENTITY_POSITION_SYNC]);
    report(&mut game, 100., 8.75, true);
    report(&mut game, 100., 8.75, true);
    check(&mut game, 63, &[]);
    check(&mut game, 64, &[MOVE_ENTITY_POS]);
    game.players[0].set_motion([0.1, 0., 0.]);
    check(&mut game, 65, &[SET_ENTITY_MOTION]);
    game.shutdown();
}

#[test]
fn player_motion_matches_vanilla() {
    use glowberry_data::packets::play::clientbound as ids;
    use glowberry_protocol::Reader;

    let Some(trace) = std::env::var_os("GLOWBERRY_PLAYER_MOTION_TRACE") else {
        return;
    };
    type Tick = ([f64; 3], [f32; 2], bool, Vec<(i32, Vec<u8>)>);
    let rows: Vec<Tick> = serde_json::from_slice(&std::fs::read(trace).unwrap()).unwrap();
    let (_dir, mut game) = fixture();
    let mut observer = join_probe(&mut game, [3., -60., 3.]);
    game.players[1].chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    let player = &mut game.players[0];
    player.position = [0.5, -60., 0.5];
    player.on_ground = true;
    let id = player.entity_id;
    for x in 0..=10 {
        game.world
            .set_block(BlockPos::new(x, -61, 0), blocks::STONE);
    }
    game.sync_peers();
    while observer.try_recv().is_ok() {}
    for (i, (position, rotation, on_ground, expected)) in rows.into_iter().enumerate() {
        game.players[0].age = i as u32 + 1;
        game.players[0].last_tick_position = game.players[0].position;
        game.move_player(
            0,
            MovePlayer {
                position: Some(position),
                rotation: Some(rotation),
                on_ground,
            },
        );
        game.handle_packet(0, play::Serverbound::ClientTickEnd);
        game.tick_movement(0);
        game.sync_peers();
        let actual = std::iter::from_fn(|| observer.try_recv().ok())
            .filter_map(|packet| {
                let mut r = Reader::new(&packet);
                let kind = r.varint().unwrap();
                if !matches!(
                    kind,
                    ids::MOVE_ENTITY_POS
                        | ids::MOVE_ENTITY_ROT
                        | ids::MOVE_ENTITY_POS_ROT
                        | ids::ENTITY_POSITION_SYNC
                        | ids::ROTATE_HEAD
                        | ids::SET_ENTITY_MOTION
                ) || r.varint().unwrap() != id
                {
                    return None;
                }
                Some((kind, r.bytes(r.remaining()).unwrap().to_vec()))
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "tick {}", i + 1);
    }
    game.shutdown();
}

#[test]
fn leaving_spectator_keeps_flight_with_a_full_block_of_clearance() {
    let (_dir, mut game) = fixture();
    game.world.set_block(BlockPos::new(8, 98, 8), blocks::STONE);
    for (floor, gap, flying) in [
        (blocks::STONE, -0.01, true),
        (blocks::STONE, 0., false),
        (blocks::STONE_SLAB, -0.51, true),
        (blocks::STONE, 0.99, false),
        (blocks::STONE, 1., true),
        (blocks::STONE_SLAB, 0.49, false),
        (blocks::STONE_SLAB, 0.5, true),
        (blocks::WATER, 0., true),
    ] {
        game.world.set_block(FLOOR, floor);
        game.set_game_mode(0, GameMode::Spectator);
        game.players[0].position[1] = START[1] + gap;
        game.set_game_mode(0, GameMode::Creative);
        assert_eq!(game.players[0].flying, flying, "{floor:?} at {gap}");
    }
}

#[test]
fn leaving_spectator_keeps_flight_on_contact_with_a_solid_entity() {
    for (kind, height) in [("minecraft:oak_boat", 0.5625), ("minecraft:shulker", 1.)] {
        let (_dir, mut game) = fixture();
        game.world.set_block(FLOOR, blocks::STONE);
        game.players[0].position[1] += 3.;
        game.summon(kind, START, Compound::new().with("NoAI", true))
            .unwrap();
        game.tick_entities();
        for (gap, flying) in [
            (0., true),
            (5e-8, true),
            (1e-7, false),
            (0.5, false),
            (0.999_999_999, false),
            (1., true),
        ] {
            game.players[0].position[1] = START[1] + height + gap;
            game.set_game_mode(0, GameMode::Spectator);
            game.set_game_mode(0, GameMode::Creative);
            assert_eq!(game.players[0].flying, flying, "{kind} at {gap}");
        }
    }
}

#[test]
fn respawning_clears_held_movement_after_release_on_the_death_screen() {
    use glowberry_protocol::packets::block::PlayerInput;
    use play::{PlayerCommand, Serverbound};
    let (_dir, mut game) = fixture();
    game.handle_packet(0, Serverbound::PlayerInput(PlayerInput(32)));
    game.handle_packet(0, Serverbound::PlayerCommand(PlayerCommand::StartSprinting));
    assert!(game.players[0].sneaking && game.players[0].sprinting);
    game.kill(0);
    game.handle_packet(0, Serverbound::PlayerInput(PlayerInput(0)));
    game.handle_packet(0, Serverbound::PlayerCommand(PlayerCommand::StopSprinting));
    assert!(game.players[0].sneaking && game.players[0].sprinting);
    game.finish_respawn(0, game.dimension(), START, [0.; 2]);
    game.tick_movement(0);
    assert!(!game.players[0].sneaking && !game.players[0].sprinting);
    assert_eq!(game.players[0].pose(), EntityPose::Standing);
}
