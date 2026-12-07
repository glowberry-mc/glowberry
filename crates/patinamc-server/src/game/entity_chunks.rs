//! Entity chunk residency and snapshots on the game thread. Live entities
//! stay in their simulation pools. Only chunks with saved state need an entry.

use std::{collections::HashMap, sync::Arc};

use patinamc_nbt::Compound;

use super::{Game, Player};
use crate::{
    entity::saved::StoredEntity,
    world::{World, chunk::ChunkPos, entity_storage::EntityWrite},
};

#[derive(Default)]
pub(super) struct EntityChunkState {
    raw: Vec<(i32, Arc<[u8]>)>,
    extra: Option<Arc<Compound>>,
    /// A previous save may still contain live entities that have since left.
    saved_live: bool,
    failed: bool,
}

impl Game {
    pub(super) fn install_entities(&mut self) {
        for (pos, result) in self.world.entity_reads() {
            let mut state = EntityChunkState::default();
            match result {
                Err(()) => state.failed = true,
                Ok(read) => {
                    state.extra = read.extra;
                    for entry in read.entries {
                        let id = self.next_entity_id;
                        self.next_entity_id += 1;
                        match entry {
                            StoredEntity::Item(mut item) => {
                                item.id = id;
                                self.entities.add_item(item);
                                state.saved_live = true;
                            }
                            StoredEntity::Orb(mut orb) => {
                                orb.id = id;
                                self.orbs.push(orb);
                                state.saved_live = true;
                            }
                            StoredEntity::Raw(bytes) => state.raw.push((id, bytes)),
                        }
                    }
                }
            }
            self.entity_chunks.insert(pos, state);
        }
    }

    pub(super) fn save_entities(&mut self) {
        self.persist_entities(false, |world, _, pos| world.has_entity_chunk(pos));
    }

    pub(super) fn unload_entities(&mut self) {
        // An in-flight load may already have read this position. Wait for
        // it before saving anything that has crossed over into that chunk.
        self.persist_entities(true, |world, players, pos| {
            !world.is_loading(pos)
                && (!world.has_entity_chunk(pos) || !players.iter().any(|p| p.view.contains(pos)))
        });
    }

    pub(super) fn shutdown_entities(&mut self) {
        self.persist_entities(true, |_, _, _| true);
    }

    fn persist_entities(
        &mut self,
        unload: bool,
        selected: impl Fn(&World, &[Player], ChunkPos) -> bool,
    ) {
        let world = &self.world;
        let selected = |pos| selected(world, &self.players, pos);
        let mut chunks = HashMap::<_, Vec<_>>::new();
        let mut add = |id, [x, _, z]: [f64; 3], entry| {
            chunks
                .entry(ChunkPos::containing(x, z))
                .or_default()
                .push((id, entry));
        };
        let mut gone = self.entities.remove_where(|item| {
            if !selected(ChunkPos::containing(item.pos[0], item.pos[2])) {
                return false;
            }
            if !item.removed {
                add(item.id, item.pos, StoredEntity::Item(item.clone()));
            }
            unload
        });
        self.orbs.retain(|orb| {
            if !selected(ChunkPos::containing(orb.pos[0], orb.pos[2])) {
                return true;
            }
            if orb.count > 0 {
                add(orb.id, orb.pos, StoredEntity::Orb(orb.clone()));
            }
            if unload {
                gone.push(orb.id);
            }
            !unload
        });

        for (&pos, state) in &self.entity_chunks {
            if state.saved_live && selected(pos) {
                chunks.entry(pos).or_default();
            }
        }
        for (pos, mut entries) in chunks {
            if self
                .entity_chunks
                .get(&pos)
                .is_some_and(|state| state.failed)
            {
                tracing::error!(
                    x = pos.x,
                    z = pos.z,
                    entities = entries.len(),
                    "cannot save live entities to an unreadable entity chunk"
                );
                continue;
            }
            let append = !self.world.has_entity_chunk(pos);
            let extra = if append {
                None
            } else {
                let state = self.entity_chunks.entry(pos).or_default();
                state.saved_live = !entries.is_empty();
                entries.extend(
                    state
                        .raw
                        .iter()
                        .map(|(id, bytes)| (*id, StoredEntity::Raw(bytes.clone()))),
                );
                state.extra.clone()
            };
            self.world.save_entities(
                pos,
                EntityWrite {
                    entries,
                    extra,
                    append,
                },
            );
        }
        self.entity_chunks.retain(|&pos, state| {
            if unload {
                !selected(pos)
            } else {
                state.saved_live || state.failed || !state.raw.is_empty() || state.extra.is_some()
            }
        });
        self.untrack_entities(&gone);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::RwLock,
        time::{Duration, Instant},
    };

