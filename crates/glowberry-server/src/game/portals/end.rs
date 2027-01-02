//! The End platform and the shared return to a saved point after credits or death.

use glowberry_data::{Aabb, block};
use glowberry_protocol::packets::{
    block::{BlockPos, LevelEvent},
    play,
};

use super::{Arrival, COOLDOWN, SpawnTarget, Travel, load_exit};
use crate::{
    block::flags,
    game::{
        Game,
        respawn::{Search, respawn_at},
    },
    world::{Dimension, chunk::ChunkPos},
};

// Players arrive one block lower than the End's spawn point at (100, 50, 0).
const END_ARRIVAL: BlockPos = BlockPos::new(100, 49, 0);

impl Game {
    pub(super) fn enter_end_portal(&mut self, index: usize) {
        if self.dimension() == Dimension::End {
            if !self.players[index].seen_credits {
                self.close_open_container(index, false);
                self.cancel_bow(index);
                let player = &mut self.players[index];
                player.seen_credits = true;
                player.credits_pending = true;
                player.moved = false;
                player.stream = None;
                if let Some(data) = &mut player.data {
                    data.set_seen_credits();
                }
                player.send(&play::GameEvent {
                    kind: play::GameEventKind::WinGame,
                    param: 0.0,
                });
                self.unpair_player(index);
            } else {
                self.queue_respawn(index, false);
            }
            return;
        }
        let chunk = ChunkPos::of_block(END_ARRIVAL);
        self.travels.push(Travel {
            conn: self.players[index].conn,
            from: self.dimension(),
            to: Dimension::End,
            arrival: Arrival::EndPlatform,
            held: [chunk; 2],
        });
    }

    pub(in crate::game) fn finish_end_credits(&mut self, index: usize) {
        let conn = self.players[index].conn;
        if !self.travels.iter().any(|travel| travel.conn == conn) {
            self.queue_respawn(index, false);
        }
    }

    pub(in crate::game) fn respawn(&mut self, index: usize) {
        if self.players[index].vitals.is_dead() {
            let conn = self.players[index].conn;
            self.travels.retain(|trip| {
                trip.conn != conn || matches!(trip.arrival, Arrival::Respawn { death: true, .. })
            });
            if !self.travels.iter().any(|trip| trip.conn == conn) {
                self.queue_respawn(index, true);
            }
        }
    }

    fn queue_respawn(&mut self, index: usize, death: bool) {
        let player = &self.players[index];
        let point = player
            .data
            .as_ref()
            .and_then(glowberry_anvil::PlayerData::respawn);
        let to = point
            .as_ref()
            .and_then(|point| Dimension::from_id(&point.dimension))
            .unwrap_or_else(|| self.world.spawn_dimension());
        let [x, y, z] = point
            .as_ref()
            .map_or(self.world.spawn().pos, |point| point.pos);
        let chunk = ChunkPos::of_block(BlockPos::new(x, y, z));
        let target = match point {
            Some(point) => SpawnTarget::Saved(point),
            None => SpawnTarget::World(Search::respawn(&self.world, &mut self.rng)),
        };
        self.travels.push(Travel {
            conn: player.conn,
            from: self.dimension(),
            to,
            arrival: Arrival::Respawn { target, death },
            held: [chunk; 2],
        });
    }

