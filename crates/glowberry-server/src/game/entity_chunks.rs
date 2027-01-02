//! Entity chunk residency and snapshots on the game thread. Live entities
//! stay in their simulation pools. Only chunks with saved state need an entry.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use glowberry_data::spawns::Counts;
use glowberry_nbt::Compound;

use super::{
    Game, Player,
    portals::{Crossing, Travel},
};
use crate::{
    entity::{Entities, Slot, saved::StoredEntity},
    world::{
        Dimension, View, World,
        chunk::ChunkPos,
        entity_storage::{EntityRead, EntityWrite, WriteMode},
        forced::Forced,
    },
};

#[derive(Default)]
pub(super) struct EntityChunkState {
    raw: Vec<(i32, Arc<[u8]>)>,
    pub(super) raw_counts: Option<Box<Counts>>,
    extra: Option<Arc<Compound>>,
    /// A previous save may still contain live entities that have since left.
    saved_live: bool,
    failed: bool,
    /// A failed read only needs probing while a live entity waits to unload.
    probe: Option<Box<std::sync::mpsc::Receiver<bool>>>,
}

impl EntityChunkState {
    pub(super) fn failed(&self) -> bool {
        self.failed
    }
}

/// Everything that keeps chunks loaded. A chunk and its entities have to
/// leave together: a chunk that stayed without them would save over the
/// ones it handed to the disk.
struct Holds {
    spectators: bool,
    area: crate::world::forced::PlayerArea,
    dimension: Dimension,
    fight: Option<View>,
    crossings: Vec<Crossing>,
    travels: Vec<Travel>,
    commands: Vec<View>,
    joining: HashSet<ChunkPos>,
    forced: Forced,
}

impl Holds {
    fn contain(&self, players: &[Player], entities: &Entities, pos: ChunkPos) -> bool {
        players
            .iter()
            .any(|p| p.loads_chunks(self.spectators) && self.area.holds(p.view, pos))
            || self.forced.holds(pos)
            || self.joining.contains(&pos)
            || self.commands.iter().any(|view| view.contains(pos))
            || entities.guide_view.is_some_and(|view| view.contains(pos))
            || entities.held_by_pearl(pos)
            || entities.exit_views().any(|view| view.contains(pos))
            || self.fight.is_some_and(|view| view.contains(pos))
            || self.crossings.iter().any(|t| t.holds(self.dimension, pos))
            || self.travels.iter().any(|t| t.holds(self.dimension, pos))
    }
}

impl Game {
    pub(super) fn install_entities(&mut self) {
        let mut reads = self.world.entity_reads();
        self.drop_stored_copies(&mut reads);
        for (pos, result) in reads {
            let mut state = EntityChunkState {
                saved_live: self
                    .entity_chunks
                    .get(&pos)
                    .is_some_and(|state| state.saved_live),
                ..Default::default()
            };
            match result {
                Err(()) => state.failed = true,
                Ok(read) => {
                    self.world.claims.returned(pos);
                    state.extra = read.extra;
                    state.raw_counts = read.raw_counts;
                    for entry in read.entries {
                        let id = self.next_entity_id;
                        self.next_entity_id += 1;
                        if let StoredEntity::Raw(bytes) = entry {
                            state.raw.push((id, bytes));
                        } else {
                            self.restore_entity(entry, id);
                            state.saved_live = true;
                        }
                    }
                }
            }
            self.entity_chunks.insert(pos, state);
        }
    }

    /// A crash can leave an entity stored in two chunks, even of different
    /// dimensions. The copy that is live already wins, as in vanilla. If that
    /// one has unloaded again by the time the other loads, both stay: nothing
    /// remembers which entities are in the chunks on disk. The copies a save
    /// makes for a chunk that isn't loaded never get here, as the IO thread
    /// knows the game has those entities.
    fn drop_stored_copies(&mut self, reads: &mut [(ChunkPos, Result<Box<EntityRead>, ()>)]) {
        let mut arriving = Vec::new();
        for read in reads.iter().filter_map(|(_, read)| read.as_ref().ok()) {
            read.entries.iter().for_each(|e| e.uuids(&mut arriving));
        }
        if arriving.is_empty() {
            return;
        }
        arriving.sort_unstable();
        let mut taken: HashSet<_> = self
            .entity_worlds()
            .flat_map(|(_, pool)| pool.all_slots().map(|slot| pool.identity(slot).1))
            .filter(|uuid| arriving.binary_search(uuid).is_ok())
            .collect();
        self.world.homes().returned(&arriving);
        if taken.is_empty() && arriving.windows(2).all(|pair| pair[0] != pair[1]) {
            return;
        }
        for (pos, read) in reads {
            let Ok(read) = read else { continue };
            let mut dropped = false;
            let mut kept = Vec::with_capacity(read.entries.len());
            for entry in std::mem::take(&mut read.entries) {
                let mut keep = |uuid| {
                    let keep = taken.insert(uuid);
                    if !keep {
                        tracing::warn!(
                            x = pos.x,
                            z = pos.z,
                            uuid = %uuid::Uuid::from_u128(uuid),
                            "dropped a stored copy of a live entity"
                        );
                    }
                    dropped |= !keep;
                    keep
                };
                entry.keep(&mut keep, &mut kept);
            }
            read.entries = kept;
            if dropped {
                // The next save has to take the copy off the disk.
                self.entity_chunks.entry(*pos).or_default().saved_live = true;
            }
        }
    }

    /// The chunks that the End keeps for its dragon fight.
    pub(super) fn fight_view(&self) -> Option<View> {
        if self.pace.paused() {
            return None;
        }
        self.world.fight.as_ref()?.holds()
    }

    pub(super) fn restore_entity(&mut self, entry: StoredEntity, id: i32) {
        let slot = self.install_entity(entry, id);
        if slot.pool() == crate::entity::FRAMES {
            self.frame_loaded(slot);
        }
    }