    use patinamc_anvil::{Compression, EntityChunk, RegionStorage, entities::overworld_folder};
    use patinamc_data::{ItemId, WORLD_VERSION};
    use patinamc_nbt::Tag;
    use patinamc_protocol::item::ItemStack;
    use uuid::Uuid;

    use super::*;
    use crate::{
        Shared,
        admin::AdminLists,
        config::{Config, LevelType},
        entity::item::NEVER_PICK_UP,
    };

    const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };
    const EAST: ChunkPos = ChunkPos { x: 1, z: 0 };

    struct TestWorld(PathBuf);

    impl Drop for TestWorld {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn open_game(dir: &Path) -> Game {
        let config = Config {
            world: dir.to_owned(),
            level_type: LevelType::Flat,
            seed: Some(42),
            online_mode: false,
            ..Config::default()
        };
        let world = World::open(&config).unwrap();
        let shared = Arc::new(Shared {
            config,
            online: 0.into(),
            session_id: Uuid::new_v4(),
            key: None,
            admin: RwLock::new(AdminLists::load(dir, false)),
            shutdown: Default::default(),
        });
        Game::new(shared, world)
    }

    fn load(game: &mut Game, pos: ChunkPos) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while game.world.chunk(pos).is_none() {
            assert!(Instant::now() < deadline, "waiting for {pos:?}");
            std::thread::sleep(Duration::from_millis(1));
            game.world.tick();
            game.install_entities();
        }
    }

    #[test]
    fn crossing_an_unloaded_chunk_then_restarting_preserves_both_entities() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("patinamc-entities-{}", Uuid::new_v4())));
        let region_path = overworld_folder(&dir.0);
        let pig = Compound::new()
            .with("id", "minecraft:pig")
            .with(
                "Pos",
                vec![Tag::Double(17.0), Tag::Double(-60.0), Tag::Double(0.5)],
            )
            .with("UUID", vec![31_i32, 32, 33, 34]);
        let extra = Compound::new().with("mod:chunk_data", "retained");
        let mut storage = RegionStorage::new(&region_path, Compression::default(), 1);
        let existing = EntityChunk {
            data_version: WORLD_VERSION,
            position: [1, 0],
            entities: vec![pig.clone()],
            extra: extra.clone(),
        };
        storage.write(1, 0, &existing.to_bytes().unwrap()).unwrap();
        storage.close_all();

        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        game.spawn_item(
            [15.9, -58.0, 0.5],
            [0.25, 0.0, 0.0],
            ItemStack::new(ItemId::from_name("minecraft:diamond").unwrap(), 3, None),
            NEVER_PICK_UP,
            Some(123),
        );
        game.spawn_experience([0.5, -58.0, 0.5], 7);
        game.orbs[0].count = 4;
        let orb_uuid = game.orbs[0].uuid;
        let slot = game.entities.slots().next().unwrap();
        let item_uuid = game.entities.item(slot).uuid;
        game.save_entities();
        game.tick_items();
        assert!(game.entities.item(slot).pos[0] > 16.0);
        assert!(game.world.loaded(EAST).is_none());
        game.unload_entities();
        game.world.unload_unless(|_| false);
        assert_eq!(game.entities.len(), 0);
        assert!(game.orbs.is_empty());
        game.world.shutdown();

        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        assert_eq!(game.entities.len(), 0);
        assert_eq!(game.orbs.len(), 1);
        assert_eq!(
            (game.orbs[0].uuid, game.orbs[0].points, game.orbs[0].count),
            (orb_uuid, 7, 4)
        );
        load(&mut game, EAST);
        assert_eq!(game.entities.len(), 1);
        let slot = game.entities.slots().next().unwrap();
        let item = game.entities.item_mut(slot);
        assert_eq!(item.uuid, item_uuid);
        assert_eq!(
            (item.age, item.pickup_delay, item.thrower),
            (1, NEVER_PICK_UP, Some(123))
        );
        assert_eq!(item.stack.count(), 3);

        item.removed = true;
        game.orbs[0].count = 0;
        game.save_entities();
        game.shutdown_entities();
        game.world.shutdown();
        assert_eq!(storage.read(0, 0).unwrap(), None);
        let eastern = EntityChunk::from_bytes(&storage.read(1, 0).unwrap().unwrap()).unwrap();
        assert_eq!(eastern.entities, [pig]);
        assert_eq!(eastern.extra, extra);
    }
}
