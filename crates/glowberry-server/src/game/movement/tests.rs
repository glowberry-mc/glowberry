use super::*;
use crate::{
    entity::{
        projectile::{RocketFlight, Thrown},
        saved::StoredEntity,
    },
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    vitals::Vitals,
};
use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::{
    ItemId,
    property::{SLAB_TYPE, SlabLayer},
};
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
    game.set_sneaking(0, matches!(name, "sneak" | "edge"));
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
                ball.thrown = Some(Thrown::Rocket {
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
                game.entities.fireball_mut(slot).thrown = Some(Thrown::Rocket {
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
            "start" => {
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
                    "water" => {
                        game.world.set_block(FEET, blocks::WATER);
                    }
                    "ground" => p.on_ground = true,
                    "flying" => p.flying = true,
                    "air" => (),
                    _ => panic!("{line}"),
                }
                game.start_gliding(0);
                assert_eq!(game.players[0].gliding(), yes(2), "{line}");
                game.tick_movement(0);
                assert_eq!(game.players[0].gliding(), yes(3), "{line}");
            }
            "fall" => {
                plot(&mut game, f[1]);
                game.players[0].position[1] = 110.;
                game.players[0].last_tick_position[1] = 110.;
                let mut speed = 0.;
                let mut y = 110_f64;
                while y > 100. {
                    speed = (speed - 0.08) * 0.98;
                    y = (y + speed).max(100.);
                    report(&mut game, y, 8.5, y == 100.);
                    game.tick_movement(0);
                    game.tick_player_use(0);
                }
                let p = &game.players[0];
                close(p.position[1], f[2]);
                assert_eq!(20. - p.vitals.health, n(3) as f32, "{line}");
                close(p.motion.velocity()[1], f[4]);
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