    pub(super) fn install_entity(&mut self, entry: StoredEntity, id: i32) -> Slot {
        match entry {
            StoredEntity::Item(mut item) => {
                item.id = id;
                self.entities.add_item(item)
            }
            StoredEntity::Orb(mut orb) => {
                orb.id = id;
                self.entities.add_orb(orb)
            }
            StoredEntity::Arrow(mut arrow) => {
                arrow.id = id;
                self.entities.add_arrow(arrow)
            }
            StoredEntity::FallingBlock(mut entity) => {
                entity.id = id;
                self.entities.add_falling_block(entity)
            }
            StoredEntity::Boat(mut boat) => {
                boat.id = id;
                self.entities.add_boat(boat)
            }
            StoredEntity::Cart(mut cart) => {
                cart.id = id;
                self.entities.add_cart(cart)
            }
            StoredEntity::Tnt(mut entity) => {
                entity.id = id;
                self.entities.add_tnt(entity)
            }
            StoredEntity::Fireball(mut entity) => {
                entity.id = id;
                self.views_changed |= entity.player_pearl;
                self.entities.add_fireball(entity)
            }
            StoredEntity::Cloud(mut entity) => {
                entity.id = id;
                self.entities.add_cloud(entity)
            }
            StoredEntity::Painting(mut entity) => {
                entity.id = id;
                self.entities.add_painting(entity)
            }
            StoredEntity::Cushion(mut entity) => {
                entity.id = id;
                self.entities.add_cushion(entity)
            }
            StoredEntity::Frame(mut entity) => {
                entity.id = id;
                self.entities.add_frame(entity)
            }
            StoredEntity::Crystal(mut entity) => {
                entity.id = id;
                self.entities.add_crystal(entity)
            }
            StoredEntity::Fangs(mut entity) => {
                entity.id = id;
                self.entities.add_fangs(entity)
            }
            StoredEntity::OminousItem(mut entity) => {
                entity.id = id;
                self.entities.add_ominous_item(entity)
            }
            StoredEntity::Eye(mut entity) => {
                entity.id = id;
                self.entities.add_eye(entity)
            }
            StoredEntity::Stand(mut entity) => {
                entity.id = id;
                self.entities.add_stand(entity)
            }
            StoredEntity::Prop(mut entity) => {
                entity.id = id;
                self.install_prop(entity)
            }
            StoredEntity::Mob(mut mob) => {
                crate::entity::mob::vanilla::mounts::start_pose(&mut mob, self.world.game_time());
                if let Some(villager) = mob.villager_mut() {
                    self.restore_villager_claims(villager);
                }
                self.prepare_loaded_bastion_mob(&mut mob);
                mob.id = id;
                let parts = mob.ty.hooks.parts.map_or(0, |parts| parts.count());
                self.next_entity_id = self.next_entity_id.max(id + 1 + i32::from(parts));
                self.entities.add_mob(mob, self.world.mob_registry())
            }
            StoredEntity::Tree(tree) => self.install_tree(*tree, id),
            StoredEntity::Raw(_) => unreachable!("dormant entities stay in the chunk"),
        }
    }

    /// A pearl stays in the departing owner's file. Its riders stay in
    /// the world, just like a mount the player got off before leaving.
    pub(super) fn leave_pearl_riders(&mut self, owner: Option<u128>) -> Vec<u128> {
        let here = self.dimension();
        let mut moved = owner
            .map(|id| self.world.homes().player_entities(id))
            .unwrap_or_default();
        for (dimension, id) in self.ridden_pearls(owner) {
            self.enter(dimension);
            for rider in self.entities.links.riders(id) {
                if let Some(slot) = self.entities.by_id(rider) {
                    moved.push(self.entities.identity(slot).1);
                }
            }
            self.release_root(self.entities.by_id(id).expect("live pearl"));
        }
        self.enter(here);
        moved
    }

    /// After staging the departing player's spares and queuing their
    /// file, save any rider who now owns one of the released trees.
    pub(super) fn save_riders(&mut self, moved: &[u128]) {
        if moved.is_empty() {
            return;
        }
        let here = self.dimension();
        let mut owners = HashSet::new();
        for &dimension in self.levels {
            if !self.is_open(dimension) {
                continue;
            }
            self.enter(dimension);
            for slot in self.entities.all_slots() {
                if !moved.contains(&self.entities.identity(slot).1) {
                    continue;
                }
                let root = self.entities.root(slot);
                if let Some(player) = self
                    .players
                    .iter()
                    .find(|p| Self::player_tree(&self.entities, p) == Some(root))
                {
                    owners.insert(player.uuid.as_u128());
                } else if root.pool() == crate::entity::PEARLS
                    && self.entities.fireball(root).player_pearl
                {
                    owners.insert(self.entities.fireball(root).owner);
                }
            }
        }
        for &dimension in self.levels {
            if owners.is_empty() || !self.is_open(dimension) {
                continue;
            }
            self.enter(dimension);
            let mut players = std::mem::take(&mut self.players);
            for player in &mut players {
                if owners.remove(&player.uuid.as_u128()) {
                    self.save_player(player);
                }
            }
            self.players = players;
        }
        self.enter(here);
    }

    /// Store each departing tree once before replacing the previous file.
    /// A player pearl itself never goes in a chunk. Start at its direct rider.
    pub(super) fn spare_mounts(&mut self, outgoing: &[u128], waits: &mut [u64]) {
        let here = self.dimension();
        for &dimension in self.levels {
            if !self.is_open(dimension) {
                continue;
            }
            self.enter(dimension);
            let mut writes = HashMap::new();
            let mut roots = HashSet::new();
            for mut slot in self.entities.all_slots() {
                if !outgoing.contains(&self.entities.identity(slot).1) {
                    continue;
                }
                while let Some(parent) = self
                    .entities
                    .parent(slot)
                    .and_then(|id| self.entities.by_id(id))
                {
                    if parent.pool() == crate::entity::PEARLS
                        && self.entities.fireball(parent).player_pearl
                    {
                        break;
                    }
                    slot = parent;
                }
                let (id, _, [x, _, z]) = self.entities.identity(slot);
                if self.entities.rides_part(slot) || !roots.insert(id) {
                    continue;
                }
                if let Some(tree) = self.entities.snapshot_tree(slot) {
                    let pos = ChunkPos::containing(x, z);
                    self.entity_chunks.entry(pos).or_default().saved_live = true;
                    let write = writes.entry(pos).or_insert_with(|| EntityWrite {
                        entries: Vec::new(),
                        extra: None,
                        mode: WriteMode::Mounts,
                    });
                    write.entries.push((id, StoredEntity::Tree(Box::new(tree))));
                }
            }
            if !writes.is_empty() {
                let pass = self
                    .world
                    .save_entities(writes.into_iter().collect(), self.live_uuids());
                if dimension != Dimension::Overworld {
                    waits[dimension as usize] = pass;
                }
            }
        }
        self.enter(here);
    }

    /// Saves every live entity, including those in chunks that aren't loaded
    /// or are still loading: a kill right after must not lose them.
    pub(super) fn save_entities(&mut self) {
        self.persist_entities(false, |_, _, _, _| true);
    }

    /// Ends a save of every open dimension's players and entities, once all
    /// of it is sent. The copies that entities left behind can go when each
    /// dimension has written its part.
    pub(super) fn entities_saved(&self) {
        let worlds = || self.entity_worlds().map(|(world, _)| world);
        let save = self.world.homes().begin(worlds().map(World::dimension));
        worlds().for_each(|world| world.entities_saved(save));
    }

    /// Every UUID the game still has, in any dimension, or has let go of
    /// without it being on disk yet. A mount that a player's file will hold
    /// is one of them.
    pub(super) fn live_uuids(&self) -> Vec<u128> {
        let entities = || self.entity_worlds().map(|(_, entities)| entities);
        let mut live = Vec::with_capacity(entities().map(Entities::len).sum());
        for entities in entities() {
            // A rider on a part has no future disk copy. Keeping its old
            // chunk entry would resurrect it on restart.
            if entities.has_part_riders() {
                live.extend(
                    entities
                        .all_slots()
                        .filter(|&slot| {
                            !entities.removed(slot) && !entities.rides_part(entities.root(slot))
                        })
                        .map(|slot| entities.identity(slot).1),
                );
            } else {
                live.extend(entities.live_uuids());
            }
        }
        self.world.homes().add_released(&mut live);
        live
    }

    /// Clears the copies left behind that a flush has made redundant, so the
    /// disk holds each entity once.
    pub(super) fn drop_left_copies(&mut self) {
        let left = |game: &Self| {
            let mut worlds = game.entity_worlds();
            worlds.any(|(world, _)| world.homes().has_left_copies())
        };
        if !left(self) {
            return;
        }
        let here = self.dimension();
        for &dimension in self.levels {
            if self.is_open(dimension) {
                self.enter(dimension);
                self.world.save_entities(Vec::new(), self.live_uuids());
            }
        }
        self.enter(here);
        self.flush_dimensions();
    }