    /// Keep the search across ticks while a chunk is loading. Switching to
    /// world spawn discards the failed point so its message is sent once.
    fn find_spawn(&mut self, travel: &mut Travel) -> Option<([f64; 3], [f32; 2])> {
        let Arrival::Respawn { target, death } = &mut travel.arrival else {
            unreachable!("only respawns have a spawn target");
        };
        if let SpawnTarget::Saved(point) = target {
            if Dimension::from_id(&point.dimension) == Some(travel.to)
                && point.pos.into_iter().all(|n| n.unsigned_abs() < 30_000_000)
            {
                self.enter(travel.to);
                let [x, y, z] = point.pos;
                let at = BlockPos::new(x, y, z);
                if !load_exit(&mut self.world, &mut travel.held, at, 2) {
                    return None;
                }
                if let Some(spawn) = respawn_at(&self.world, travel.to, at, point) {
                    if *death && !point.forced && travel.to.environment() == Dimension::Nether {
                        self.deplete_anchor(at);
                    }
                    return Some(spawn);
                }
            }
            let index = self.locate(travel.conn)?;
            let player = &mut self.players[index];
            if (*death || player.credits_pending)
                && let Some(data) = &mut player.data
            {
                data.set_respawn(None);
            }
            player.send(&play::GameEvent {
                kind: play::GameEventKind::NoRespawnBlockAvailable,
                param: 0.0,
            });
            travel.to = self.world.spawn_dimension();
            *target = SpawnTarget::World(Search::respawn(&self.world, &mut self.rng));
        }
        let SpawnTarget::World(search) = target else {
            unreachable!()
        };
        self.enter(travel.to);
        let spawn = search.spawn;
        let pos = search.next_position(&mut self.world, &mut travel.held)?;
        Some((pos, [spawn.yaw, spawn.pitch]))
    }

    pub(super) fn arrive_at_spawn(&mut self, index: usize, travel: &mut Travel) -> bool {
        let pitch = self.players[index].pitch;
        let to_platform = matches!(travel.arrival, Arrival::EndPlatform);
        let (position, rotation) = if to_platform {
            self.enter(Dimension::End);
            if !load_exit(&mut self.world, &mut travel.held, END_ARRIVAL, 2) {
                return false;
            }
            self.build_end_platform();
            (bottom_centre(END_ARRIVAL), [90.0, pitch])
        } else {
            let Some(spawn) = self.find_spawn(travel) else {
                return false;
            };
            spawn
        };
        let Some(index) = self.locate(travel.conn) else {
            return true;
        };
        if matches!(travel.arrival, Arrival::Respawn { death: true, .. }) {
            self.finish_respawn(index, travel.to, position, rotation);
            return true;
        }
        self.players[index].portal_time = 0;
        self.players[index].portal_cooldown = COOLDOWN;
        if self.dimension() == travel.to {
            self.players[index].credits_pending = false;
            self.teleport_player(index, position, rotation, [false; 5]);
            return true;
        }
        let index = self.change_dimension(index, travel.to, position, rotation, to_platform);
        if to_platform {
            self.players[index].send(&LevelEvent {
                event: LevelEvent::PORTAL_TRAVEL,
                pos: BlockPos::new(0, 0, 0),
                data: 0,
                global: false,
            });
        }
        true
    }

    pub(super) fn build_end_platform(&mut self) {
        for z in -2..=2 {
            for x in -2..=2 {
                for y in -1..=2 {
                    let at = BlockPos::new(END_ARRIVAL.x + x, END_ARRIVAL.y + y, END_ARRIVAL.z + z);
                    let state = if y == -1 { block::OBSIDIAN } else { block::AIR };
                    let old = self.world.block(at);
                    if old == state {
                        continue;
                    }
                    self.demolish(at);
                    let mut level = blocks!(self);
                    level.set_block(at, state, flags::DEFAULT);
                    let effects = level.effects;
                    self.apply_effects(effects);
                }
            }
        }
    }
}

pub(super) fn touches_end_portal(pos: BlockPos, body: &Aabb) -> bool {
    let [x, y, z] = [pos.x, pos.y, pos.z].map(f64::from);
    body.max[0] > x
        && body.min[0] < x + 1.0
        && body.max[1] > y + 6.0 / 16.0
        && body.min[1] < y + 12.0 / 16.0
        && body.max[2] > z
        && body.min[2] < z + 1.0
}

fn bottom_centre(pos: BlockPos) -> [f64; 3] {
    [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    ]
}

#[cfg(test)]
mod tests {

    use glowberry_anvil::player::RespawnPoint;
    use glowberry_anvil::{ChunkData, Compression, PlayerData, RegionStorage};
    use glowberry_data::ItemId;
    use glowberry_protocol::item::ItemStack;
    use uuid::Uuid;

    use super::*;
    use crate::{
        block_entity::{BlockEntityData, StorageBlockEntity, StorageKind},
        game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    };

    const PORTAL: BlockPos = BlockPos::new(0, 64, 0);
    const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

