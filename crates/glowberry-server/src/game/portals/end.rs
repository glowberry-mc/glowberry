//! The End platform and the shared return to a saved point after credits or death.

use glowberry_data::{Aabb, block};
use glowberry_protocol::packets::{
    block::{BlockPos, LevelEvent},
    play,
};

use super::{Arrival, COOLDOWN, SpawnTarget, Travel, load_exit};
use crate::{
    block::{BlockWorld, flags},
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
        if !self.shared.config.experimental_end {
            return;
        }
        if self.dimension() == Dimension::End {
            if !self.players[index].seen_credits {
                self.close_open_container(index, false);
                self.cancel_bow(index);
                let player = &mut self.players[index];
                player.seen_credits = true;
                player.credits_pending = true;
                player.moved = false;
                if let Some(data) = &mut player.data {
                    data.set_seen_credits();
                }
                player.send(&play::GameEvent {
                    kind: play::GameEventKind::WinGame,
                    param: 0.0,
                });
                let gone = glowberry_protocol::encode(&play::RemoveEntities(&[player.entity_id]));
                for other in &self.players {
                    if other.conn != self.players[index].conn {
                        other.send_bytes(gone.clone());
                    }
                }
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
            .unwrap_or(Dimension::Overworld);
        let [x, y, z] = point
            .as_ref()
            .map_or(self.world.spawn().pos, |point| point.pos);
        let chunk = ChunkPos::of_block(BlockPos::new(x, y, z));
        let target = match point {
            Some(point) => SpawnTarget::Saved(point),
            None => SpawnTarget::World(Search::new(&self.world, &mut self.rng)),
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
                && (travel.to != Dimension::End || self.shared.config.experimental_end)
                && point.pos.into_iter().all(|n| n.unsigned_abs() < 30_000_000)
            {
                self.enter(travel.to);
                let [x, y, z] = point.pos;
                let at = BlockPos::new(x, y, z);
                if !load_exit(&mut self.world, &mut travel.held, at, 2) {
                    return None;
                }
                if let Some(spawn) = respawn_at(&self.world, travel.to, at, point) {
                    if *death && !point.forced && travel.to == Dimension::Nether {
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
            travel.to = Dimension::Overworld;
            *target = SpawnTarget::World(Search::new(&self.world, &mut self.rng));
        }
        let SpawnTarget::World(search) = target else {
            unreachable!()
        };
        self.enter(Dimension::Overworld);
        let spawn = self.world.spawn();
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
            let player = &self.players[index];
            let remove = glowberry_protocol::encode(&play::RemoveEntities(&[player.entity_id]));
            for other in self
                .players
                .iter()
                .filter(|other| other.conn != player.conn)
            {
                other.send_bytes(remove.clone());
            }
            self.teleport_player(index, position, rotation, [false; 5]);
            self.pair_with_others(&self.players[index]);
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

    /// The fountain belongs to the fight, outside biome decoration. Until
    /// the dragon is implemented the first player gets the active exit.
    pub(in crate::game) fn prepare_end_exit(&mut self) {
        if !self.world.load_end_exit() {
            return;
        }
        let active = self.world.has_end_exit() || self.build_end_exit();
        self.world.finish_end_exit(active);
        self.views_changed = true;
    }

    fn build_end_exit(&mut self) -> bool {
        let origin = ChunkPos { x: 0, z: 0 };
        // A torch above the ground does not raise the fountain.
        let y = self.world.loaded(origin).unwrap().height(3, 0, 0) - 1;
        // Preserve old void chunks, player builds and existing fountains,
        // including inactive ones in imported worlds.
        if y <= 0
            || ![-1, 0].into_iter().all(|x| {
                [-1, 0]
                    .into_iter()
                    .all(|z| self.world.block(BlockPos::new(x, y - 2, z)) == block::END_STONE)
            })
        {
            return false;
        }
        let mut natural = true;
        glowberry_features::end::podium([0, y, 0], true, |[x, y, z], _| {
            let state = self.world.block(BlockPos::new(x, y, z));
            natural &= state == block::END_STONE
                || state.data().is_air()
                || (x == 0 && z == 0 && state == block::TORCH);
        });
        if !natural {
            return false;
        }
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        glowberry_features::end::podium([0, y, 0], true, |[x, y, z], state| {
            level.set_block(BlockPos::new(x, y, z), state, flags::DEFAULT);
        });
        let effects = level.effects;
        self.apply_effects(effects);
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
                    let container = self.world.remove_block_entity(at);
                    let mut level =
                        BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                    level.break_unsupported(at);
                    let effects = level.effects;
                    self.apply_effects(effects);
                    if let Some(container) = container {
                        self.drop_removed_block_entity(at, old, container);
                    }
                    let mut level =
                        BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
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
    use std::sync::Arc;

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

    fn portal_game(experimental_end: bool) -> (TestWorld, Game) {
        let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-end-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        Arc::get_mut(&mut game.shared)
            .unwrap()
            .config
            .experimental_end = experimental_end;
        (dir, game)
    }

    #[test]
    fn pig_enters_the_end_and_returns_to_world_spawn() {
        let (_dir, mut game) = portal_game(true);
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
    fn first_visit_holds_the_exit_across_unloads_and_never_rebuilds_it() {
        let (dir, mut game) = portal_game(true);
        let player = bottom_centre(END_ARRIVAL);
        let _packets = join_probe(&mut game, player);
        game.change_dimension(0, Dimension::End, player, [0.0; 2], false);
        game.players[0].view.radius = 3;
        game.players[0].chunks.pending.clear();
        load(&mut game, ORIGIN);
        game.prepare_end_exit();
        game.ticks = 20;
        game.finish_dimension_tick();
        assert!(game.world.loaded(ORIGIN).is_some());
        for pos in crate::world::EXIT_CHUNKS {
            load(&mut game, pos);
        }
        let y = 61;
        game.world
            .set_block(BlockPos::new(0, y + 1, 0), block::TORCH);
        game.prepare_end_exit();
        for x in [-1, 1] {
            for z in [-1, 1] {
                let pos = BlockPos::new(x, y, z);
                assert_eq!(game.world.block(pos), block::END_PORTAL);
                assert!(game.world.block_entity(pos).is_some());
            }
            assert_eq!(
                game.world.block(BlockPos::new(x, y + 2, 0)).block(),
                block::WALL_TORCH.block()
            );
        }
        // Restore a plausible island surface so that only the saved fight
        // state can distinguish this from a fresh End after a restart.
        glowberry_features::end::podium([0, y, 0], true, |[x, h, z], _| {
            let state = if h <= y { block::END_STONE } else { block::AIR };
            game.world.set_block(BlockPos::new(x, h, z), state);
        });
        game.save_and_flush();
        let path = Dimension::End
            .folder(&dir.0)
            .join("data/minecraft/ender_dragon_fight.dat");
        let (data, version) = glowberry_anvil::world_state::read_saved_data(&path)
            .unwrap()
            .unwrap();
        assert_eq!(version, glowberry_data::WORLD_VERSION);
        assert_eq!(data.bool("needs_state_scanning"), Some(false));
        assert_eq!(data.bool("dragon_killed"), Some(true));
        assert_eq!(data.bool("previously_killed"), Some(true));
        assert_eq!(data.list("gateways").unwrap().len(), 20);
        game.ticks = 40;
        game.finish_dimension_tick();
        assert!(game.world.loaded(ORIGIN).is_none());
        game.shutdown();

        let mut game = open_game(&dir.0);
        game.enter(Dimension::End);
        for pos in crate::world::EXIT_CHUNKS {
            load(&mut game, pos);
        }
        game.prepare_end_exit();
        assert_eq!(game.world.block(BlockPos::new(1, y, 0)), block::END_STONE);
        game.shutdown();
    }

    #[test]
    fn the_exit_does_not_rebuild_a_saved_void_chunk() {
        let (dir, mut game) = portal_game(true);
        game.enter(Dimension::End);
        // A build in one of the old generator's void chunks, with no
        // neighbours on disk. The other three will have natural terrain.
        let corner = ChunkPos { x: -1, z: -1 };
        let marker = BlockPos::new(-8, 40, -8);
        let biome = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
            .unwrap()
            .id_of("minecraft:the_end")
            .unwrap();
        game.world.add_test_chunk(corner, biome as u16);
        game.world.set_block(marker, block::GLASS);
        game.save_and_flush();
        game.shutdown();

        let mut game = open_game(&dir.0);
        game.enter(Dimension::End);
        for x in -1..=0 {
            for z in -1..=0 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        game.prepare_end_exit();
        assert_eq!(game.world.block(marker), block::GLASS);
        assert_eq!(game.world.block(BlockPos::new(-1, 61, -1)), block::AIR);
        assert_eq!(game.world.block(BlockPos::new(0, 61, 0)), block::END_STONE);
        game.shutdown();
    }

    #[test]
    fn standing_in_a_portal_does_not_open_the_end_by_default() {
        let (_dir, mut game) = portal_game(false);
        join_at_portal(&mut game);
        game.tick_portal(0);
        game.run_travels();
        assert!(!game.is_open(Dimension::End));
        assert!(game.travels.is_empty());
        game.world.shutdown();
    }

    #[test]
    fn missing_saved_spawn_is_forgotten_only_when_returning_from_credits() {
        for seen in [false, true] {
            let (_dir, mut game) = portal_game(true);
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
        let (dir, mut game) = portal_game(true);
        game.enter(Dimension::End);
        for z in [-1, 0] {
            load(&mut game, ChunkPos { x: 6, z });
        }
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
        let mut drops: Vec<_> = (0..game.entities.len())
            .map(|index| game.entities.at(index))
            .map(|slot| game.entities.item(slot))
            .map(|item| (item.stack.item().name(), item.stack.count()))
            .collect();
        drops.sort_unstable();
        assert_eq!(
            drops,
            [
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