    /// Unloads the chunks nothing holds any more, along with their entities.
    pub(super) fn unload_chunks(&mut self) {
        let dimension = self.dimension();
        let commands = self.later.iter().flat_map(|c| c.views(dimension));
        let holds = Holds {
            spectators: self.spectators_generate_chunks(),
            area: self.player_area(),
            dimension,
            fight: self.fight_view(),
            commands: commands
                .chain(
                    self.game_tests
                        .iter()
                        .flat_map(|batch| batch.views(dimension)),
                )
                .chain(self.sleeping_joins())
                .collect(),
            joining: self
                .joining
                .iter()
                .filter(|_| dimension == Dimension::Overworld)
                .flat_map(|join| join.requested.iter().copied())
                .collect(),
            crossings: std::mem::take(&mut self.crossings),
            travels: std::mem::take(&mut self.travels),
            forced: std::mem::take(&mut self.world.forced),
        };
        // An unreadable chunk can't take what wandered in, so that stays in
        // the game.
        let failed = self.entity_chunks.iter().filter(|(_, state)| state.failed);
        let mut unreadable: Vec<_> = failed.map(|(&pos, _)| pos).collect();
        unreadable.retain(|&pos| {
            self.entities.all_slots().any(|slot| {
                let [x, _, z] = self.entities.identity(self.entities.root(slot)).2;
                !self.entities.removed(slot) && ChunkPos::containing(x, z) == pos
            })
        });
        unreadable.retain(|pos| {
            if holds.contain(&self.players, &self.entities, *pos) || self.world.is_loading(*pos) {
                return true;
            }
            let state = self.entity_chunks.get_mut(pos).unwrap();
            if let Some(probe) = &state.probe {
                match probe.try_recv() {
                    Ok(true) => return false,
                    Err(std::sync::mpsc::TryRecvError::Empty) => return true,
                    _ => (),
                }
            }
            state.probe = Some(Box::new(self.world.probe_entities(*pos)));
            true
        });
        // An in-flight load may already have read this position. Wait for
        // it before letting go of anything that crossed into that chunk.
        self.persist_entities(true, |world, players, entities, pos| {
            !world.is_loading(pos)
                && !unreadable.contains(&pos)
                && !holds.contain(players, entities, pos)
        });
        let (players, entities) = (&self.players, &self.entities);
        self.world
            .unload_unless(|pos| holds.contain(players, entities, pos));
        self.crossings = holds.crossings;
        self.travels = holds.travels;
        self.world.forced = holds.forced;
    }

    pub(super) fn shutdown_entities(&mut self) {
        self.persist_entities(true, |_, _, _, _| true);
    }

    fn persist_entities(
        &mut self,
        unload: bool,
        selected: impl Fn(&World, &[Player], &Entities, ChunkPos) -> bool,
    ) {
        // Player files own these roots through autosave, logout and shutdown.
        let mut mounted: smallvec::SmallVec<[_; 4]> = self
            .players
            .iter()
            .filter_map(|p| {
                Self::player_tree(&self.entities, p).map(|s| self.entities.identity(s).0)
            })
            .collect();
        mounted.sort_unstable();
        let world = &self.world;
        let selected = |entities: &Entities, pos| selected(world, &self.players, entities, pos);
        let mut chunks = HashMap::<_, Vec<_>>::new();
        let mut lids = Vec::new();
        let mut claims = Vec::new();
        let mut add = |id, [x, _, z]: [f64; 3], entry| {
            chunks
                .entry(ChunkPos::containing(x, z))
                .or_default()
                .push((id, entry));
        };
        let part_riders = self.entities.has_part_riders();
        let gone = self.entities.remove_where(|entities, slot| {
            let root = entities.root(slot);
            if part_riders && entities.rides_part(root) {
                return false;
            }
            let (id, _, pos) = entities.identity(root);
            if mounted.binary_search(&id).is_ok()
                || !selected(entities, ChunkPos::containing(pos[0], pos[2]))
            {
                return false;
            }
            if unload
                && slot.is_mob()
                && let Some(golem) = entities
                    .mob(slot)
                    .data::<crate::entity::mob::vanilla::copper::Golem>()
                && let crate::entity::mob::vanilla::copper::Job::Open { first, second, .. } =
                    golem.job
            {
                lids.push((first, second));
            }
            if let Some(entry) = entities.snapshot(slot) {
                add(id, pos, entry);
            }
            unload
        });

        // A fence can unload before the animal in the neighbouring chunk.
        // Keep the saved anchor and resolve it again when both chunks are back.
        if unload && !gone.is_empty() {
            for lead in &mut self.entities.links.leads {
                if matches!(lead.target, crate::entity::riding::LeadTarget::Fence(_))
                    && gone.contains(&lead.holder)
                {
                    lead.holder = 0;
                }
            }
        }
        for (&pos, state) in &self.entity_chunks {
            if state.saved_live && selected(&self.entities, pos) {
                chunks.entry(pos).or_default();
            }
        }
        if unload {
            let mut released = Vec::new();
            for (_, entry) in chunks.values().flatten() {
                entry.uuids(&mut released);
            }
            self.world.homes().release(released);
        }
        let mut writes = Vec::with_capacity(chunks.len());
        for (pos, mut entries) in chunks {
            let state = self.entity_chunks.entry(pos).or_default();
            state.saved_live = !entries.is_empty();
            let (mode, extra) = if self.world.has_entity_chunk(pos) && !state.failed {
                entries.extend(
                    state
                        .raw
                        .iter()
                        .map(|(id, bytes)| (*id, StoredEntity::Raw(bytes.clone()))),
                );
                (WriteMode::Whole, state.extra.clone())
            } else if unload {
                (WriteMode::HandOver, None)
            } else {
                (WriteMode::Spare, None)
            };
            for (_, entry) in &entries {
                self.world.collect_claims(pos, entry, &mut claims);
            }
            let write = EntityWrite {
                entries,
                extra,
                mode,
            };
            writes.push((pos, write));
        }
        // Whatever these writes leave out, the IO thread keeps the last
        // stored copy of an entity that is still live.
        if !writes.is_empty() || self.world.homes().has_left_copies() {
            self.world.save_entities(writes, self.live_uuids());
        }
        self.entity_chunks.retain(|&pos, state| {
            if unload {
                !selected(&self.entities, pos)
            } else {
                state.saved_live || state.failed || !state.raw.is_empty() || state.extra.is_some()
            }
        });
        for (first, second) in lids {
            self.close_golem_chest(first, second);
        }
        self.world.snapshot_claims(unload, claims);
        self.untrack_entities(&gone);
    }
}