    fn portal_game() -> (TestWorld, Game) {
        let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-end-{}", Uuid::new_v4())));
        let game = open_game(&dir.0);
        (dir, game)
    }

    #[test]
    fn returning_to_the_end_keeps_the_rider_and_camera_on_the_cart() {
        let (_dir, mut game) = portal_game();
        game.enter(Dimension::End);
        load(&mut game, ORIGIN);
        let pos = [4.5, 120.5, 8.5];
        let _rider = join_probe(&mut game, pos);
        game.change_dimension(0, Dimension::End, pos, [0.; 2], false);
        let _viewer = join_probe(&mut game, pos);
        game.change_dimension(0, Dimension::End, pos, [0.; 2], false);
        let mut spawn = game.world.spawn();
        spawn.pos = [8, 120, 8];
        game.world.set_spawn(spawn);
        game.world.set_block(BlockPos::new(8, 119, 8), block::STONE);
        game.world
            .set_block(BlockPos::new(4, 120, 8), block::END_PORTAL);
        let cart = game
            .summon("minecraft:minecart", pos, Default::default())
            .unwrap();
        let id = game.entities.identity(cart).0;
        game.board_player(0, id);
        game.set_game_mode(1, play::GameMode::Spectator);
        assert!(game.attach_camera(1, id));
        assert!(game.tick_moving_portal(cart, pos));
        game.run_crossings();
        game.run_crossings();
        game.follow_camera(1);
        assert_eq!(game.players[0].controls.vehicle, id);
        assert_eq!(game.players[0].position[0], 8.5);
        assert_eq!(game.players[1].camera, Some(id));
        assert_eq!(game.players[1].position, [8.5, 120., 8.5]);
        game.shutdown();
    }

    #[test]
    fn an_item_can_leave_an_end_portal_with_world_spawn_in_the_end() {
        use glowberry_nbt::{Compound, Tag};

        let (_dir, mut game) = portal_game();
        game.enter(Dimension::End);
        load(&mut game, ORIGIN);
        let mut spawn = game.world.spawn();
        spawn.pos = [8, 140, 8];
        game.world.set_spawn(spawn);
        game.world.set_block(BlockPos::new(8, 135, 8), block::STONE);
        let portal = BlockPos::new(4, 120, 8);
        game.world.set_block(portal, block::END_PORTAL);
        let data = Compound::new().with(
            "Item",
            Tag::compound(
                Compound::new()
                    .with("id", "minecraft:stone")
                    .with("count", 1_i32),
            ),
        );
        let slot = game
            .summon("minecraft:item", [4.5, 120.5, 8.5], data)
            .unwrap();
        let (id, uuid, pos) = game.entities.identity(slot);
        assert!(game.tick_moving_portal(slot, pos));
        game.run_crossings();
        game.run_crossings();
        assert_eq!(
            game.entities.identity(game.entities.by_id(id).unwrap()),
            (id, uuid, [8.5, 136., 8.5])
        );
        game.shutdown();
    }

