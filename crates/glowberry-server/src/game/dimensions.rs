//! More than one dimension on the one game thread.
//!
//! The game thread works in one dimension at a time. `Game`'s world,
//! players, entities and pending block changes are that dimension's, and
//! the other open dimensions wait in `Game::parked`. [`Game::enter`] swaps
//! them, so game code never has to ask which dimension it is in: it sees
//! the players and chunks of the dimension being ticked or of the player
//! whose packet is being handled.
//!
//! Only the overworld is always open. The Nether and End open when a player
//! or a command first needs them. They close, threads and all, once they
//! have been empty for a while.

use std::collections::HashMap;

use glowberry_protocol::{
    Clientbound, encode,
    packets::{
        block::{BlockPos, LevelEvent},
        play,
    },
};
use tracing::info;

use super::{ChunkSender, ConnId, Game, Player, entity_chunks::EntityChunkState, survival};
use crate::{
    block::Changes,
    entity::{Entities, mob::navigation::SearchScratch},
    world::{Dimension, View, World, chunk::ChunkPos, vibrations::Cause},
};

/// Ticks a dimension stays open with no players and no chunks: half a
/// minute, so a player stepping back through a portal doesn't restart its
/// threads.
const CLOSE_AFTER_TICKS: u64 = 600;

/// A dimension the game thread isn't working in at the moment.
pub(super) struct Parked {
    pub(super) world: World,
    pub(super) players: Vec<Player>,
    pub(super) entities: Entities,
    entity_chunks: HashMap<ChunkPos, EntityChunkState>,
    changes: Changes,
    bolts: Vec<super::lightning::Bolt>,
    pub(super) pathfinder: SearchScratch,
    pub(super) views_changed: bool,
    pub(super) retire_view: bool,
    /// The tick it was last seen with a player or a chunk.
    last_used: u64,
}

impl Game {
    #[cfg(any(test, feature = "embedded"))]
    pub(super) fn has_worldgen_loans(&self) -> bool {
        self.world.has_worldgen_loans() || self.parked.iter().any(|p| p.world.has_worldgen_loans())
    }

    pub(super) fn open_worlds(&mut self) -> impl Iterator<Item = &mut World> {
        std::iter::once(&mut self.world).chain(self.parked.iter_mut().map(|p| &mut p.world))
    }

    pub(super) fn dimension(&self) -> Dimension {
        self.world.dimension()
    }

