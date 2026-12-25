//! A bat hangs flush with the ceiling and steers towards nearby air when awake.

use glowberry_protocol::packets::{
    block::{BlockPos, LevelEvent},
    play::GameMode,
};

use super::{Game, Slot, distance_squared};
use crate::{
    block::Effect,
    entity::mob::{Mob, block_at, vanilla::bat},
};

impl Game {
    pub(super) fn fly_bat(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0.0 || mob.no_ai {
            mob.clear_small_motion();
            return;
        }
        let at = block_at(mob.pos);
        let ceiling = self
            .world
            .block(BlockPos::new(at.x, at.y + 1, at.z))
            .data()
            .conducts_redstone();
        if bat::roosting(mob) {
            mob.clear_small_motion();
            if !ceiling
                || self.players.iter().any(|p| {
                    p.game_mode != GameMode::Spectator
                        && !p.vitals.is_dead()
                        && distance_squared(p.position, mob.pos) < 16.0
                })
            {
                bat::set_roosting(mob, false);
                if !mob.flags.silent() {
                    self.apply_effects([Effect::Event {
                        except: None,
                        event: LevelEvent {
                            event: 1025,
                            pos: at,
                            data: 0,
                            global: false,
                        },
                    }]);
                }
            } else if self.rng.below(200) == 0 {
                mob.head_yaw = self.rng.below(360) as f32;
            }
            return;
        }

        if mob.ticks.is_multiple_of(3) {
            self.world.game_event(
                &self.rules,
                glowberry_data::game_event::FLAP,
                mob.pos,
                false,
                None,
            );
        }
        // The target is only a few blocks away. Recover its nearest coordinate
        // from each low byte, including across zero and chunk boundaries.
        let origin = [at.x, at.y, at.z];
        let mut point = std::array::from_fn::<_, 3, _>(|i| {
            origin[i] + i32::from(mob.state[i + 1].wrapping_sub(origin[i] as u8) as i8)
        });
        if mob.state[4] == 0
            || point[1] <= self.world.min_y()
            || !self
                .world
                .block(BlockPos::new(point[0], point[1], point[2]))
                .data()
                .is_air()
            || distance_squared(mob.pos, point.map(|v| f64::from(v) + 0.5)) < 4.0
            || self.rng.below(30) == 0
        {
            let mut offset = || self.rng.below(7) as i32 - self.rng.below(7) as i32;
            point = [at.x + offset(), at.y, at.z + offset()];
            point[1] += self.rng.below(6) as i32 - 2;
            mob.state[1..4].copy_from_slice(&point.map(|v| v as u8));
            mob.state[4] = 1;
        }
        let delta = std::array::from_fn(|i| {
            f64::from(point[i]) + if i == 1 { 0.1 } else { 0.5 } - mob.pos[i]
        });
        steer(mob, delta);
        if ceiling && self.rng.below(100) == 0 {
            bat::set_roosting(mob, true);
        }
    }
}

fn steer(mob: &mut Mob, delta: [f64; 3]) {
    mob.clear_small_motion();
    for (i, distance) in delta.into_iter().enumerate() {
        let speed: f64 = if i == 1 { f64::from(0.7_f32) } else { 0.5 };
        let desired = if distance == 0.0 {
            0.0
        } else {
            speed.copysign(distance)
        };
        mob.vel[i] += (desired - mob.vel[i]) * f64::from(0.1_f32);
    }
    let heading = (-mob.vel[0]).atan2(mob.vel[2]).to_degrees() as f32;
    mob.yaw += crate::game::commands::wrap_degrees(heading - mob.yaw);
    mob.head_yaw = mob.yaw;
}

