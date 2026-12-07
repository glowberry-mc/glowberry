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
                                self.entities.add_orb(orb);
                                state.saved_live = true;
                            }
                            StoredEntity::Mob(mut mob) => {
                                mob.id = id;
                                self.entities.add_mob(mob, self.world.mob_registry());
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
        let gone = self.entities.remove_where(|entities, slot| {
            let (id, _, pos) = entities.identity(slot);
            if !selected(ChunkPos::containing(pos[0], pos[2])) {
                return false;
            }
            if let Some(entry) = entities.snapshot(slot) {
                add(id, pos, entry);
            }
            unload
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
    use patinamc_data::{EntityTypeId, ItemId, WORLD_VERSION};
    use patinamc_nbt::Tag;
    use patinamc_protocol::item::ItemStack;
    use uuid::Uuid;

    use super::*;
    use crate::{
        Shared,
        admin::AdminLists,
        config::{Config, LevelType},
        entity::{
            item::NEVER_PICK_UP,
            mob::{MobHooks, MobRegistry, MobSounds, MobType},
        },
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
        open_game_with_mobs(dir, MobRegistry::vanilla())
    }

    fn open_game_with_mobs(dir: &Path, mobs: MobRegistry) -> Game {
        let config = Config {
            world: dir.to_owned(),
            level_type: LevelType::Flat,
            seed: Some(42),
            online_mode: false,
            ..Config::default()
        };
        let world = World::open_with_mobs(&config, mobs).unwrap();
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
    fn registered_mob_can_be_summoned_and_reloaded() {
        const TYPE: &str = "minecraft:goat";
        static TEST_MOB: MobType = MobType {
            translation: "entity.minecraft.goat",
            max_health: 12.0,
            width: 0.9,
            height: 1.3,
            eye_height: 1.2,
            speed: 0.2,
            navigation: &crate::entity::mob::navigation::FARM_GROUND,
            follow_range: 16.0,
            panic_speed: 1.0,
            tempt_speed: 1.0,
            breeding: None,
            food: None,
            tempt_item: None,
            tracking_range: 80.0,
            fall_damage: true,
            descent_scale: None,
            appearance: None,
            voice: None,
            initial_state: [0; 5],
            loot: None,
            sounds: &MobSounds {
                ambient: "minecraft:entity.goat.ambient",
                hurt: "minecraft:entity.goat.hurt",
                death: "minecraft:entity.goat.death",
                step: "minecraft:entity.goat.step",
            },
            hooks: MobHooks {
                read_field: Some(|mob, key, value| {
                    if key != "test:mark" {
                        return false;
                    }
                    mob.state[0] = value.as_byte().unwrap_or_default() as u8;
                    true
                }),
                write_fields: Some(|mob, nbt| {
                    nbt.insert("test:mark", mob.state[0] as i8);
                }),
                ..MobHooks::DEFAULT
            },
        };

        fn registry() -> MobRegistry {
            let mut mobs = MobRegistry::vanilla();
            mobs.register(TYPE, &TEST_MOB);
            mobs
        }

        let dir = TestWorld(
            std::env::temp_dir().join(format!("patinamc-mob-registry-{}", Uuid::new_v4())),
        );
        let mut game = open_game_with_mobs(&dir.0, registry());
        load(&mut game, ORIGIN);
        let (out, _packets) = tokio::sync::mpsc::unbounded_channel();
        let uuid = Uuid::new_v4();
        assert!(
            game.shared
                .admin
                .write()
                .unwrap()
                .op(uuid, "RegistryProbe".into())
        );
        game.join(
            super::super::Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: "RegistryProbe".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );

        assert!(game.summonable_types().any(|name| name == TYPE));
        super::super::commands::execute(
            &mut game,
            0,
            r#"summon goat 0.5 -60 0.5 {NoAI:1b,"test:mark":19b}"#,
        );
        let slot = game
            .entities
            .mob_slots()
            .next()
            .expect("command summoned test mob");
        let mob = game.entities.mob_mut(slot);
        assert_eq!(mob.type_id, EntityTypeId::from_name(TYPE).unwrap());
        assert_eq!((mob.health, mob.state[0]), (12.0, 19));
        mob.state[0] = 27;
        let expected = (mob.uuid, mob.pos, mob.state);
        game.shutdown_entities();
        game.world.shutdown();

        let mut game = open_game_with_mobs(&dir.0, registry());
        load(&mut game, ORIGIN);
        let slot = game
            .entities
            .mob_slots()
            .next()
            .expect("saved test mob loaded live");
        let mob = game.entities.mob(slot);
        assert_eq!(mob.type_id, EntityTypeId::from_name(TYPE).unwrap());
        assert_eq!((mob.uuid, mob.pos, mob.state), expected);
        game.world.shutdown();
    }

    #[test]
    fn cows_breed_after_three_seconds_and_spawn_one_experience_orb() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("patinamc-breed-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        let love = Compound::new().with("InLove", 600_i32);
        let pos = [0.5, -60.0, 0.5];
        game.summon(
            "minecraft:cow",
            pos,
            love.clone().with("variant", "minecraft:warm"),
        )
        .unwrap();
        game.summon(
            "minecraft:cow",
            pos,
            love.clone()
                .with("variant", "minecraft:warm")
                .with("NoAI", true),
        )
        .unwrap();
        game.summon("minecraft:sheep", pos, love.with("NoAI", true))
            .unwrap();

        for _ in 0..58 {
            game.tick_entities();
        }
        assert_eq!(game.entities.len(), 3);
        game.tick_entities();
        assert_eq!(game.entities.len(), 5);
        for index in 0..2 {
            let parent = game.entities.mob(game.entities.at(index));
            assert_eq!((parent.age, parent.in_love), (5999, 0));
        }
        assert_eq!(game.entities.mob(game.entities.at(2)).in_love, 541);
        let calf = game.entities.mob(game.entities.at(4));
        assert_eq!(calf.age, -24_000);
        assert_eq!(
            calf.ty.variant_name(calf.variant, false),
            Some("minecraft:warm")
        );
        let orb = game.entities.orb(game.entities.at(3));
        assert_eq!(orb.count, 1);
        assert!((1..=7).contains(&orb.points));
        game.world.shutdown();
    }

    #[test]
    #[ignore = "release-mode heap and tick benchmark"]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn farm_mob_benchmark() {
        #[allow(unsafe_code)]
        fn heap_bytes() -> usize {
            #[repr(C)]
            struct MallocInfo {
                values: [usize; 10],
            }
            unsafe extern "C" {
                fn mallinfo2() -> MallocInfo;
            }
            // SAFETY: mallinfo2 has no arguments and returns ten size_t fields.
            let info = unsafe { mallinfo2() };
            info.values[7] + info.values[4] // In-use heap plus mmap allocations.
        }

        const MOBS: usize = 1000;
        const SAMPLES: usize = 300;
        crate::memory::configure_allocator();
        let dir =
            TestWorld(std::env::temp_dir().join(format!("patinamc-mob-bench-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.rng = crate::rng::Rng::seeded(42);
        for x in -2..10 {
            for z in -2..7 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        for _ in 0..10 {
            game.world.tick();
            game.install_entities();
        }
        let phase = |game: &mut Game| {
            for _ in 0..100 {
                game.tick_entities();
                game.sync_entities();
                game.sweep_entities();
            }
            let mut ns = [0_u128; SAMPLES];
            for ns in &mut ns {
                let start = Instant::now();
                game.tick_entities();
                game.sync_entities();
                game.sweep_entities();
                *ns = start.elapsed().as_nanos();
            }
            ns.sort_unstable();
            (
                ns.iter().sum::<u128>() as f64 / SAMPLES as f64,
                ns[SAMPLES * 99 / 100],
                ns[SAMPLES - 1],
            )
        };
        let (empty_ns, _, _) = phase(&mut game);
        let before = heap_bytes();
        for index in 0..MOBS {
            let pos = [
                (index % 40 * 3) as f64 + 0.5,
                -60.0,
                (index / 40 * 3) as f64 + 0.5,
            ];
            assert!(
                game.summon("minecraft:pig", pos, Compound::new().with("NoAI", true))
                    .is_ok()
            );
        }
        let (idle_ns, idle_p99, idle_max) = phase(&mut game);
        let idle_bytes = heap_bytes().saturating_sub(before);
        for index in 0..MOBS {
            let slot = game.entities.at(index);
            game.entities.mob_mut(slot).no_ai = false;
        }
        let origins: [[f64; 3]; MOBS] =
            std::array::from_fn(|index| game.entities.mob(game.entities.at(index)).pos);
        let (wander_ns, wander_p99, wander_max) = phase(&mut game);
        let wander_bytes = heap_bytes().saturating_sub(before);
        let moved = origins
            .iter()
            .enumerate()
            .filter(|&(index, origin)| game.entities.mob(game.entities.at(index)).pos != *origin)
            .count();
        assert!(moved > MOBS * 3 / 4, "only {moved} pigs wandered");
        assert_eq!(game.entities.mob_slots().count(), MOBS);
        eprintln!(
            "pig struct {} B; empty {:.0} ns/tick; {moved}/{MOBS} wandered",
            std::mem::size_of::<crate::entity::mob::Mob>(),
            empty_ns
        );
        for (name, bytes, ns, p99, worst) in [
            ("idle", idle_bytes, idle_ns, idle_p99, idle_max),
            ("wandering", wander_bytes, wander_ns, wander_p99, wander_max),
        ] {
            eprintln!(
                "{name}: {bytes} B heap, {:.1} B/pig; {:.0} ns/tick mean, {p99} ns p99, {:.1} ns/pig mean above empty, {worst} ns maximum",
                bytes as f64 / MOBS as f64,
                ns,
                (ns - empty_ns).max(0.0) / MOBS as f64,
            );
        }
        let active: Vec<_> = game
            .entities
            .mob_slots()
            .filter_map(|slot| game.entities.mob(slot).path_layout())
            .collect();
        let path_header = active.first().map_or(0, |&(header, _)| header);
        let path_nodes = active.iter().map(|&(_, nodes)| nodes).sum::<usize>();
        eprintln!(
            "{} active paths, {path_header} B per path plus {path_nodes} B of waypoints total",
            active.len()
        );
        eprintln!(
            "slowest search {:?}; most nodes expanded in a search {}",
            game.pathfinder.slowest_search, game.pathfinder.most_expanded
        );
        game.world.shutdown();
    }

    #[test]
    fn crossing_an_unloaded_chunk_then_restarting_preserves_both_entities() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("patinamc-entities-{}", Uuid::new_v4())));
        let region_path = overworld_folder(&dir.0);
        let dormant = Compound::new()
            .with("id", "minecraft:zombie")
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
            entities: vec![dormant.clone()],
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
        let orb_slot = game.entities.orb_slots().next().unwrap();
        game.entities.orb_mut(orb_slot).count = 4;
        let orb_uuid = game.entities.orb(orb_slot).uuid;
        let slot = game.entities.slots().next().unwrap();
        let item_uuid = game.entities.item(slot).uuid;
        game.save_entities();
        game.tick_entities();
        assert!(game.entities.item(slot).pos[0] > 16.0);
        assert!(game.world.loaded(EAST).is_none());
        game.unload_entities();
        game.world.unload_unless(|_| false);
        assert_eq!(game.entities.len(), 0);
        assert!(game.entities.orb_slots().next().is_none());
        game.world.shutdown();

        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        assert_eq!(game.entities.len(), 1);
        let orb_slot = game.entities.orb_slots().next().unwrap();
        let orb = game.entities.orb(orb_slot);
        assert_eq!((orb.uuid, orb.points, orb.count), (orb_uuid, 7, 4));
        load(&mut game, EAST);
        assert_eq!(game.entities.len(), 2);
        let slot = game.entities.slots().next().unwrap();
        let item = game.entities.item_mut(slot);
        assert_eq!(item.uuid, item_uuid);
        assert_eq!(
            (item.age, item.pickup_delay, item.thrower),
            (1, NEVER_PICK_UP, Some(123))
        );
        assert_eq!(item.stack.count(), 3);

        item.removed = true;
        game.entities.orb_mut(orb_slot).count = 0;
        game.save_entities();
        game.shutdown_entities();
        game.world.shutdown();
        assert_eq!(storage.read(0, 0).unwrap(), None);
        let eastern = EntityChunk::from_bytes(&storage.read(1, 0).unwrap().unwrap()).unwrap();
        assert_eq!(eastern.entities, [dormant]);
        assert_eq!(eastern.extra, extra);
    }
}