    #[test]
    fn pig_enters_the_end_and_returns_to_world_spawn() {
        let (_dir, mut game) = portal_game();
        load(&mut game, ORIGIN);
        let [x, _, z] = game.world.spawn().pos;
        for cx in (x - 1) >> 4..=(x + 1) >> 4 {
            for cz in (z - 1) >> 4..=(z + 1) >> 4 {
                load(&mut game, ChunkPos { x: cx, z: cz });
            }
        }
        game.world.set_block(BlockPos::new(x, -45, z), block::STONE);
        game.world
            .set_block(BlockPos::new(x, -40, z), block::OAK_LEAVES);
        game.enter(Dimension::End);
        for z in [-1, 0] {
            game.world.add_test_chunk(ChunkPos { x: 6, z }, 0);
        }
        game.enter(Dimension::Overworld);
        game.world.set_block(PORTAL, block::END_PORTAL);
        let slot = game
            .summon("minecraft:pig", [0.5, 64.4, 0.5], Default::default())
            .unwrap();
        let id = game.entities.identity(slot).0;
        for (entry, to) in [
            (PORTAL, Dimension::End),
            (BlockPos::new(100, 50, 0), Dimension::Overworld),
        ] {
            game.world.set_block(entry, block::END_PORTAL);
            let slot = game.entities.by_id(id).unwrap();
            let pig = game.entities.mob_mut(slot);
            pig.set_portal_cooldown(0);
            pig.yaw = 12.;
            pig.pitch = 5.;
            pig.vel = [0.03, 0.01, 0.02];
            let pos = pig.pos;
            game.tick_moving_portal(slot, pos);
            game.run_crossings();
            game.run_crossings();
            assert_eq!(game.dimension(), to);
            let pig = game.entities.mob(game.entities.by_id(id).unwrap());
            assert_eq!((pig.pitch, pig.portal_cooldown()), (5., 300));
            if to == Dimension::End {
                assert_eq!(pig.pos, [100.5, 50., 0.5]);
                assert_eq!(pig.yaw, 90.);
                assert!(
                    (pig.vel[0] + 0.0133241).abs() < 1e-6 && (pig.vel[2] - 0.0335033).abs() < 1e-6
                );
            } else {
                let mut surface = -44.;
                if let Ok(path) = std::env::var("GLOWBERRY_PORTAL_REVIEW") {
                    let trace = std::fs::read_to_string(path).unwrap();
                    let row = trace
                        .lines()
                        .find(|l| l.starts_with("covered 2 B entity.minecraft.pig "))
                        .unwrap();
                    surface = row
                        .split_whitespace()
                        .nth(5)
                        .unwrap()
                        .trim_end_matches(',')
                        .parse()
                        .unwrap();
                }
                assert_eq!(pig.pos, [f64::from(x) + 0.5, surface, f64::from(z) + 0.5]);
                assert_eq!(pig.yaw, 12.);
                assert_eq!(pig.vel, [0.03, 0.01, 0.02]);
            }
        }
        game.shutdown();
    }

    fn join_at_portal(game: &mut Game) {
        load(game, ORIGIN);
        game.world.set_block(PORTAL, block::END_PORTAL);
        let dimension = game.dimension();
        let position = [0.5, 64.4, 0.5];
        join_probe(game, position);
        if dimension != Dimension::Overworld {
            game.change_dimension(0, dimension, position, [0.0; 2], false);
        }
        game.players[0].awaiting_teleport = None;
    }

    #[test]
    fn credits_hide_the_player_until_return() {
        let (_dir, mut game) = portal_game();
        game.enter(Dimension::End);
        load(&mut game, ORIGIN);
        let pos = [0.5, 64.4, 0.5];
        let _a = join_probe(&mut game, pos);
        game.change_dimension(0, Dimension::End, pos, [0.; 2], false);
        let _b = join_probe(&mut game, pos);
        game.change_dimension(0, Dimension::End, pos, [0.; 2], false);
        for player in &mut game.players {
            player.chunks.sent.insert(ORIGIN);
        }
        game.sync_peers();
        assert!(game.players.iter().all(|p| p.peers.len() == 1));
        game.enter_end_portal(0);
        game.sync_peers();
        assert!(game.players[0].credits_pending);
        assert!(game.players.iter().all(|p| p.peers.is_empty()));
        game.shutdown();
    }

    #[test]
    fn the_end_opens_on_demand() {
        let (_dir, mut game) = portal_game();
        join_at_portal(&mut game);
        assert!(!game.is_open(Dimension::End));
        game.tick_portal(0);
        game.run_travels();
        assert!(game.is_open(Dimension::End));
        game.shutdown();
    }

