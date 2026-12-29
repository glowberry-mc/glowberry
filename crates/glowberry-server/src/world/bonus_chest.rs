//! The chest of supplies `--bonusChest` asks for beside a new world's spawn.

use glowberry_anvil::LevelData;
use glowberry_data::block;
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::BlockPos;

use super::{World, chunk::ChunkPos};
use crate::block_entity::BlockEntityData;

const TABLE: &str = "minecraft:chests/spawn_bonus_chest";
const MOTION_BLOCKING_NO_LEAVES: usize = 3;
/// The key in `level.dat` for the x and z of the chunk the chest goes in.
/// Vanilla passes over it.
const CHUNK: &str = "glowberry:bonus_chest";

/// Notes that the chunk of a new world's spawn gets the chest. The note stays
/// for good, wherever the spawn goes: a chunk is only new once, and if the
/// server is killed before saving it, it is made again and needs its chest.
pub(super) fn plan(level: &mut LevelData, spawn: super::Spawn) {
    let [x, y, z] = spawn.pos;
    let chunk = ChunkPos::of_block(BlockPos::new(x, y, z));
    let at = glowberry_nbt::Tag::int_array(vec![chunk.x, chunk.z]);
    level.data.insert(CHUNK, at);
}

/// The chunk that gets the chest, if the world was made with one.
pub(super) fn planned(level: &LevelData) -> Option<ChunkPos> {
    match *level.data.get(CHUNK)?.as_int_array()? {
        [x, z] => Some(ChunkPos { x, z }),
        _ => None,
    }
}

impl World {
    /// Puts the chest on dry ground somewhere in the chunk, with a torch on
    /// each side that can hold one. Vanilla can also pick the chunk's edge.
    /// This keeps a block clear of it, because the next chunk may not have
    /// loaded to take the torch.
    pub(super) fn place_bonus_chest(&mut self, at: ChunkPos) {
        let random = crate::host::entropy().unwrap_or_default();
        let columns = 14 * 14;
        let first = random % columns;
        let spot = (0..columns).find_map(|i| {
            let column = (first + i) % columns;
            let [x, z] = [column / 14 + 1, column % 14 + 1].map(|n| n as usize);
            let y = self.chunks[&at].height(MOTION_BLOCKING_NO_LEAVES, x, z);
            let pos = BlockPos::new(at.x * 16 + x as i32, y, at.z * 16 + z as i32);
            self.has_room_on_ground(pos).then_some(pos)
        });
        let Some(pos) = spot else {
            return;
        };
        self.set_block_with_drops(pos, block::CHEST, false, |_| {});
        let nbt = Compound::new()
            .with("id", "minecraft:chest")
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("keepPacked", false)
            .with("LootTable", TABLE)
            .with("LootTableSeed", random as i64);
        self.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
        for [x, z] in [[0, -1], [1, 0], [0, 1], [-1, 0]] {
            let side = BlockPos::new(pos.x + x, pos.y, pos.z + z);
            if self.has_room_on_ground(side) {
                self.set_block_with_drops(side, block::TORCH, false, |_| {});
            }
        }
    }

    fn has_room_on_ground(&self, pos: BlockPos) -> bool {
        if pos.y > self.max_y() {
            return false;
        }
        let state = self.block(pos).data();
        let ground = self.block(BlockPos::new(pos.x, pos.y - 1, pos.z));
        state.is_replaceable() && state.fluid.is_empty() && super::spawn::has_whole_top(ground)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::path::Path;

    use super::{super::Spawn, *};
    use crate::{
        config::{Config, LevelType},
        world::wait::Wait,
    };

    const FAR: ChunkPos = ChunkPos { x: 40, z: 40 };

    /// A plain flat world with nothing to decorate it.
    fn config(dir: &Path) -> Config {
        Config {
            world: dir.to_owned(),
            level_type: LevelType::Flat,
            generate_structures: false,
            bonus_chest: true,
            inline_io: true,
            ..Config::default()
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let name = format!("glowberry-bonus-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn chests(world: &mut World, at: ChunkPos) -> usize {
        let what = format!("{at:?}");
        let mut wait = Wait::new(&what);
        while world.chunk(at).is_none() {
            wait.on_world(world);
            world.tick();
        }
        let mut count = 0;
        let chunk = world.loaded(at).unwrap();
        chunk.block_positions(at, block::CHEST.block(), |pos| {
            // All four torches must fit before neighbouring chunks load.
            assert!(
                [pos.x, pos.z]
                    .into_iter()
                    .all(|n| (1..=14).contains(&(n & 15)))
            );
            count += 1;
        });
        count
    }

    fn move_spawn(world: &mut World) {
        let pos = [FAR.x * 16 + 8, -60, FAR.z * 16 + 8];
        world.set_spawn(Spawn {
            pos,
            ..world.spawn()
        });
    }

    fn first_chunk(world: &World) -> ChunkPos {
        let [x, y, z] = world.spawn().pos;
        ChunkPos::of_block(BlockPos::new(x, y, z))
    }

    #[test]
    fn no_chest_above_the_height_limit() {
        let dir = scratch("ceiling");
        let mut config = config(&dir);
        config.generator_settings =
            r#"{"layers":[{"block":"minecraft:stone","height":384}]}"#.into();
        let mut world = World::open(&config).unwrap();
        let first = first_chunk(&world);
        assert_eq!(world.spawn().pos[1], 320);
        assert_eq!(chests(&mut world, first), 0);
        assert!(world.loaded(first).unwrap().block_entities().is_empty());
        world.shutdown();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shutdown_before_installing_spawn_leaves_it_for_the_next_start() {
        let dir = scratch("unclaimed");
        let mut world = World::open(&config(&dir)).unwrap();
        let first = first_chunk(&world);
        assert!(world.chunk(first).is_none());
        // Complete the read and generation without taking the reply on a tick.
        world.io.drive();
        assert_eq!(world.waiting_chunks(), 1);
        world.shutdown();

        let mut world = World::open(&config(&dir)).unwrap();
        assert_eq!(chests(&mut world, first), 1);
        world.shutdown();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_chest_stays_at_the_first_spawn() {
        let dir = scratch("moved");
        let mut world = World::open(&config(&dir)).unwrap();
        let first = first_chunk(&world);
        assert_eq!(chests(&mut world, first), 1);
        move_spawn(&mut world);
        world.shutdown();

        let mut world = World::open(&config(&dir)).unwrap();
        assert_eq!(first_chunk(&world), FAR);
        assert_eq!(chests(&mut world, FAR), 0);
        assert_eq!(chests(&mut world, first), 1);
        world.shutdown();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The spawn moves and the server restarts before the first spawn has
    /// been made, then again after a kill that loses it unsaved.
    #[test]
    fn the_first_spawn_gets_its_chest_however_late() {
        let dir = scratch("late");
        let mut world = World::open(&config(&dir)).unwrap();
        let first = first_chunk(&world);
        move_spawn(&mut world);
        world.shutdown();

        for killed in [true, false] {
            let mut world = World::open(&config(&dir)).unwrap();
            assert_eq!(chests(&mut world, FAR), 0);
            assert_eq!(chests(&mut world, first), 1);
            if killed {
                let World { io, time, .. } = world;
                io.finish(time);
            } else {
                world.shutdown();
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