pub(super) fn finish_motion(mob: &mut Mob) {
    if bat::roosting(mob) {
        mob.vel = [0.; 3];
        mob.pos[1] = mob.pos[1].floor() + 1. - mob.dimensions()[1];
    } else {
        mob.vel[1] *= 0.6;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        entity::{
            mob::{Metadata, test_type},
            saved::StoredEntity,
        },
        game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        loot,
        rng::Rng,
        world::chunk::ChunkPos,
    };
    use glowberry_data::block;
    use glowberry_protocol::{item::ItemStack, packets::play::EntityData};

    const CHUNK: ChunkPos = ChunkPos { x: 0, z: 0 };
    const ROOF: BlockPos = BlockPos::new(8, 81, 8);
    const START: [f64; 3] = [8.5, 80., 8.5];

    fn plot() -> (TestWorld, Game, Slot) {
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        load(&mut game, CHUNK);
        game.world.set_block(ROOF, block::STONE);
        let slot = game.spawn_from_id(test_type(bat::NAME), START, 0.);
        game.rng = Rng::seeded(42);
        (dir, game, slot)
    }

    #[test]
    fn roosting_bat_survives_reload_and_wakes_when_the_roof_goes() {
        let (dir, mut game, slot) = plot();
        game.tick_mob(slot, 0);
        let mob = game.entities.mob(slot);
        assert!(bat::roosting(mob));
        assert_eq!(mob.pos[1] + mob.dimensions()[1], 81.);
        let expected = (mob.uuid, mob.pos);
        game.shutdown_entities();
        game.world.shutdown();

        let mut game = open_game(&dir.0);
        load(&mut game, CHUNK);
        let slot = game
            .entities
            .mob_slots()
            .find(|&s| game.entities.mob(s).uuid == expected.0)
            .unwrap();
        game.tick_mob(slot, 0);
        let mob = game.entities.mob(slot);
        assert!(bat::roosting(mob));
        assert_eq!(mob.pos, expected.1);
        game.world.set_block(ROOF, block::AIR);
        game.tick_mob(slot, 0);
        assert!(!bat::roosting(game.entities.mob(slot)));
        game.tick_mob(slot, 0);
        assert_ne!(game.entities.mob(slot).pos, expected.1);
        game.world.shutdown();
    }

    #[test]
    fn bat_flight_matches_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_BAT_FLIGHT") else {
            return;
        };
        let (_dir, mut game, slot) = plot();
        game.world.set_block(ROOF, block::AIR);
        let mob = game.entities.mob_mut(slot);
        bat::set_roosting(mob, false);
        let mut frames = 0;
        for row in std::fs::read_to_string(path).unwrap().lines() {
            let fields: Vec<_> = row.split_whitespace().collect();
            assert_eq!(fields[0], "fly");
            assert_eq!(fields[1].parse::<usize>().unwrap(), frames / 300);
            assert_eq!(fields[2].parse::<usize>().unwrap(), frames % 300);
            if fields[2] == "0" {
                mob.pos = [8.5, 100., 8.5];
                mob.vel = [0.; 3];
                mob.yaw = 0.;
            }
            let expected = fields[3..]
                .iter()
                .map(|s| s.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            // Remove inertia from the recorded displacement. Only keep the
            // direction, so steering speed and drag are still under test.
            let direction = std::array::from_fn(|i| {
                let residual = expected[i] - mob.pos[i] - 0.9 * mob.vel[i];
                if residual.abs() < 0.01 {
                    0.
                } else {
                    residual.signum()
                }
            });
            steer(mob, direction);
            mob.tick_motion(&game.world, None, None, None, &mut game.rng);
            finish_motion(mob);
            for (actual, value) in mob.pos.into_iter().chain(mob.vel).zip(&expected) {
                assert!((actual - value).abs() < 1e-9, "{row}: {actual}");
            }
            assert!(
                (f64::from(mob.yaw) - expected[6]).abs() < 0.01,
                "{row}: {}",
                mob.yaw
            );
            frames += 1;
        }
        assert_eq!(frames, 1200);
        game.world.shutdown();
    }

    fn heard(packets: &mut crate::net::OutboundReceiver) -> String {
        use glowberry_data::{SoundEventId, packets::play::clientbound as ids};
        use glowberry_protocol::Reader;
        let mut events = Vec::new();
        while let Ok(body) = packets.try_recv() {
            let mut reader = Reader::new(&body);
            match reader.varint().unwrap() {
                ids::SOUND | ids::SOUND_ENTITY => {
                    let sound = SoundEventId((reader.varint().unwrap() - 1) as u16);
                    events.push(sound.name().trim_start_matches("minecraft:").to_owned());
                }
                ids::LEVEL_EVENT => {
                    let id = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                    let pos = BlockPos::from_packed(reader.i64().unwrap());
                    let data = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                    events.push(format!("event:{id}:{}:{}:{}:{data}", pos.x, pos.y, pos.z));
                }
                _ => {}
            }
        }
        if events.is_empty() {
            "-".into()
        } else {
            events.join("/")
        }
    }

    #[test]
    fn bat_ceilings_and_drift_match_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_BAT_TRACE") else {
            return;
        };
        let (_dir, mut game, slot) = plot();
        let mut counts = [0; 2];
        for row in std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .take_while(|r| !r.starts_with("stats "))
        {
            let fields: Vec<_> = row.split_whitespace().collect();
            match fields.as_slice() {
                ["ceiling", state, resting] => {
                    game.world
                        .set_block(ROOF, glowberry_data::BlockState(state.parse().unwrap()));
                    let mob = game.entities.mob_mut(slot);
                    mob.pos = START;
                    mob.vel = [0.; 3];
                    bat::set_roosting(mob, true);
                    game.tick_mob(slot, 0);
                    assert_eq!(
                        bat::roosting(game.entities.mob(slot)),
                        resting.parse::<bool>().unwrap(),
                        "{row}"
                    );
                    counts[0] += 1;
                }
                ["drift", mode, speed, expected @ ..] => {
                    game.world.set_block(ROOF, block::AIR);
                    let slot = game.spawn_from_id(test_type(bat::NAME), START, 0.);
                    let mob = game.entities.mob_mut(slot);
                    bat::set_roosting(mob, false);
                    let speed = speed.parse::<f64>().unwrap();
                    mob.vel = [speed, -speed, speed];
                    match *mode {
                        "noai" => mob.no_ai = true,
                        "dying" => mob.health = 0.,
                        "riding" => {
                            // Hold the target direction fixed across all three incoming speeds.
                            mob.state[1..].copy_from_slice(&[3, 85, 13, 1]);
                            game.rng = Rng::seeded(42);
                            let pig = game.spawn_from_id(test_type("minecraft:pig"), START, 0.);
                            game.entities.mount(pig, slot);
                        }
                        _ => panic!("{row}"),
                    }
                    game.tick_mob(slot, 0);
                    let mob = game.entities.mob(slot);
                    assert_eq!(expected.len(), 6);
                    for (actual, value) in mob.pos.into_iter().chain(mob.vel).zip(expected) {
                        assert!(
                            (actual - value.parse::<f64>().unwrap()).abs() < 1e-6,
                            "{row}: {actual}"
                        );
                    }
                    counts[1] += 1;
                }
                _ => panic!("{row}"),
            }
        }
        assert_eq!(counts, [14, 9]);
        game.world.shutdown();
    }

    #[test]
    fn bat_roosts_match_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_BAT_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mut encounters = 0;
        for encounter in trace.split("stats ").skip(1) {
            let (_dir, mut game, slot) = plot();
            let mut packets = join_probe(&mut game, [8.5, 80., 18.5]);
            heard(&mut packets);
            let mut lines = encounter.lines();
            let stats: Vec<_> = lines.next().unwrap().split_whitespace().collect();
            let mob = game.entities.mob_mut(slot);
            assert_eq!(
                mob.dimensions().map(|d| d as f32),
                std::array::from_fn(|i| stats[i].parse::<f32>().unwrap())
            );
            assert_eq!(mob.ty.hooks.cluster_limit, stats[3].parse::<u8>().unwrap());
            assert_eq!(mob.age < 0, stats[4] == "true");
            assert_eq!(mob.health, stats[5].parse::<f32>().unwrap());
            assert_eq!(
                mob.ty.tracking_range,
                16. * stats[6].parse::<f64>().unwrap()
            );
            let used = loot::interact(
                &mut game.world,
                mob,
                ItemStack::EMPTY.item(),
                &mut game.rng,
                None,
            );
            assert_eq!(used.is_some(), stats[7] == "true");
            for tick in 0..5 {
                let row = lines.next().unwrap();
                let f: Vec<_> = row.split_whitespace().collect();
                assert_eq!(tick, f[2].parse::<usize>().unwrap());
                if tick == 1 {
                    game.players[0].position[2] = 12.5;
                }
                if tick == 2 {
                    match f[1] {
                        "roof" => {
                            game.world.set_block(ROOF, block::AIR);
                        }
                        "player" => game.players[0].position[2] = 11.5,
                        "hit" => {
                            game.damage_mob(slot, 1., "minecraft:generic", None, 0, false);
                        }
                        _ => panic!("{row}"),
                    }
                }
                game.tick_mob(slot, 0);
                assert_eq!(heard(&mut packets), f[12], "{row}");
                let mob = game.entities.mob(slot);
                let nbt = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
                assert_eq!(nbt.byte("BatFlags"), Some(f[9].parse().unwrap()), "{row}");
                let mut data = Metadata::new();
                mob.ty.hooks.metadata.unwrap()(mob, &mut data);
                let [(16, EntityData::Byte(flag))] = data.as_slice() else {
                    panic!("{row}")
                };
                assert_eq!(*flag, u8::from(f[10] == "[16=1]"), "{row}");
                assert_eq!(mob.health, f[11].parse::<f32>().unwrap(), "{row}");
                if tick < 2 || (tick == 2 && f[1] != "hit") {
                    for (actual, expected) in mob.pos.into_iter().chain(mob.vel).zip(&f[3..9]) {
                        assert!(
                            (actual - expected.parse::<f64>().unwrap()).abs() < 1e-9,
                            "{row}: {actual}"
                        );
                    }
                }
            }
            let mob = game.entities.mob_mut(slot);
            mob.player_damage_ticks = 100;
            let drops = loot::mob_drops(mob, 0, &mut game.rng).count();
            let xp = loot::mob_experience(mob, &mut game.rng);
            assert_eq!(lines.next().unwrap(), format!("loot {drops} {xp}"));
            game.world.shutdown();
            encounters += 1;
        }
        assert_eq!(encounters, 3);
    }
}