    #[test]
    fn spawnpoint_can_target_a_player_in_another_dimension() {
        let (_dir, mut game) = portal_game();
        game.enter(Dimension::Nether);
        game.world.add_test_chunk(ORIGIN, 0);
        game.enter(Dimension::Overworld);
        let _packets = crate::game::tests::join_reader(&mut game, 1, "Bob");
        game.acknowledge_spawn(0);
        crate::game::commands::console(
            &mut game,
            "execute in the_nether run spawnpoint Bob 8 160 8 50 10",
        );
        game.kill(0);
        game.respawn(0);
        game.run_travels();
        assert_eq!(game.dimension(), Dimension::Nether);
        let player = &game.players[0];
        assert_eq!(player.position, [8.5, 160.1, 8.5]);
        assert_eq!([player.yaw, player.pitch], [50., 10.]);

        let saved = |game: &Game| {
            let bob = game.all_players().next().unwrap();
            bob.data.as_ref().unwrap().respawn().unwrap()
        };
        for y in [400, -5] {
            crate::game::commands::console(
                &mut game,
                &format!("execute in the_nether run spawnpoint Bob 8 {y} 8"),
            );
            let point = saved(&game);
            assert_eq!(point.pos, [8, y, 8]);
            assert_eq!(point.dimension, "minecraft:the_nether");
        }
        crate::game::commands::console(
            &mut game,
            "execute as Bob in overworld positioned 33 -60 33 run spawnpoint",
        );
        let point = saved(&game);
        assert_eq!(point.pos, [33, -60, 33]);
        assert_eq!(point.dimension, "minecraft:overworld");
        game.shutdown();
    }

    #[test]
    fn missing_saved_spawn_is_forgotten_only_when_returning_from_credits() {
        for seen in [false, true] {
            let (_dir, mut game) = portal_game();
            load(&mut game, ORIGIN);
            let mut spawn = game.world.spawn();
            spawn.pos = [0, 65, 0];
            game.world.set_block(BlockPos::new(0, 64, 0), block::STONE);
            game.world.set_spawn(spawn);
            game.world.set_game_rule(
                glowberry_anvil::gamerules::find_rule("minecraft:respawn_radius").unwrap(),
                glowberry_anvil::RuleValue::Int(0),
            );
            game.spawn = [0.5, 65.0, 0.5];
            game.enter(Dimension::End);
            join_at_portal(&mut game);
            let point = RespawnPoint {
                dimension: Dimension::Overworld.id().into(),
                pos: [8, 65, 8],
                yaw: 0.0,
                pitch: 0.0,
                forced: false,
            };
            let player = &mut game.players[0];
            player.seen_credits = seen;
            player.data.as_mut().unwrap().set_respawn(Some(&point));
            if !seen {
                player.portal_cooldown = COOLDOWN;
                game.tick_portal(0);
                assert!(game.players[0].credits_pending);
                assert!(game.travels.is_empty());
                game.finish_end_credits(0);
                game.finish_end_credits(0);
                assert_eq!(game.travels.len(), 1);
            } else {
                game.tick_portal(0);
                assert!(!game.players[0].credits_pending);
            }
            game.run_travels();
            assert_eq!(game.dimension(), Dimension::Overworld);
            let player = &game.players[0];
            assert!(!player.credits_pending);
            assert_eq!(player.position, game.spawn);
            assert_eq!(player.data.as_ref().unwrap().respawn().is_some(), seen);
            game.shutdown();
        }
    }