#[cfg(test)]
pub(super) mod tests {
    mod movement;
    mod unloaded;
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::RwLock,
        time::{Duration, Instant},
    };

    use glowberry_anvil::{Compression, EntityChunk, RegionStorage, entities::overworld_folder};
    use glowberry_data::{EntityTypeId, ItemId, WORLD_VERSION, block};
    use glowberry_nbt::Tag;
    use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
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
        world::wait::Wait,
    };

    const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };
    const EAST: ChunkPos = ChunkPos { x: 1, z: 0 };

    pub(in crate::game) struct TestWorld(pub PathBuf);

    impl Drop for TestWorld {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A flat world whose IO runs as it ticks, over the files in `dir`.
    pub(in crate::game) fn open_game(dir: &Path) -> Game {
        open_game_with_mobs(dir, MobRegistry::vanilla(), true)
    }

    /// The same world with its real IO and worldgen threads, for a test
    /// about saves, crashes or what order the threads do things in.
    pub(in crate::game) fn open_game_on_threads(dir: &Path) -> Game {
        open_as_configured(flat(dir, true), MobRegistry::vanilla())
    }

    pub(in crate::game) fn open_game_with_mobs(
        dir: &Path,
        mobs: MobRegistry,
        generate_structures: bool,
    ) -> Game {
        open_config(flat(dir, generate_structures), mobs)
    }

    fn flat(dir: &Path, generate_structures: bool) -> Config {
        Config {
            world: dir.to_owned(),
            level_type: LevelType::Flat,
            generate_structures,
            seed: Some(42),
            online_mode: false,
            ..Config::default()
        }
    }

    /// Any other world, with its IO running as it ticks.
    pub(in crate::game) fn open_config(config: Config, mobs: MobRegistry) -> Game {
        let inline_io = true;
        open_as_configured(
            Config {
                inline_io,
                ..config
            },
            mobs,
        )
    }

    /// With threads, unless the config says otherwise.
    pub(in crate::game) fn open_as_configured(config: Config, mobs: MobRegistry) -> Game {
        let world = World::open_with_mobs(&config, mobs).unwrap();
        let shared = Arc::new(Shared {
            online: 0.into(),
            listed: Default::default(),
            icon: None,
            session_id: Uuid::new_v4(),
            admin: RwLock::new(AdminLists::load(&config.world, false).unwrap()),
            config,
            shutdown: Default::default(),
        });
        let mut game = Game::new(shared, world);
        crate::game::commands::functions::load(&mut game);
        game
    }

    /// Ticks the world until `pos` and its entities are in.
    #[track_caller]
    pub(in crate::game) fn load(game: &mut Game, pos: ChunkPos) {
        let what = format!("{pos:?}");
        let mut wait = Wait::new(&what);
        while game.world.chunk(pos).is_none() {
            wait.on_world(&game.world);
            game.world.tick();
            game.install_entities();
        }
        game.world.finish_inventory_ticks();
    }

    #[test]
    fn registered_mob_can_be_summoned_and_reloaded() {
        const TYPE: &str = "minecraft:shulker";
        static TEST_MOB: MobType = MobType {
            attributes: &[],
            translation: "entity.minecraft.shulker",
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
            hostile: None,
            natural_spawn: None,
            food: None,
            tempt_item: None,
            tracking_range: 80.0,
            riding: &crate::entity::riding::Riding::DEFAULT,
            descent_scale: None,
            appearance: None,
            voice: None,
            initial_state: [0; 5],
            sounds: &MobSounds {
                ambient: "minecraft:entity.pig.ambient",
                hurt: "minecraft:entity.pig.hurt",
                death: "minecraft:entity.pig.death",
                step: "minecraft:entity.pig.step",
                ..MobSounds::OWN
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
            let mut mobs = MobRegistry::empty();
            mobs.register(TYPE, &TEST_MOB);
            mobs
        }

        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-mob-registry-{}", Uuid::new_v4())),
        );
        let mut game = open_game_with_mobs(&dir.0, registry(), true);
        load(&mut game, ORIGIN);
        let (out, _packets) = crate::net::play_channel();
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
            r#"summon shulker 0.5 -60 0.5 {NoAI:1b,"test:mark":19b}"#,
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

        let mut game = open_game_with_mobs(&dir.0, registry(), true);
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

    /// Everything a new player is sent as they join the debug world, by UUID.
    fn seen_on_joining(game: &mut Game) -> Vec<Uuid> {
        use glowberry_protocol::{
            Reader,
            packets::{Clientbound, config::ClientInformation, play},
        };

        let (out, mut packets) = crate::net::play_channel();
        game.join(
            super::super::Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: Uuid::new_v4(),
                name: "Visitor".into(),
                properties: Vec::new(),
                client: ClientInformation {
                    view_distance: 6,
                    ..Default::default()
                },
                out,
            },
            Ok(None),
        );
        let near: Vec<_> = (-3..=2)
            .flat_map(|x| (-3..=2).map(move |z| ChunkPos { x, z }))
            .collect();
        let mut wait = Wait::new("the chunks around the spawn");
        let mut seen = Vec::new();
        let mut settled = 0;
        while settled < 40 {
            wait.on_world(&game.world);
            game.tick();
            settled += i32::from(near.iter().all(|&pos| game.world.chunk(pos).is_some()));
            let mut batches = 0;
            while let Ok(body) = packets.try_recv() {
                let mut body = Reader::new(&body);
                match body.varint().unwrap() {
                    play::AddEntity::ID => {
                        body.varint().unwrap();
                        seen.push(Uuid::from_slice(body.bytes(16).unwrap()).unwrap());
                    }
                    play::ChunkBatchFinished::ID => batches += 1,
                    _ => {}
                }
            }
            for _ in 0..batches {
                let chunks_per_tick = 64.0;
                let taken = play::Serverbound::ChunkBatchReceived { chunks_per_tick };
                game.handle_packet(0, taken);
            }
        }
        seen
    }

    /// The debug world's entities are live from the first visit, once each,
    /// and its blocks are left as they are.
    #[test]
    fn a_new_player_sees_the_debug_worlds_entities() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-debug-{}", Uuid::new_v4())));
        let config = Config {
            world: dir.0.clone(),
            level_type: LevelType::Debug,
            bonus_chest: true,
            online_mode: false,
            ..Config::default()
        };
        let mut game = open_config(config.clone(), MobRegistry::vanilla());
        let first = seen_on_joining(&mut game);
        // Only in the chunks a visit waits for.
        let near = |game: &Game| {
            let slots = game.entities.all_slots();
            let mut live: Vec<_> = slots
                .map(|slot| game.entities.identity(slot))
                .filter(|(_, _, [x, _, z])| x.min(*z) >= -48.0)
                .map(|(_, uuid, _)| Uuid::from_u128(uuid))
                .collect();
            live.sort_unstable();
            live
        };
        let live = near(&game);
        for name in ["acacia_boat", "allay", "armor_stand", "chicken"] {
            let kind = EntityTypeId::from_name(&format!("minecraft:{name}")).unwrap();
            let grown = Uuid::from_u128(crate::world::debug::uuid(
                crate::world::Dimension::Overworld,
                usize::from(kind.0),
                false,
            ));
            assert!(live.contains(&grown), "{name} is live");
            assert!(first.contains(&grown), "{name} is sent");
        }
        // Water beside a torch, a floating door: nothing reacts.
        let shown = |x: i32, z: i32| game.world.block(BlockPos::new(x, 70, z));
        for x in 1..32 {
            for z in 1..32 {
                assert_eq!(shown(x, z), crate::world::debug::state_at(x, z), "{x} {z}");
                assert_eq!(game.world.block(BlockPos::new(x, 71, z)), block::AIR);
            }
        }

        // The entities reach the disk before most of the chunks do.
        game.save();
        let killed = TestWorld(dir.0.with_extension("killed"));
        game.shutdown_entities();
        game.world.shutdown();
        copy_folder(&dir.0, &killed.0);
        fs::remove_dir_all(killed.0.join("dimensions/minecraft/overworld/region")).unwrap();

        for world in [&dir.0, &killed.0] {
            let config = Config {
                world: world.clone(),
                ..config.clone()
            };
            let mut game = open_config(config, MobRegistry::vanilla());
            seen_on_joining(&mut game);
            assert_eq!(near(&game), live, "{}", world.display());
            game.world.shutdown();
        }
    }

    #[test]
    fn debug_regeneration_keeps_one_copy_of_unsupported_mobs() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            world: dir.path().to_owned(),
            level_type: LevelType::Debug,
            online_mode: false,
            ..Config::default()
        };
        // Boats are live here, but without mob registrations the allay stays encoded.
        let pos = ChunkPos { x: -1, z: -1 };
        let visit = || {
            let mut game = open_config(config.clone(), MobRegistry::empty());
            load(&mut game, pos);
            let count = game.entity_chunks[&pos].raw.len();
            game.shutdown_entities();
            game.world.shutdown();
            count
        };
        let first = visit();
        assert!(first > 0);
        fs::remove_dir_all(dir.path().join("dimensions/minecraft/overworld/region")).unwrap();
        assert_eq!(visit(), first);
    }

    pub(in crate::game) fn copy_folder(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_folder(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    #[test]
    fn save_all_flush_reports_unsaved_chunks_until_the_region_recovers() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-flush-{}", Uuid::new_v4())));
        let mut game = open_as_configured(flat(&dir.0, false), MobRegistry::vanilla());
        load(&mut game, ORIGIN);
        let pos = BlockPos::new(3, -50, 3);
        game.world.set_block(pos, block::GLASS);
        let region = dir
            .0
            .join("dimensions/minecraft/overworld/region/r.0.0.mca");
        fs::create_dir_all(&region).unwrap();
        let run = |game: &mut Game, command| {
            crate::test_log::capture(|| super::super::commands::console(game, command))
        };
        assert!(run(&mut game, "save-all").contains("Saved the game"));
        let log = run(&mut game, "save-all flush");
        assert!(log.contains("An unexpected error occurred"), "{log}");
        assert!(!log.contains("Saved the game"), "{log}");

        use crate::game::management::{Action, CallError, METHODS};
        let method = METHODS.iter().find(|m| m.name == "server/save").unwrap();
        let Action::Call(save) = method.action else {
            unreachable!()
        };
        assert_eq!(save(&mut game, &true.into()), Err(CallError::Internal));
        fs::remove_dir(region).unwrap();
        assert_eq!(save(&mut game, &true.into()).unwrap(), true);
        assert!(run(&mut game, "save-all flush").contains("Saved the game"));
        game.shutdown();
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        assert_eq!(game.world.block(pos), block::GLASS);
        game.shutdown();
    }

    /// `save-all flush` answers once its save is on disk. The world's
    /// folder is copied while the server is still up, which is what a kill
    /// at that moment would leave, and the copy holds every chunk, the
    /// entities, the player and the level's files of that save.
    #[test]
    fn save_all_flush_answers_once_its_save_is_on_disk() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-flush-{}", Uuid::new_v4())));
        let mut game = open_game_on_threads(&dir.0);
        // More chunks than a paced save hands over in a tick.
        let positions: Vec<_> = (0..12).map(|x| ChunkPos { x, z: 0 }).collect();
        for &pos in &positions {
            load(&mut game, pos);
        }
        let (out, _packets) = crate::net::play_channel();
        let uuid = Uuid::new_v4();
        assert!(game.shared.admin.write().unwrap().op(uuid, "Saver".into()));
        game.join(
            super::super::Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: "Saver".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );
        let glass = |pos: ChunkPos| BlockPos::new(pos.x * 16 + 3, -50, 3);
        for &pos in &positions {
            game.world.set_block(glass(pos), block::GLASS);
        }
        super::super::commands::execute(&mut game, 0, "summon pig 0.5 -60 0.5 {NoAI:1b}");
        game.world.set_day_time(4321);

        super::super::commands::execute(&mut game, 0, "save-all flush");
        let killed = TestWorld(dir.0.with_extension("killed"));
        copy_folder(&dir.0, &killed.0);
        game.shutdown_entities();
        game.world.shutdown();

        let mut game = open_game_on_threads(&killed.0);
        for &pos in &positions {
            load(&mut game, pos);
            assert_eq!(game.world.block(glass(pos)), block::GLASS, "{pos:?}");
        }
        assert_eq!(game.entities.mob_slots().count(), 1);
        assert_eq!(game.world.day_time(), 4321);
        let player = glowberry_anvil::PlayerData::read(&killed.0, uuid.as_u128());
        assert!(player.unwrap().is_some(), "the player's file");
        game.world.shutdown();
    }

    #[test]
    fn cows_breed_after_three_seconds_and_spawn_one_experience_orb() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-breed-{}", Uuid::new_v4())));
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
            assert_eq!((parent.age, parent.goals.in_love()), (5999, 0));
        }
        assert_eq!(game.entities.mob(game.entities.at(2)).goals.in_love(), 541);
        let calf = game.entities.mob(game.entities.at(3));
        assert_eq!(calf.age, -24_000);
        assert_eq!(
            calf.ty.variant_name(calf.variant, false),
            Some("minecraft:warm")
        );
        let orb = game.entities.orb(game.entities.at(4));
        assert_eq!(orb.count, 1);
        assert!((1..=7).contains(&orb.points));
        game.world.shutdown();
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[allow(unsafe_code)]
    pub(in crate::game) fn heap_bytes() -> usize {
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

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    pub(in crate::game) fn benchmark_phase(
        game: &mut Game,
        mut prepare: impl FnMut(&mut Game, usize),
    ) -> (f64, u128, u128) {
        const SAMPLES: usize = 300;
        let tick = |game: &mut Game| {
            game.tick_entities();
            game.sync_entities();
            game.sweep_entities();
        };
        for i in 0..100 {
            prepare(game, i);
            tick(game);
        }
        let mut ns = [0_u128; SAMPLES];
        for (i, sample) in ns.iter_mut().enumerate() {
            prepare(game, i + 100);
            let start = Instant::now();
            tick(game);
            *sample = start.elapsed().as_nanos();
        }
        ns.sort_unstable();
        (
            ns.iter().sum::<u128>() as f64 / SAMPLES as f64,
            ns[SAMPLES * 99 / 100],
            ns[SAMPLES - 1],
        )
    }

    pub(in crate::game) fn join_probe(
        game: &mut Game,
        pos: [f64; 3],
    ) -> crate::net::OutboundReceiver {
        let (out, packets) = crate::net::play_channel();
        game.join(
            super::super::Joining {
                conn: game.players.len() as u64 + 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: Uuid::new_v4(),
                name: "ZombieProbe".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );
        game.players.last_mut().unwrap().position = pos;
        packets
    }

    #[test]
    #[ignore = "release-mode heap and tick benchmark"]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn zombie_benchmark() {
        const MOBS: usize = 1000;
        crate::memory::configure_allocator();
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-zombie-bench-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        game.rng = crate::rng::Rng::seeded(42);
        game.world.set_day_time(18_000);
        for x in -3..3 {
            for z in -3..3 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        join_probe(&mut game, [20.5, -60.0, 0.5]);
        game.players[0].game_mode = super::super::GameMode::Creative;
        let (empty_ns, _, _) = benchmark_phase(&mut game, |_, _| {});
        let before = heap_bytes();
        let origin = |i: usize| {
            [
                (i % 25) as f64 * 0.5 - 6.0,
                -60.0,
                (i / 25) as f64 * 0.5 - 10.0,
            ]
        };
        for i in 0..MOBS {
            game.summon(
                "minecraft:zombie",
                origin(i),
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        }
        let stationary = benchmark_phase(&mut game, |_, _| {});
        let stationary_bytes = heap_bytes().saturating_sub(before);
        for i in 0..MOBS {
            let slot = game.entities.at(i);
            game.entities.mob_mut(slot).no_ai = false;
        }
        let idle = benchmark_phase(&mut game, |_, _| {});
        let idle_bytes = heap_bytes().saturating_sub(before);
        for i in 0..MOBS {
            let slot = game.entities.at(i);
            let mob = game.entities.mob_mut(slot);
            let before = mob.pos;
            mob.pos = origin(i);
            mob.vel = [0.0; 3];
            mob.reset_navigation();
            game.entities.refile(slot, before);
        }
        game.players[0].game_mode = super::super::GameMode::Survival;
        // Move the target across the horde every 50 ticks to keep paths active.
        // The synthetic client sees no chunks and contributes no packet queues.
        let chase = benchmark_phase(&mut game, |game, i| {
            game.players[0].position[0] = if (i / 50).is_multiple_of(2) {
                20.5
            } else {
                -20.5
            };
        });
        let chase_bytes = heap_bytes().saturating_sub(before);
        let paths = game
            .entities
            .mob_slots()
            .filter(|&slot| game.entities.mob(slot).path_layout().is_some())
            .count();
        assert!(paths >= 750, "only {paths} zombies have a path");
        eprintln!(
            "zombie struct {} B; empty {empty_ns:.0} ns/tick; {paths}/{MOBS} live paths at end",
            std::mem::size_of::<crate::entity::mob::Mob>()
        );
        for (name, bytes, (ns, p99, max)) in [
            ("NoAI", stationary_bytes, stationary),
            ("idle", idle_bytes, idle),
            ("chasing", chase_bytes, chase),
        ] {
            eprintln!(
                "{name}: {bytes} B heap, {:.1} B/zombie; {ns:.0} ns/tick mean, {p99} ns p99, {max} ns maximum",
                bytes as f64 / MOBS as f64
            );
        }
        game.world.shutdown();
    }

    #[test]
    fn zombies_choose_visible_survival_targets_and_stop_attacking_in_peaceful() {
        use super::super::GameMode;
        use glowberry_anvil::Difficulty;
        use glowberry_data::block;
        use glowberry_protocol::packets::block::BlockPos;

        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-zombie-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.rng = crate::rng::Rng::seeded(42);
        game.world.set_day_time(18_000);
        game.world.set_difficulty(Difficulty::Normal);
        load(&mut game, ORIGIN);
        join_probe(&mut game, [1.9, -60.0, 0.5]);
        game.players[0].spawn_protection = 0;
        game.players[0].vitals.food = 17;
        game.players[0].game_mode = GameMode::Creative;
        game.summon("minecraft:zombie", [0.5, -60.0, 0.5], Compound::new())
            .unwrap();
        let slot = game.entities.mob_slots().next().unwrap();
        let wall = [BlockPos::new(1, -60, 0), BlockPos::new(1, -59, 0)];
        for _ in 0..30 {
            game.tick_entities();
        }
        assert_eq!(game.entities.mob(slot).goal_target, 0);
        for pos in wall {
            game.world.set_block(pos, block::STONE);
        }
        game.players[0].game_mode = GameMode::Adventure;
        for _ in 0..30 {
            game.tick_entities();
        }
        assert_eq!(game.entities.mob(slot).goal_target, 0);
        assert_eq!(game.players[0].vitals.health, 20.0);
        for pos in wall {
            game.world.set_block(pos, block::AIR);
        }
        for _ in 0..60 {
            game.tick_entities();
            if game.players[0].vitals.health < 20.0 {
                break;
            }
        }
        assert_eq!(game.players[0].vitals.health, 17.0);
        for tick in 1..=20 {
            game.players[0].vitals.tick();
            game.tick_entities();
            let expected = if tick < 20 { 17.0 } else { 14.0 };
            assert_eq!(game.players[0].vitals.health, expected, "tick {tick}");
        }
        game.players[0].inventory.set_slot(
            crate::inventory::ARMOUR.start,
            ItemStack::new(
                ItemId::from_name("minecraft:diamond_helmet").unwrap(),
                1,
                None,
            ),
        );
        for _ in 0..20 {
            game.players[0].vitals.tick();
            game.tick_entities();
        }
        let armoured_health = game.players[0].vitals.health;
        assert!((armoured_health - 11.216).abs() < 1e-5);
        assert_eq!(
            game.players[0]
                .inventory
                .slot(crate::inventory::ARMOUR.start)
                .integer_component("minecraft:damage", Some(0)),
            Some(1),
        );

        game.players[0].position = [6.5, -60.0, 0.5];
        game.world.set_block(BlockPos::new(6, -59, 0), block::STONE);
        for _ in 0..58 {
            game.tick_entities();
        }
        assert_ne!(game.entities.mob(slot).goal_target, 0);
        for _ in 0..6 {
            game.tick_entities();
        }
        assert_eq!(game.entities.mob(slot).goal_target, 0);
        game.world.set_difficulty(Difficulty::Peaceful);
        game.tick_entities();
        game.sweep_entities();
        assert_eq!(game.entities.len(), 0);
        assert_eq!(game.players[0].vitals.health, armoured_health);
        game.world.shutdown();
    }

    #[test]
    #[ignore = "release-mode heap and tick benchmark"]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn farm_mob_benchmark() {
        const MOBS: usize = 1000;
        crate::memory::configure_allocator();
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-mob-bench-{}", Uuid::new_v4())));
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
        let (empty_ns, _, _) = benchmark_phase(&mut game, |_, _| {});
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
        let (idle_ns, idle_p99, idle_max) = benchmark_phase(&mut game, |_, _| {});
        let idle_bytes = heap_bytes().saturating_sub(before);
        for index in 0..MOBS {
            let slot = game.entities.at(index);
            game.entities.mob_mut(slot).no_ai = false;
        }
        let origins: [[f64; 3]; MOBS] =
            std::array::from_fn(|index| game.entities.mob(game.entities.at(index)).pos);
        let (wander_ns, wander_p99, wander_max) = benchmark_phase(&mut game, |_, _| {});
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
    fn arrows_follow_vanilla_water_flight_and_stick_until_support_breaks() {
        use crate::entity::arrow::Arrow;
        use glowberry_data::block;
        use glowberry_protocol::packets::block::BlockPos;

        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-arrow-flight-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        for x in 0..8 {
            for y in 93..99 {
                game.world.set_block(BlockPos::new(x, y, 8), block::WATER);
            }
        }
        let mut arrow = Arrow::new(1, [1.5, 95.0, 8.5], [1.25, 0.0, 0.0]);
        arrow.id = 1;
        let water = game.entities.add_arrow(arrow);
        // The submerged water plot in the 26.4 contact probe gets air drag
        // on launch, then water drag from its second turn.
        let trace = [
            (2.75, 95.0, 1.237500011920929, -0.05),
            (
                3.987500011920929,
                94.95,
                0.7425000366568568,
                -0.0800000011920929,
            ),
            (
                4.730000048577786,
                94.86999999880791,
                0.44550003969669444,
                -0.0980000026226044,
            ),
        ];
        for (x, y, dx, dy) in trace {
            game.tick_arrow(water);
            let arrow = game.entities.arrow(water);
            for (actual, expected) in [
                (arrow.pos[0], x),
                (arrow.pos[1], y),
                (arrow.velocity[0], dx),
                (arrow.velocity[1], dy),
            ] {
                assert!((actual - expected).abs() < 1e-10, "{actual} vs {expected}");
            }
        }

        let mut arrow = Arrow::new(3, [1.5, 95.0, 1.5], [1.25, 0.5, 0.0]);
        arrow.id = 3;
        let air = game.entities.add_arrow(arrow);
        for (x, y) in [
            (2.75, 95.5),
            (3.987500011920929, 95.94500000476837),
            (5.212625035524368, 96.33555001373291),
        ] {
            game.tick_arrow(air);
            let [actual_x, actual_y, _] = game.entities.arrow(air).pos;
            assert!((actual_x - x).abs() < 1e-10);
            assert!((actual_y - y).abs() < 1e-10);
        }

        let wall = BlockPos::new(6, 94, 4);
        game.world.set_block(wall, block::STONE);
        let mut arrow = Arrow::new(2, [1.5, 94.5, 4.5], [1.25, 0.0, 0.0]);
        arrow.id = 2;
        arrow.critical = true;
        let dry = game.entities.add_arrow(arrow);
        for _ in 0..4 {
            game.tick_arrow(dry);
        }
        let arrow = game.entities.arrow(dry);
        assert_eq!(arrow.pos[0], 6.0 - f64::from(0.05_f32));
        assert_eq!(arrow.velocity, [0.0; 3]);
        assert!(arrow.in_ground && !arrow.critical);
        assert_eq!((arrow.shake, arrow.life), (7, 0));
        for _ in 0..7 {
            game.tick_arrow(dry);
        }
        assert_eq!(game.entities.arrow(dry).shake, 0);
        game.world.set_block(wall, block::AIR);
        game.tick_arrow(dry);
        let arrow = game.entities.arrow(dry);
        assert!(!arrow.in_ground);
        assert_eq!(arrow.life, 0);
        game.tick_arrow(dry);
        assert_eq!(game.entities.arrow(dry).velocity, [0.0, -0.05, 0.0]);
        game.world.shutdown();
    }

    #[test]
    fn arrow_damage_and_rejected_impact_match_vanilla() {
        use crate::entity::arrow::Arrow;
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-arrow-impact-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        game.summon(
            "minecraft:pig",
            [3.5, 94.5, 6.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
        let pig = game.entities.at(0);
        for index in 0..2 {
            let mut arrow = Arrow::new(100 + index, [1.5, 95.0, 6.5], [1.25, 0.0, 0.0]);
            arrow.id = 100 + index as i32;
            let slot = game.entities.add_arrow(arrow);
            game.tick_arrow(slot);
            game.tick_arrow(slot);
            let arrow = game.entities.arrow(slot);
            assert_eq!(game.entities.mob(pig).health, 7.0);
            if index == 0 {
                assert!(arrow.removed);
                assert_eq!(game.entities.mob(pig).sync.arrows_stuck, 1);
            } else {
                assert!(!arrow.removed);
                assert!((arrow.velocity[0] - (-0.12251250236034395)).abs() < 1.0e-10);
            }
        }
        game.world.shutdown();
    }

    #[test]
    fn infinity_keeps_ordinary_ammo_and_creative_only_pickup() {
        use crate::entity::arrow::{Pickup, plain_arrow, slowness_arrow};
        use glowberry_protocol::packets::block::{Hand, UseItem};

        let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-bow-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        join_probe(&mut game, [0.5, -60.0, 0.5]);
        game.players[0].awaiting_teleport = None;
        let bow = ItemStack::from_nbt(&Compound::new().with("id", "minecraft:bow").with(
            "components",
            Compound::new().with(
                "minecraft:enchantments",
                Compound::new().with("minecraft:infinity", 1_i32),
            ),
        ))
        .unwrap();
        game.players[0].inventory.set_slot(36, bow);
        let use_bow = |game: &mut Game, held| {
            game.use_equipped_item(
                0,
                UseItem {
                    hand: Hand::Main,
                    sequence: 1,
                    yaw: 0.0,
                    pitch: 0.0,
                },
            );
            game.ticks += held;
            game.release_bow(0);
        };
        use_bow(&mut game, 20);
        assert_eq!(game.entities.len(), 0);
        game.players[0].inventory.set_slot(37, plain_arrow());
        use_bow(&mut game, 2);
        assert_eq!(game.entities.len(), 0);
        use_bow(&mut game, 20);
        let infinite = game.entities.at(0);
        assert!(game.entities.arrow(infinite).critical);
        assert_eq!(game.entities.arrow(infinite).pickup, Pickup::Creative);
        assert_eq!(game.players[0].inventory.slot(37).count(), 1);
        assert_eq!(
            game.players[0]
                .inventory
                .slot(36)
                .integer_component("minecraft:damage", None),
            Some(1)
        );

        game.players[0]
            .inventory
            .set_slot(37, slowness_arrow(true, 1));
        use_bow(&mut game, 20);
        let tipped = game.entities.at(1);
        assert_eq!(game.entities.arrow(tipped).pickup, Pickup::Allowed);
        assert!(game.players[0].inventory.slot(37).is_empty());
        let player_pos = game.players[0].position;
        for slot in [infinite, tipped] {
            let arrow = game.entities.arrow_mut(slot);
            let before = arrow.pos;
            arrow.pos = player_pos;
            arrow.in_ground = true;
            game.entities.refile(slot, before);
        }
        game.pick_up_arrows(0);
        assert!(!game.entities.arrow(infinite).removed);
        assert!(game.entities.arrow(tipped).removed);
        assert_eq!(
            game.players[0].inventory.slot(37).item().name(),
            "minecraft:tipped_arrow"
        );
        game.world.shutdown();
    }

    #[test]
    #[ignore = "release-mode heap and tick benchmark"]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn skeleton_benchmark() {
        const COUNT: usize = 1000;
        crate::memory::configure_allocator();
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-skeleton-bench-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        game.rng = crate::rng::Rng::seeded(42);
        game.world.set_day_time(18_000);
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        for x in -2..2 {
            for z in -2..2 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        join_probe(&mut game, [8.5, -60.0, 0.5]);
        game.players[0].game_mode = super::super::GameMode::Creative;
        benchmark_phase(&mut game, |_, _| {});
        let before = heap_bytes();
        for index in 0..COUNT {
            let pos = [
                (index % 25) as f64 * 0.5 - 6.0,
                -60.0,
                (index / 25) as f64 * 0.5 - 10.0,
            ];
            game.summon("minecraft:skeleton", pos, Compound::new())
                .unwrap();
        }
        let idle = benchmark_phase(&mut game, |_, _| {});
        let idle_bytes = heap_bytes().saturating_sub(before);
        // A dense firing line hits its own ranks. Keep the full workload alive
        // for all samples, including the cost of deflected shots.
        for index in 0..COUNT {
            let slot = game.entities.at(index);
            game.entities.mob_mut(slot).flags = crate::entity::mob::MobFlags::new(true, false);
        }
        let first_arrow = game.next_entity_id;
        game.players[0].game_mode = super::super::GameMode::Survival;
        game.players[0].spawn_protection = 0;
        let fighting = benchmark_phase(&mut game, |game, i| {
            let player = &mut game.players[0];
            player.position[0] = if (i / 80).is_multiple_of(2) {
                8.5
            } else {
                -8.5
            };
            player.vitals.health = 20.0;
            player.vitals.tick();
        });
        let fighting_bytes = heap_bytes().saturating_sub(before);
        let shots = game.next_entity_id - first_arrow;
        assert!(shots >= COUNT as i32, "fired only {shots} arrows");
        assert_eq!(game.entities.mob_slots().count(), COUNT);
        eprintln!(
            "skeleton struct {} B, {shots} arrows fired",
            std::mem::size_of::<crate::entity::mob::Mob>()
        );
        for (name, bytes, (mean, p99, max)) in [
            ("idle", idle_bytes, idle),
            ("fighting", fighting_bytes, fighting),
        ] {
            eprintln!(
                "{name}: {} B heap, {mean:.0} ns/tick mean, {p99} ns p99, {max} ns maximum",
                bytes
            );
        }
        game.world.shutdown();
    }

    #[test]
    #[ignore = "release-mode heap and tick benchmark"]
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn arrow_benchmark() {
        use crate::entity::arrow::Arrow;
        const COUNT: usize = 1000;
        crate::memory::configure_allocator();
        for stuck in [false, true] {
            let dir = TestWorld(
                std::env::temp_dir().join(format!("glowberry-arrow-bench-{}", Uuid::new_v4())),
            );
            let mut game = open_game(&dir.0);
            for x in 0..5 {
                for z in 0..2 {
                    load(&mut game, ChunkPos { x, z });
                }
            }
            benchmark_phase(&mut game, |_, _| {});
            let before = heap_bytes();
            let velocity = if stuck { [0.0; 3] } else { [1.3, 0.5, 0.0] };
            let origin = |index: usize| {
                [
                    (index % 40) as f64 + 0.5,
                    if stuck { -59.95 } else { -40.0 },
                    (index / 40) as f64 + 0.5,
                ]
            };
            for index in 0..COUNT {
                let mut arrow = Arrow::new(index as u128 + 1, origin(index), velocity);
                arrow.id = index as i32 + 1;
                arrow.in_ground = stuck;
                arrow.last_block = stuck.then_some(glowberry_data::block::GRASS_BLOCK);
                game.entities.add_arrow(arrow);
            }
            let (mean, p99, max) = benchmark_phase(&mut game, |game, tick| {
                // Reuse 20-tick flights, resetting outside the timed region.
                if !stuck && tick.is_multiple_of(20) {
                    for index in 0..COUNT {
                        let slot = game.entities.at(index);
                        let arrow = game.entities.arrow_mut(slot);
                        let before = arrow.pos;
                        arrow.pos = origin(index);
                        arrow.velocity = velocity;
                        arrow.flight_ticks = 0;
                        game.entities.refile(slot, before);
                    }
                }
            });
            let bytes = heap_bytes().saturating_sub(before);
            assert_eq!(game.entities.len(), COUNT);
            assert_eq!(game.entities.arrow(game.entities.at(0)).in_ground, stuck);
            let phase = if stuck { "stuck" } else { "flight" };
            eprintln!(
                "arrow struct {} B; {phase}: {bytes} B heap, {mean:.0} ns/tick mean, {p99} ns p99, {max} ns maximum",
                std::mem::size_of::<Arrow>()
            );
            game.world.shutdown();
        }
    }

    #[test]
    fn sunlight_burns_adult_and_baby_zombies_with_exposed_heads() {
        use glowberry_data::block;
        use glowberry_protocol::packets::block::BlockPos;

        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-zombie-sun-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        game.rng = crate::rng::Rng::seeded(42);
        game.world.set_day_time(6000);
        load(&mut game, ORIGIN);
        game.world.set_block(BlockPos::new(8, -58, 0), block::STONE);
        game.world.tick();

        let stationary = Compound::new().with("NoAI", true);
        let equipment = Compound::new().with(
            "head",
            Compound::new()
                .with("id", "minecraft:carved_pumpkin")
                .with("count", 1),
        );
        for (x, data) in [
            (0.5, stationary.clone()),
            (4.5, stationary.clone().with("IsBaby", true)),
            (8.5, stationary.clone()),
            (12.5, stationary.with("equipment", equipment)),
        ] {
            game.summon("minecraft:zombie", [x, -60.0, 0.5], data)
                .unwrap();
        }
        for _ in 0..150 {
            game.tick_entities();
        }
        let result = game
            .entities
            .mob_slots()
            .map(|slot| {
                let mob = game.entities.mob(slot);
                (mob.fire > 0, mob.health < 20.0)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            result,
            [(true, true), (true, true), (false, false), (false, false)]
        );
        game.world.shutdown();
    }

    #[test]
    fn crossing_an_unloaded_chunk_then_restarting_preserves_both_entities() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-entities-{}", Uuid::new_v4())));
        let region_path = overworld_folder(&dir.0);
        let dormant = Compound::new()
            .with("id", "minecraft:wither_skeleton")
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

        let mut game = open_game_on_threads(&dir.0);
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
        game.unload_chunks();
        assert_eq!(game.entities.len(), 0);
        assert!(game.entities.orb_slots().next().is_none());
        game.world.shutdown();

        let mut game = open_game_on_threads(&dir.0);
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

    #[test]
    fn entity_changes_save_without_rewriting_clean_block_regions() {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-entity-clean-{}", Uuid::new_v4())),
        );
        let mut game = open_game_on_threads(&dir.0);
        load(&mut game, ORIGIN);
        game.shutdown();

        let region = crate::world::Dimension::Overworld
            .folder(&dir.0)
            .join("region/r.0.0.mca");
        let bytes_before = fs::read(&region).unwrap();
        let mtime_before = fs::metadata(&region).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));

        let mut game = open_game_on_threads(&dir.0);
        load(&mut game, ORIGIN);
        game.spawn_item(
            [4.5, -59.0, 4.5],
            [0.0, 0.0, 0.0],
            ItemStack::new(ItemId::from_name("minecraft:emerald").unwrap(), 2, None),
            NEVER_PICK_UP,
            None,
        );
        for _ in 0..10 {
            game.world.tick();
            game.tick_dimension();
        }
        game.save_and_flush();
        game.shutdown();

        assert_eq!(
            fs::metadata(&region).unwrap().modified().unwrap(),
            mtime_before
        );
        assert_eq!(fs::read(&region).unwrap(), bytes_before);

        let mut reopened = open_game_on_threads(&dir.0);
        load(&mut reopened, ORIGIN);
        assert_eq!(reopened.entities.len(), 1);
        let slot = reopened.entities.slots().next().unwrap();
        assert_eq!(reopened.entities.item(slot).stack.count(), 2);
        reopened.shutdown();
    }
}