    /// Whether a save still has chunks to copy in any dimension.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn is_saving(&self) -> bool {
        self.world.is_saving() || self.parked.iter().any(|p| p.world.is_saving())
    }

    pub(super) fn is_open(&self, dimension: Dimension) -> bool {
        self.dimension() == dimension
            || self.parked.iter().any(|p| p.world.dimension() == dimension)
    }

    /// Makes `dimension` the one the game thread works in, opening it if
    /// it is closed.
    pub(super) fn enter(&mut self, dimension: Dimension) {
        if self.dimension() == dimension {
            return;
        }
        let index = self
            .parked
            .iter()
            .position(|p| p.world.dimension() == dimension)
            .unwrap_or_else(|| {
                // Its last session must have finished writing before this
                // one reads the same region files.
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(index) = self.closing.iter().position(|(d, _)| *d == dimension) {
                    let _ = self.closing.swap_remove(index).1.join();
                }
                let world = self.world.open_dimension(dimension);
                world.difficulty_changed(self.world.difficulty());
                let update_limit = self.shared.config.max_chained_neighbour_updates;
                self.parked.push(Parked {
                    entities: Entities::new(world.mob_registry()),
                    world,
                    players: Vec::new(),
                    entity_chunks: HashMap::new(),
                    changes: Changes::with_update_limit(update_limit),
                    bolts: Vec::new(),
                    pathfinder: SearchScratch::default(),
                    views_changed: false,
                    retire_view: false,
                    last_used: self.ticks,
                });
                self.parked.len() - 1
            });
        let parked = &mut self.parked[index];
        parked.world.blame(self.world.blame(Cause::default()));
        self.world.hand_over(&mut parked.world);
        std::mem::swap(&mut self.world, &mut parked.world);
        std::mem::swap(&mut self.players, &mut parked.players);
        std::mem::swap(&mut self.entities, &mut parked.entities);
        std::mem::swap(&mut self.entity_chunks, &mut parked.entity_chunks);
        std::mem::swap(&mut self.changes, &mut parked.changes);
        std::mem::swap(&mut self.bolts, &mut parked.bolts);
        std::mem::swap(&mut self.pathfinder, &mut parked.pathfinder);
        std::mem::swap(&mut self.views_changed, &mut parked.views_changed);
        std::mem::swap(&mut self.retire_view, &mut parked.retire_view);
    }

    /// Forced chunks tick from the start, without a player to open their
    /// dimension.
    pub(super) fn open_forced_dimensions(&mut self) {
        for &dimension in &self.levels[1..] {
            if self.world.has_forced_chunks(dimension) {
                self.enter(dimension);
                self.enter(Dimension::Overworld);
            }
        }
    }

    /// Enters the dimension a connection's player is in and returns their
    /// index there.
    pub(super) fn locate(&mut self, conn: ConnId) -> Option<usize> {
        let here = |players: &[Player]| players.iter().position(|p| p.conn == conn);
        if let Some(index) = here(&self.players) {
            return Some(index);
        }
        let dimension = self
            .parked
            .iter()
            .find(|parked| here(&parked.players).is_some())?
            .world
            .dimension();
        self.enter(dimension);
        here(&self.players)
    }

    /// Shared maps send one patch per viewer after all dimensions tick.
    pub(super) fn finish_maps(&mut self) {
        let players = &self.players;
        let parked = &self.parked;
        self.world.maps().finish_tick(|entity, packet| {
            if let Some(player) = players
                .iter()
                .chain(parked.iter().flat_map(|p| &p.players))
                .find(|p| p.entity_id == entity)
            {
                player.send(&packet);
            }
        });
    }

    /// Every player online, whichever dimension they are in.
    pub(super) fn all_players(&self) -> impl Iterator<Item = &Player> {
        self.entity_sets().flat_map(|(_, players, _)| players)
    }

    /// A selector can inspect every open dimension without swapping worlds.
    pub(super) fn entity_sets(&self) -> impl Iterator<Item = (Dimension, &[Player], &Entities)> {
        std::iter::once((self.dimension(), self.players.as_slice(), &self.entities)).chain(
            self.parked.iter().map(|parked| {
                (
                    parked.world.dimension(),
                    parked.players.as_slice(),
                    &parked.entities,
                )
            }),
        )
    }

    pub(super) fn entity_worlds(&self) -> impl Iterator<Item = (&World, &Entities)> {
        std::iter::once((&self.world, &self.entities))
            .chain(self.parked.iter().map(|p| (&p.world, &p.entities)))
    }

    pub(super) fn ridden_pearls(&self, owner: Option<u128>) -> Vec<(Dimension, i32)> {
        let mut roots = Vec::new();
        for (dimension, _, entities) in self.entity_sets() {
            if entities.links.has_root_riders() {
                for pearl in entities.player_pearls() {
                    if owner.is_none_or(|id| id == pearl.owner)
                        && entities.links.riders(pearl.id).next().is_some()
                    {
                        roots.push((dimension, pearl.id));
                    }
                }
            }
        }
        roots
    }

    pub(super) fn discard_pearls(&mut self, owner: u128) {
        let here = self.dimension();
        for (dimension, id) in self.ridden_pearls(Some(owner)) {
            self.enter(dimension);
            self.release_root(self.entities.by_id(id).expect("live pearl"));
        }
        self.enter(here);
        self.views_changed |= self.entities.discard_pearls(owner);
        for parked in &mut self.parked {
            parked.views_changed |= parked.entities.discard_pearls(owner);
        }
    }

    pub(super) fn all_players_mut(&mut self) -> impl Iterator<Item = &mut Player> {
        self.players.iter_mut().chain(
            self.parked
                .iter_mut()
                .flat_map(|parked| &mut parked.players),
        )
    }

    pub(super) fn online(&self) -> usize {
        self.all_players().count()
    }

    /// Tells the network side who is playing.
    pub(super) fn publish_players(&self) {
        let online = &self.shared.online;
        online.store(self.online(), std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let listed = self.all_players().map(|p| {
                let listed = p.client.listed;
                listed.then(|| (p.uuid, p.name.as_str().into()))
            });
            *self
                .shared
                .listed
                .write()
                .expect("player list lock poisoned") = listed.collect();
        }
    }

    /// Sends a packet to the players in one dimension.
    pub(super) fn broadcast_in<P: Clientbound>(&self, dimension: Dimension, packet: &P) {
        let players = if self.dimension() == dimension {
            &self.players
        } else {
            match self
                .parked
                .iter()
                .find(|p| p.world.dimension() == dimension)
            {
                Some(parked) => &parked.players,
                None => return,
            }
        };
        let body = encode(packet);
        players.iter().for_each(|p| p.send_bytes(body.clone()));
    }

    /// Global level sounds come from at most 32 blocks away, or right at
    /// the listener if they are in another dimension.
    pub(super) fn send_global_level_event(&self, event: LevelEvent) {
        let centre = [event.pos.x, event.pos.y, event.pos.z].map(|axis| f64::from(axis) + 0.5);
        let nearby = encode(&event);
        let here = self.dimension();
        for (dimension, players) in std::iter::once((here, &self.players)).chain(
            self.parked
                .iter()
                .map(|parked| (parked.world.dimension(), &parked.players)),
        ) {
            for player in players {
                if let Some(pos) = global_event_position(centre, player.position, dimension == here)
                {
                    player.send(&LevelEvent { pos, ..event });
                } else {
                    player.send_bytes(nearby.clone());
                }
            }
        }
    }

    /// Loaded chunks and live entities over every open dimension, for the
    /// status line.
    pub(super) fn totals(&self) -> (usize, usize) {
        self.parked.iter().fold(
            (self.world.loaded_chunks(), self.entities.len()),
            |(chunks, entities), parked| {
                (
                    chunks + parked.world.loaded_chunks(),
                    entities + parked.entities.len(),
                )
            },
        )
    }

    /// Tells every open dimension's generator about a change of difficulty.
    pub(super) fn difficulty_changed(&self) {
        let difficulty = self.world.difficulty();
        for parked in &self.parked {
            parked.world.difficulty_changed(difficulty);
        }
    }

    pub(super) fn close_idle_dimensions(&mut self) {
        self.close_dimensions_empty_for(CLOSE_AFTER_TICKS);
    }

    /// Closes the dimensions, other than the overworld, that have been
    /// empty for `wait` ticks: an empty dimension should cost nothing. Their
    /// last writes finish on a thread of their own.
    pub(super) fn close_dimensions_empty_for(&mut self, wait: u64) {
        #[cfg(not(target_arch = "wasm32"))]
        self.closing.retain(|(_, thread)| !thread.is_finished());
        let ticks = self.ticks;
        let mut index = 0;
        while index < self.parked.len() {
            let parked = &mut self.parked[index];
            let dimension = parked.world.dimension();
            let in_use = !parked.players.is_empty()
                || !parked.world.is_idle()
                || !parked.entities.is_empty()
                // Removals to write, or copies that have to wait for another
                // dimension's write.
                || !parked.entity_chunks.is_empty()
                || !parked.world.homes().is_settled()
                || dimension == Dimension::Overworld
                || self.later.iter().any(|command| command.is_in(dimension));
            if in_use {
                parked.last_used = ticks;
            }
            if in_use || ticks - parked.last_used < wait {
                index += 1;
                continue;
            }
            let parked = self.parked.swap_remove(index);
            // No more ticks here to discard unloaded traders. Their saved
            // offers can resume without spending a roll in the meantime.
            self.trade_draws.retain(|draw| draw.dimension != dimension);
            info!(dimension = dimension.id(), "closing an empty dimension");
            #[cfg(any(test, feature = "embedded"))]
            if parked.world.is_embedded() {
                parked.world.shutdown();
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let thread = std::thread::Builder::new()
                    .name("dimension-close".into())
                    .spawn(move || {
                        parked.world.shutdown();
                        crate::memory::trim();
                    })
                    .expect("spawning a thread to close a dimension");
                self.closing.push((dimension, thread));
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn finish_pending_saves(self) {
        for parked in self.parked {
            parked.world.finish_pending_save();
        }
        for (_, thread) in self.closing {
            let _ = thread.join();
        }
        self.world.finish_pending_save();
    }

    /// Saves every dimension and waits for the writes, the overworld last:
    /// its IO thread also keeps `level.dat` and the player files.
    pub(super) fn shutdown(mut self) {
        if self.guest.is_some() {
            self.guest_server_stopping();
        }
        self.leave_pearl_riders(None);
        for &dimension in self.levels {
            if self.is_open(dimension) {
                self.enter(dimension);
                for index in 0..self.players.len() {
                    self.wake_without_progress(index);
                    self.return_menu_items(index);
                    self.settle_now(index);
                }
                self.flush_scores();
                self.save_players();
            }
        }
        // A player's pearls may be in an earlier dimension. Snapshot all
        // players before any dimension releases its entity pools.
        for &dimension in self.levels {
            if self.is_open(dimension) {
                self.enter(dimension);
                self.shutdown_entities();
            }
        }
        self.enter(Dimension::Overworld);
        self.entities_saved();
        self.flush_dimensions();
        self.drop_left_copies();
        for parked in self.parked.drain(..) {
            parked.world.shutdown();
        }
        #[cfg(not(target_arch = "wasm32"))]
        for (_, thread) in self.closing.drain(..) {
            let _ = thread.join();
        }
        self.world.shutdown();
    }

    /// Moves player `index` to `position` in another dimension, as vanilla
    /// does for a portal or a teleport across dimensions. Returns their
    /// index there, and leaves the game thread working there. Pass no rotation
    /// to retain the client's current view, including any turns since its last packet.
    pub(super) fn change_dimension(
        &mut self,
        index: usize,
        dimension: Dimension,
        position: [f64; 3],
        rotation: impl Into<Option<[f32; 2]>>,
        keep_velocity: bool,
    ) -> usize {
        let from = self.dimension();
        let index =
            self.transfer_player(index, dimension, position, rotation.into(), keep_velocity);
        self.transfer_observers(from);
        index
    }

    /// After a player or passenger tree crosses, move their viewers to
    /// the destination and put each viewer back on their own camera.
    pub(super) fn transfer_observers(&mut self, from: Dimension) {
        let to = self.dimension();
        let Some(source) = self.parked.iter().find(|d| d.world.dimension() == from) else {
            return;
        };
        let observers: smallvec::SmallVec<[_; 2]> = source
            .players
            .iter()
            .filter_map(|p| Some((p.conn, self.camera_pose(p.camera?)?)))
            .collect();
        for (conn, (pos, rot)) in observers {
            self.enter(from);
            if let Some(viewer) = self.players.iter().position(|p| p.conn == conn) {
                let viewer = self.transfer_player(viewer, to, pos, Some(rot), false);
                self.restore_camera(viewer);
            } else {
                self.enter(to);
            }
        }
    }

    fn transfer_player(
        &mut self,
        index: usize,
        dimension: Dimension,
        position: [f64; 3],
        rotation: Option<[f32; 2]>,
        keep_velocity: bool,
    ) -> usize {
        let from = self.dimension();
        let origin = self.players[index].position;
        let mut player = self.take_player(index, dimension);
        player.credits_pending = false;
        player.changing_dimension = true;
        let level = self.commands.permission(&self.shared, player.uuid);
        player.send(&play::Respawn {
            spawn: self.spawn_info_for(&player),
            data_to_keep: play::Respawn::KEEP_ALL_DATA,
        });
        player.send(&play::ChangeDifficulty {
            difficulty: self.world.difficulty() as u8,
            locked: self.world.difficulty_locked(),
        });
        player.send(&play::EntityEvent {
            entity_id: player.entity_id,
            event: 24 + level,
        });

        // The client starts its world afresh: no chunks, no entities.
        player.tracking.clear();
        player.remove_untracked_bars();
        player.digging = survival::Digging::default();
        player.position = position;
        player.wind_origin = None;
        player.last_tick_position = position;
        if !keep_velocity {
            player.motion.reset_for_respawn();
            player.known_movement = [0.0; 3];
        }
        player.moved = false;
        player.stream = None;
        let mut flags = if keep_velocity {
            play::PlayerPosition::KEEP_VELOCITY
        } else {
            0
        };
        let angles = if let Some(rotation) = rotation {
            [player.yaw, player.pitch] = rotation;
            rotation
        } else {
            flags |= play::PlayerPosition::KEEP_ROTATION;
            [0.0; 2]
        };
        player.send_teleport(position, angles, flags);
        player.send(&player.abilities());

        self.send_level_info(&player);
        let center = ChunkPos::containing(position[0], position[2]);
        player.view = View {
            center,
            ..player.view
        };
        player.send(&play::SetChunkCacheCenter {
            x: center.x,
            z: center.z,
        });
        player.chunks = ChunkSender::new(player.view);
        player.request_area = true;
        let Player { inventory, out, .. } = &mut player;
        inventory.send_all(&mut Player::sink(out));
        player.send(&glowberry_protocol::packets::inventory::SetHeldSlot(
            player.inventory.selected() as i32,
        ));
        player.sent_vitals = None;
        player.sync_experience();

        let index = self.add_player(player);
        self.dimension_criteria(index, from, origin);
        index
    }

    /// Joins and dimension transfers change both the chunk views and the
    /// number of players needed to skip the night.
    pub(super) fn add_player(&mut self, player: Player) -> usize {
        let active = player.game_mode != play::GameMode::Spectator;
        self.players.push(player);
        if self.tick_chart.is_some() {
            self.refresh_debug_events();
        }
        if active {
            self.sleep_progress(false);
        }
        self.views_changed = true;
        self.players.len() - 1
    }

    pub(super) fn remove_player(&mut self, index: usize, was_sleeping: bool) -> Player {
        self.forget_waypoints(index);
        self.release_leads(self.players[index].entity_id);
        self.cut_line(index);
        self.remove_peers(index, false);
        let player = self.players.remove(index);
        self.world
            .sign_editors
            .retain(|_, (id, _)| *id != player.entity_id);
        self.views_changed = true;
        if player.game_mode != play::GameMode::Spectator {
            self.sleep_progress(was_sleeping);
        }
        player
    }

    /// Takes player `index` out of this dimension and enters `dimension`,
    /// where the caller adds them.
    pub(super) fn take_player(&mut self, index: usize, dimension: Dimension) -> Player {
        debug_assert_ne!(dimension, self.dimension());
        let was_sleeping = self.players[index].sleep.bed.is_some();
        self.leave_bed(index);
        self.close_open_container(index, false);
        self.throw_from_inventory(index);
        self.cancel_bow(index);
        self.dismount(index);
        self.players[index].waiting_chest = None;
        self.players[index].camera = None;
        let player = self.remove_player(index, was_sleeping);
        self.reset_debug_view(player.conn);
        self.enter(dimension);
        player
    }

    pub(super) fn send_weather(&self, player: &Player) {
        if self.world.rain_falling() {
            player.send(&play::GameEvent {
                kind: play::GameEventKind::StartRaining,
                param: 0.0,
            });
            player.send(&play::GameEvent {
                kind: play::GameEventKind::RainLevelChange,
                param: self.world.rain_level(),
            });
            player.send(&play::GameEvent {
                kind: play::GameEventKind::ThunderLevelChange,
                param: self.world.thunder_level() * self.world.rain_level(),
            });
        }
    }

    /// What a player is told of a dimension as they arrive in it.
    pub(super) fn send_level_info(&self, player: &Player) {
        player.send_post_effects();
        player.send(&self.world.border().packet);
        self.send_time(player);
        let spawn = self.world.spawn();
        player.send(&play::SetDefaultSpawnPosition {
            dimension: Dimension::Overworld.id(),
            pos: BlockPos::new(spawn.pos[0], spawn.pos[1], spawn.pos[2]),
            yaw: spawn.yaw,
            pitch: spawn.pitch,
        });
        self.send_weather(player);
        player.send(&play::GameEvent {
            kind: play::GameEventKind::LevelChunksLoadStart,
            param: 0.0,
        });
        self.pace.send(player);
    }

    /// Entity state belongs to the player and observers who have their spawn.
    pub(super) fn broadcast_player(&self, id: i32, body: bytes::Bytes) {
        for viewer in &self.players {
            if viewer.entity_id == id || viewer.peers.contains(&id) {
                viewer.send_bytes(body.clone());
            }
        }
    }

    /// The connection still owns the death screen and can respawn.
    pub(super) fn remove_body(&mut self, index: usize) {
        self.unseat_body(index);
        let entity_id = self.players[index].entity_id;
        let puff = encode(&play::EntityEvent {
            entity_id,
            event: 60,
        });
        for viewer in &self.players {
            if viewer.peers.contains(&entity_id) {
                viewer.send_bytes(puff.clone());
            }
        }
        self.unpair_player(index);
        let player = &mut self.players[index];
        if !player.tracking.is_empty() {
            let gone: Vec<_> = player.tracking.drain().collect();
            player.send(&play::RemoveEntities(&gone));
            player.remove_untracked_bars();
        }
    }

    pub(super) fn unpair_player(&mut self, index: usize) {
        self.remove_peers(index, true);
    }

    fn remove_peers(&mut self, index: usize, refresh_links: bool) {
        let id = self.players[index].entity_id;
        let player = &mut self.players[index];
        if (player.credits_pending || player.body_gone()) && !player.peers.is_empty() {
            player.send(&play::RemoveEntities(
                &player.peers.iter().copied().collect::<Vec<_>>(),
            ));
        }
        player.peers.clear();
        player.stream = None;
        player.chunks.peer_view = None;
        let mut gone = None;
        for viewer in &mut self.players {
            viewer.chunks.peer_view = None;
            viewer.forget_peer(refresh_links.then_some(&self.entities), id, &mut gone);
        }
    }

    /// Check both directions even when nobody moved. Chunk delivery, a view
    /// change or room in the outbound queue can reveal a stationary player.
    pub(super) fn sync_peers(&mut self) {
        let percentage = self.shared.config.entity_broadcast_range.get();
        // One changed player can reveal a stationary peer in either direction.
        // With stable views only movement and periodic corrections need a scan.
        let mut refresh = false;
        let count = self.players.len();
        let mut all_paired = count > 1;
        let mut range = super::items::broadcast_range(super::items::PLAYER_RANGE, percentage);
        let (mut min_x, mut min_z) = (f64::INFINITY, f64::INFINITY);
        let (mut max_x, mut max_z) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for player in &mut self.players {
            if player.credits_pending {
                all_paired = false;
                continue;
            }
            let [x, _, z] = player.position;
            // A seat empties immediately. While frozen, even a world step
            // can precede the rider confirming the exit teleport.
            let was_mounted = player.chunks.peer_view.is_some_and(|view| view.3);
            let mounted = if self.pace.frozen()
                && player.game_mode == play::GameMode::Spectator
                && player.controls.vehicle == 0
            {
                was_mounted && player.awaiting_teleport.is_some()
            } else if self.pace.is_still() {
                was_mounted
            } else {
                player.controls.vehicle != 0
            };
            let view = ([x, z], player.view.radius, percentage, mounted);
            let previous = player.chunks.peer_view.replace(view);
            // A hidden player can reappear on a teleport even when the
            // destination has the same horizontal coordinates.
            refresh |= previous != Some(view) || player.moved;
            if all_paired {
                all_paired = player.peers.len() + 1 == count
                    && previous.is_some_and(|([px, pz], _, _, was_mounted)| {
                        was_mounted == mounted
                            && ChunkPos::containing(px, pz) == ChunkPos::containing(x, z)
                    });
                range = range.min(f64::from(player.view.radius * 16));
                min_x = min_x.min(x);
                min_z = min_z.min(z);
                max_x = max_x.max(x);
                max_z = max_z.max(z);
            }
        }
        // A change to sent chunks invalidates peer_view. If everyone stayed
        // in their chunk, only distance can break an existing pairing. The
        // diagonal bounds every pair, even when the corners are unoccupied.
        let together =
            all_paired && (max_x - min_x).powi(2) + (max_z - min_z).powi(2) <= range.powi(2);
        for i in 0..self.players.len() {
            let (before, rest) = self.players.split_at_mut(i);
            let (player, after) = rest.split_first_mut().unwrap();
            if player.credits_pending || player.body_gone() {
                continue;
            }
            if together || !refresh {
                if player.stream.is_some() {
                    for packet in player.peer_updates().into_iter().flatten() {
                        for viewer in before.iter().chain(after.iter()) {
                            if together || viewer.peers.contains(&player.entity_id) {
                                viewer.send_bytes(packet.clone());
                            }
                        }
                    }
                }
                self.sync_hit_motion(i);
                continue;
            }
            let id = player.entity_id;
            let [x, _, z] = player.position;
            let chunk = ChunkPos::containing(x, z);
            let base = player
                .stream
                .as_ref()
                .map_or(player.position, |s| s.spawn_position(player.position));
            let mut updates = None;
            let mut pairing = None;
            let mut gone = None;
            for viewer in before.iter_mut().chain(after) {
                if viewer.credits_pending || viewer.body_gone() {
                    continue;
                }
                if !viewer.can_track_peer(player, chunk, percentage) {
                    viewer.forget_peer(Some(&self.entities), id, &mut gone);
                    continue;
                }
                if !viewer.peers.contains(&id) {
                    if !viewer.out.can_send_bulk() {
                        viewer.chunks.peer_view = None;
                        continue;
                    }
                    let packets = pairing.get_or_insert_with(|| {
                        player.pairing_packets(self.player_entity_type, base)
                    });
                    viewer.peers.insert(id);
                    let links = super::leads::link_packets(&self.entities, viewer, id);
                    viewer.out.bundle(packets, &links);
                    if viewer.camera == Some(id) {
                        viewer.send(&play::SetCamera(id));
                    }
                }
                let packets = updates.get_or_insert_with(|| {
                    if player.stream.is_none() {
                        player.start_stream();
                        [None, None, None]
                    } else {
                        player.peer_updates()
                    }
                });
                for packet in packets.iter().flatten() {
                    viewer.send_bytes(packet.clone());
                }
            }
            self.sync_hit_motion(i);
            if updates.is_none() {
                self.players[i].stream = None;
                self.players[i].moved = false;
            }
        }
    }
}

impl Player {
    pub(super) fn body_gone(&self) -> bool {
        self.death_ticks == 20
    }

    pub(super) fn can_track_peer(&self, player: &Player, chunk: ChunkPos, percentage: u16) -> bool {
        super::items::in_range(
            self,
            player.position,
            super::items::PLAYER_RANGE,
            percentage,
        ) && self.chunks.sent.contains(&chunk)
            && (player.game_mode != play::GameMode::Spectator
                || self.game_mode == play::GameMode::Spectator && player.camera.is_none()
                // A distant peer can force a full scan during a frozen dismount.
                // Never pair a new viewer during the wait.
                || player.controls.vehicle == 0
                    && player.chunks.peer_view.is_some_and(|view| view.3)
                    && self.peers.contains(&player.entity_id))
    }

    fn forget_peer(
        &mut self,
        entities: Option<&Entities>,
        id: i32,
        gone: &mut Option<bytes::Bytes>,
    ) {
        if self.peers.remove(&id) {
            // On disconnect leads are already released and the mount's
            // tracking pass will report the remaining riders.
            if let Some(entities) = entities {
                super::leads::pair_links(entities, self, id);
            }
            self.send_bytes(
                gone.get_or_insert_with(|| encode(&play::RemoveEntities(&[id])))
                    .clone(),
            );
        }
    }

    fn pairing_packets(&self, kind: i32, position: [f64; 3]) -> Vec<bytes::Bytes> {
        let mut packets = vec![encode(&play::AddEntity {
            position,
            ..self.add_entity(kind)
        })];
        packets.extend(self.pairing_data());
        self.changed_attributes(|body| packets.push(body));
        self.effect_attributes(super::effects::AttributeUpdate::Pair, |body| {
            packets.push(body)
        });
        let gear: smallvec::SmallVec<[_; 6]> = self
            .equipment()
            .into_iter()
            .filter(|(_, stack)| !stack.is_empty())
            .collect();
        if !gear.is_empty() {
            packets.push(encode(&play::SetEquipment {
                entity_id: self.entity_id,
                slots: &gear,
            }));
        }
        packets
    }
}

// None means the listener can use the original event.
fn global_event_position(
    centre: [f64; 3],
    listener: [f64; 3],
    same_dimension: bool,
) -> Option<BlockPos> {
    let mut at = listener;
    if same_dimension {
        let delta = std::array::from_fn::<_, 3, _>(|axis| centre[axis] - at[axis]);
        let distance_squared = delta.iter().map(|d| d * d).sum::<f64>();
        if distance_squared < 32.0 * 32.0 {
            return None;
        }
        let scale = 32.0 / distance_squared.sqrt();
        for (axis, offset) in at.iter_mut().zip(delta) {
            *axis += offset * scale;
        }
    }
    let [x, y, z] = at.map(|n| n.floor() as i32);
    Some(BlockPos::new(x, y, z))
}

#[cfg(test)]
#[test]
fn end_portal_sound_is_clamped_to_thirty_two_blocks() {
    let centre = [0.5, 64.5, 0.5];
    assert_eq!(
        global_event_position(centre, [32.49, 64.5, 0.5], true),
        None
    );
    assert_eq!(
        global_event_position(centre, [32.5, 64.5, 0.5], true),
        Some(BlockPos::new(0, 64, 0))
    );
    assert_eq!(
        global_event_position(centre, [100.5, 64.5, 0.5], true),
        Some(BlockPos::new(68, 64, 0))
    );
    assert_eq!(
        global_event_position(centre, [100.5, 64.5, 0.5], false),
        Some(BlockPos::new(100, 64, 0))
    );
}