    #[test]
    fn arrival_rebuilds_the_platform_and_drops_replaced_blocks_and_contents() {
        let (dir, mut game) = portal_game();
        crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
        game.enter(Dimension::End);
        for z in [-1, 0] {
            load(&mut game, ChunkPos { x: 6, z });
        }
        let packed = BlockPos::new(102, 49, 0);
        let mut box_data = StorageBlockEntity::new(StorageKind::ShulkerBox);
        box_data.items[2] = ItemStack::new(ItemId::from_name("minecraft:apple").unwrap(), 3, None);
        game.world.set_block(packed, block::BLUE_SHULKER_BOX);
        game.world
            .set_block_entity(packed, BlockEntityData::Storage(box_data));
        let chest = BlockPos::new(101, 49, 0);
        let diamond = ItemId::from_name("minecraft:diamond").unwrap();
        let mut storage = StorageBlockEntity::new(StorageKind::Chest);
        storage.items[0] = ItemStack::new(diamond, 3, None);
        game.world.set_block(chest, block::CHEST);
        game.world
            .set_block_entity(chest, BlockEntityData::Storage(storage));
        game.world.set_block(BlockPos::new(100, 48, 0), block::DIRT);
        game.world.set_block(BlockPos::new(100, 51, 0), block::DIRT);
        let outside = BlockPos::new(100, 52, 0);
        game.world.set_block(outside, block::DIRT);
        game.enter(Dimension::Overworld);
        join_at_portal(&mut game);
        let movement = [0.1, -0.2, 0.3];
        game.players[0].known_movement = movement;
        let uuid = game.players[0].uuid.as_u128();
        game.tick_portal(0);
        game.save();
        game.run_travels();

        assert_eq!(game.dimension(), Dimension::End);
        assert_eq!(game.players[0].known_movement, movement);
        assert_eq!(game.players[0].position, [100.5, 49.0, 0.5]);
        for z in -2..=2 {
            for x in 98..=102 {
                assert_eq!(game.world.block(BlockPos::new(x, 48, z)), block::OBSIDIAN);
                for y in 49..=51 {
                    assert_eq!(game.world.block(BlockPos::new(x, y, z)), block::AIR);
                }
            }
        }
        assert_eq!(game.world.block(outside), block::DIRT);
        assert!(game.world.block_entity(chest).is_none());
        let packed = game
            .entities
            .all_slots()
            .map(|slot| &game.entities.item(slot).stack)
            .find(|stack| stack.item().name() == "minecraft:blue_shulker_box")
            .unwrap();
        let nbt = packed.to_nbt(|_| panic!()).unwrap();
        let contents = nbt
            .compound("components")
            .unwrap()
            .list("minecraft:container")
            .unwrap();
        let entry = contents[0].as_compound().unwrap();
        assert_eq!(entry.int("slot"), Some(2));
        let apples = entry.compound("item").unwrap();
        assert_eq!(apples.str("id"), Some("minecraft:apple"));
        assert_eq!(apples.int("count"), Some(3));
        let mut drops: Vec<_> = (0..game.entities.len())
            .map(|index| game.entities.at(index))
            .map(|slot| game.entities.item(slot))
            .map(|item| (item.stack.item().name(), item.stack.count()))
            .collect();
        drops.sort_unstable();
        assert_eq!(
            drops,
            [
                ("minecraft:blue_shulker_box", 1),
                ("minecraft:chest", 1),
                ("minecraft:diamond", 3),
                ("minecraft:dirt", 1),
                ("minecraft:dirt", 1),
            ]
        );

        game.build_end_platform();
        assert_eq!(game.entities.len(), drops.len());

        // The save predates the trip. Rebuilding the platform must leave the
        // old chest on disk, and the player's file must still say overworld.
        game.world.flush_save().recv().unwrap();
        let regions = Dimension::End.folder(&dir.0).join("region");
        let mut regions = RegionStorage::new(regions, Compression::default(), 1);
        let saved = ChunkData::from_bytes(&regions.read(6, 0).unwrap().unwrap()).unwrap();
        let entities = saved.extra.compound_list("block_entities").unwrap();
        assert!(entities.into_iter().any(|entity| {
            entity.str("id") == Some("minecraft:chest") && entity.int("x") == Some(chest.x)
        }));
        game.enter(Dimension::Overworld);
        game.world.flush_save().recv().unwrap();
        let saved = PlayerData::read(&dir.0, uuid).unwrap().unwrap();
        assert_eq!(saved.dimension(), Some(Dimension::Overworld.id()));

        game.save_and_flush();
        let saved = PlayerData::read(&dir.0, uuid).unwrap().unwrap();
        assert_eq!(saved.dimension(), Some(Dimension::End.id()));
        game.shutdown();
    }

    #[test]
    fn portal_touch_is_strictly_inside_the_six_to_twelve_pixel_shape() {
        let pos = BlockPos::new(-2, 10, 3);
        let inside = Aabb {
            min: [-1.9, 10.5, 3.1],
            max: [-1.1, 11.5, 3.9],
        };
        assert!(touches_end_portal(pos, &inside));
        for body in [
            Aabb {
                max: [-1.1, 10.375, 3.9],
                min: [-1.9, 10.0, 3.1],
            },
            Aabb {
                min: [-1.9, 10.75, 3.1],
                ..inside
            },
            Aabb {
                max: [-2.0, 11.5, 3.9],
                min: [-2.5, 10.5, 3.1],
            },
            Aabb {
                min: [-1.9, 10.5, 4.0],
                max: [-1.1, 11.5, 4.5],
            },
        ] {
            assert!(!touches_end_portal(pos, &body));
        }
    }
}
