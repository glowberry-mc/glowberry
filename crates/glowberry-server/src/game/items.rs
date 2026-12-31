//! Item entities on the game thread: spawning, picking up, and telling
//! players about them. Each update is encoded once and cloned to every
//! viewer.

use bytes::Bytes;
use glowberry_data::Aabb;
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::play::{self, EntityData},
};
use uuid::Uuid;

use super::Game;
use crate::{
    entity::{
        ARROWS, BOBBERS, CLOUDS, CRYSTALS, EYES, Entities, FALLING_BLOCKS, FIREBALLS, ICE_BALLS,
        ITEMS, LARGE_FIREBALLS, ORBS, PROPS, Slot, TNT, WIND_CHARGES,
        item::{DroppedItem, HALF_WIDTH, THROWN_DELAY},
        mob::Mob,
        riding::Vehicle,
    },
    rng::Rng,
    world::chunk::ChunkPos,
};

/// Items are tracked to players within 6 chunks, as in vanilla.
/// Positions closer than this to what viewers have aren't worth sending.
pub(super) const MIN_MOVE_SQ: f64 = 7.629_394_5e-6;

mod tracking;

fn drop_heading(rng: &mut Rng) -> [f32; 2] {
    let angle = rng.next_f32() * std::f32::consts::TAU;
    [angle.cos(), angle.sin()]
}

fn toss_velocity(rng: &mut Rng, yaw: f32, pitch: f32) -> [f64; 3] {
    let (sin_pitch, cos_pitch) = pitch.to_radians().sin_cos();
    let (sin_yaw, cos_yaw) = yaw.to_radians().sin_cos();
    let forward = [-sin_yaw * cos_pitch, -sin_pitch, cos_yaw * cos_pitch];
    let [x, z] = drop_heading(rng);
    let spread = 0.02 * rng.next_f32();
    let lift = (rng.next_f32() - rng.next_f32()) * 0.1;
    let [vx, vy, vz] = forward.map(|axis| axis * 0.3);
    [vx + x * spread, vy + 0.1 + lift, vz + z * spread].map(f64::from)
}

impl Game {
    pub(super) fn tick_item(&mut self, slot: Slot) {
        let before = self.entities.item(slot).pos;
        if let Some(drift) = self.entities.move_item(slot, &self.world, &mut self.rng) {
            if drift.splashed {
                self.body_splashes(slot);
            }
            self.bubble_particles(drift.bubbles);
            self.item_inside_hopper(slot);
            self.entities.finish_item_tick(slot, drift.moved);
            if self.tick_drop_contact(slot, before) && drift.landed && self.world.listening() {
                // Even a lethal contact lands. A removed item no longer has live bounds.
                self.world.foot_event(
                    &self.rules,
                    glowberry_data::game_event::HIT_GROUND,
                    self.entities.item(slot).pos,
                    before,
                    HALF_WIDTH,
                    false,
                );
            }
        }
    }

    /// Adds an item to the world with vanilla's age and the given delay.
    pub(super) fn spawn_item(
        &mut self,
        pos: [f64; 3],
        vel: [f64; 3],
        stack: ItemStack,
        pickup_delay: i16,
        thrower: Option<u128>,
    ) {
        self.spawn_aged_item(pos, vel, stack, pickup_delay, thrower, 0);
    }

    pub(super) fn spawn_aged_item(
        &mut self,
        pos: [f64; 3],
        vel: [f64; 3],
        stack: ItemStack,
        pickup_delay: i16,
        thrower: Option<u128>,
        age: i16,
    ) {
        if stack.is_empty() {
            return;
        }
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        // A version 4 UUID, as vanilla gives entities.
        let uuid = (u128::from(self.rng.next_u64()) << 64 | u128::from(self.rng.next_u64()))
            & !(0xF000 << 64 | 0xC000 << 48)
            | (0x4000 << 64 | 0x8000 << 48);
        let mut entity = DroppedItem::new(id, uuid, pos, vel, stack, &mut self.rng);
        entity.age = age;
        entity.pickup_delay = pickup_delay;
        entity.thrower = thrower;
        let slot = self.entities.add_item(entity);
        // An immediate pickup can remove the item before the next tracking pass.
        if pickup_delay == 0 {
            self.pair_visible(slot, id, self.shared.config.entity_broadcast_range.get());
        }
    }

    /// A player lets go of a stack: thrown ahead from their eyes, or, when
    /// they die, scattered around them.
    pub(super) fn drop_from_player(&mut self, index: usize, stack: ItemStack, scatter: bool) {
        if stack.is_empty() {
            return;
        }
        let player = &mut self.players[index];
        if !scatter {
            player.statistics.dropped(&stack);
        }
        let eye = player.actor().eye_position();
        let pos = [eye[0], eye[1] - 0.3, eye[2]];
        let (vel, thrower) = if scatter {
            let speed = self.rng.next_f32() * 0.5;
            let [x, z] = drop_heading(&mut self.rng);
            ([f64::from(-z * speed), 0.2, f64::from(x * speed)], None)
        } else {
            (
                toss_velocity(&mut self.rng, player.yaw, player.pitch),
                Some(player.uuid.as_u128()),
            )
        };
        self.spawn_item(pos, vel, stack, THROWN_DELAY, thrower);
    }

    /// Throws whatever a player's inventory let go of this tick.
    pub(super) fn throw_from_inventory(&mut self, index: usize) {
        let thrown = self.players[index].inventory.take_thrown();
        for stack in thrown {
            self.drop_from_player(index, stack, false);
        }
    }

    /// Drops an item from `/give` that didn't fit in the player's inventory:
    /// no pickup delay and reserved for that player, as in vanilla.
    pub(super) fn drop_given_item(&mut self, index: usize, stack: ItemStack) {
        if stack.is_empty() {
            return;
        }
        let player = &self.players[index];
        let eye = player.actor().eye_position();
        let pos = [eye[0], eye[1] - 0.3, eye[2]];
        let uuid = player.uuid.as_u128();
        let vel = toss_velocity(&mut self.rng, player.yaw, player.pitch);
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        let entity_uuid = (u128::from(self.rng.next_u64()) << 64 | u128::from(self.rng.next_u64()))
            & !(0xF000 << 64 | 0xC000 << 48)
            | (0x4000 << 64 | 0x8000 << 48);
        let mut entity = DroppedItem::new(id, entity_uuid, pos, vel, stack, &mut self.rng);
        entity.pickup_delay = 0;
        entity.owner = Some(uuid);
        self.entities.add_item(entity);
    }

    /// A player walking over items picks up what fits.
    pub(super) fn pick_up_items(&mut self, index: usize) {
        let player = &self.players[index];
        if player.vitals.is_dead() || player.game_mode == play::GameMode::Spectator {
            return;
        }
        let b = player.hitbox();
        let area = Aabb {
            min: [b.min[0] - 1.0, b.min[1] - 0.5, b.min[2] - 1.0],
            max: [b.max[0] + 1.0, b.max[1] + 0.5, b.max[2] + 1.0],
        };
        let (collector, uuid) = (player.entity_id, player.uuid.as_u128());
        for slot in self.entities.items_in(&area) {
            let item = self.entities.item(slot);
            if item.pickup_delay != 0 || item.owner.is_some_and(|owner| owner != uuid) {
                continue;
            }
            let count = item.stack.count();
            let left = self.players[index].inventory.add(item.stack.clone());
            if left.count() == count {
                continue;
            }
            let item_id = item.id;
            if let Some(mob) = item
                .thrower
                .and_then(|uuid| self.entities.find_mob_by_uuid(uuid))
            {
                let stack = item.stack.clone();
                self.trigger(
                    index,
                    "minecraft:thrown_item_picked_up_by_player",
                    super::advancements::Event {
                        mob: Some(mob),
                        item: Some(&stack),
                        ..Default::default()
                    },
                );
            }
            if left.is_empty() {
                self.picked_up_mount(item_id);
            }
            // The item flies to the player for everyone who sees it.
            let body = encode(&play::TakeItemEntity {
                item_entity_id: item_id,
                collector_entity_id: collector,
                amount: count,
            });
            for viewer in self
                .players
                .iter()
                .filter(|p| p.tracking.contains(&item_id))
            {
                viewer.send_bytes(body.clone());
            }
            let item = self.entities.item_mut(slot);
            if left.is_empty() {
                // Vanilla awards the stack only on the touch that empties the entity.
                self.players[index].statistics.add(
                    glowberry_data::stat_type::PICKED_UP,
                    item.stack.item().0,
                    count,
                );
                item.removed = true;
            } else {
                item.stack = left;
                item.sync.stack_changed = true;
            }
        }
    }

    // Check the previous turn's section entry before the shot flies further.
    // Shots without a turn still get the check in sync_entities.
    pub(super) fn check_projectile_viewers(&mut self, slot: Slot) {
        let percentage = self.shared.config.entity_broadcast_range.get();
        let id = self.entities.identity(slot).0;
        for player in &mut self.players {
            if player.tracking.contains(&id) && !visible(&self.entities, slot, player, percentage) {
                player.tracking.remove(&id);
                player.send(&play::RemoveEntities(&[id]));
            }
        }
        self.entities.tracking_mut(slot).checked_range();
    }

    /// Pair newly visible entities once, then broadcast their changes.
    pub(super) fn sync_entities(&mut self) {
        let percentage = self.shared.config.entity_broadcast_range.get();
        for index in 0..self.players.len() {
            let mut gone = Vec::new();
            let entities = &self.entities;
            let player_view = &self.players[index];
            for &id in &player_view.tracking {
                if !entities
                    .by_id(id)
                    .is_some_and(|slot| visible(entities, slot, player_view, percentage))
                {
                    gone.push(id);
                }
            }
            if !gone.is_empty() {
                // Pickups and merges can happen after the mount's turn.
                for &id in &gone {
                    if self.entities.links.any_riders()
                        && let Some(slot) = self.entities.by_id(id)
                        && self.entities.removed(slot)
                    {
                        if slot.is_mob() && self.players[index].controls.vehicle == id {
                            self.release_seats(slot);
                        } else {
                            self.release_root(slot);
                        }
                    }
                    self.players[index].tracking.remove(&id);
                }
                let player = &mut self.players[index];
                player.remove_untracked_bars();
                player.send(&play::RemoveEntities(&gone));
            }
        }

        self.sync_seats();
        for index in 0..self.entities.len() {
            let slot = self.entities.at(index);
            if slot.pool() == PROPS && self.entities.prop(slot).command_only() {
                continue;
            }
            let (id, _, [x, _, z]) = self.entities.identity(slot);
            let has_viewers = self.pair_visible(slot, id, percentage);
            // The last step into a waiting chunk still reaches its viewers.
            // After that even periodic movement refreshes stop.
            if slot.is_projectile()
                && !self.entities.tracking(slot).urgent
                && !self.entities.tracking(slot).changed_section()
                && !self.projectile_ticks(ChunkPos::containing(x, z))
            {
                continue;
            }
            match slot.pool() {
                ITEMS => {
                    for body in changes(self.entities.item_mut(slot)) {
                        self.broadcast_entity(id, body);
                    }
                }
                ORBS => self.sync_flight(
                    slot,
                    has_viewers,
                    crate::entity::orb::UPDATE_INTERVAL,
                    false,
                ),
                CRYSTALS | CLOUDS => {
                    self.sync_fixed(slot, has_viewers);
                    if slot.pool() == CLOUDS {
                        self.sync_cloud(slot, has_viewers);
                    }
                }
                crate::entity::FRAMES | crate::entity::PAINTINGS | crate::entity::CUSHIONS => {}
                crate::entity::FANGS | crate::entity::OMINOUS_ITEMS => {
                    self.sync_stationary(slot, has_viewers);
                }
                ARROWS => self.sync_arrow(slot, has_viewers),
                FALLING_BLOCKS => self.sync_flight(
                    slot,
                    has_viewers,
                    crate::entity::falling_block::UPDATE_INTERVAL,
                    self.entities.falling_block(slot).snare
                        == crate::entity::physics::Snare::Powder,
                ),
                crate::entity::BOATS => self.sync_boat(slot, has_viewers),
                crate::entity::CARTS => self.sync_cart(slot, has_viewers),
                TNT => self.sync_tnt(slot, has_viewers),
                FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                    self.sync_fireball(slot, has_viewers)
                }
                BOBBERS => self.sync_flight(
                    slot,
                    has_viewers,
                    crate::entity::bobber::UPDATE_INTERVAL,
                    self.entities.bobber(slot).snare == crate::entity::physics::Snare::Powder,
                ),
                EYES => self.sync_flight(
                    slot,
                    has_viewers,
                    crate::entity::eye::UPDATE_INTERVAL,
                    false,
                ),
                crate::entity::STANDS => self.sync_stand(slot, has_viewers),
                PROPS => self.sync_prop(slot, has_viewers),
                _ => self.sync_mob(slot, has_viewers),
            }
        }
    }

    /// An item or orb can be collected by the rider on its first turn.
    /// Its tracked list precedes the pickup, which removes the mount.
    pub(super) fn picked_up_mount(&mut self, id: i32) {
        if let Some(before) = self.entities.links.previous_seats.remove(&id)
            && self.entities.links.riders(id).ne(before)
        {
            self.send_seats(id);
        }
    }

    /// A nearby mob can be picked up before its first tracking pass.
    pub(super) fn pick_up_passenger(&mut self, mount: Slot, rider: Slot) {
        let id = self.entities.identity(mount).0;
        let mob = self.entities.mob(rider);
        self.pair_visible(
            rider,
            mob.id,
            self.shared.config.entity_broadcast_range.get(),
        );
        self.entities.links.remember_seats(id);
        self.entities.mount(mount, rider);
    }

    pub(super) fn sync_seats(&mut self) {
        let percentage = self.shared.config.entity_broadcast_range.get();
        for (id, before) in std::mem::take(&mut self.entities.links.previous_seats) {
            if !self
                .entities
                .by_id(id)
                .is_some_and(|slot| !self.entities.removed(slot))
                || self.entities.links.riders(id).eq(before)
            {
                continue;
            }
            // Pairing a new passenger carries its own full list, before the
            // mount's tracked change and any motion on this tick.
            let riders: smallvec::SmallVec<[_; 2]> = self.entities.links.riders(id).collect();
            for rider in riders {
                if let Some(slot) = self.entities.by_id(rider)
                    && !self.entities.removed(slot)
                {
                    self.pair_visible(slot, rider, percentage);
                }
            }
            self.send_seats(id);
        }
    }

    pub(super) fn pair_visible(&mut self, slot: Slot, id: i32, percentage: u16) -> bool {
        let mut pairing_packets = None;
        let kinds = [self.item_entity_type, self.orb_entity_type];
        let entities = &self.entities;
        let (_, _, [x, _, z]) = entities.identity(slot);
        let mut has_viewers = false;
        for player in &mut self.players {
            if player.tracking.contains(&id) {
                has_viewers = true;
                continue;
            }
            // Even a rider's extended range stops at the viewer's radius.
            // Skip the sent chunk lookup for distant players.
            let [px, _, pz] = player.position;
            let radius = f64::from(player.view.radius * 16);
            if (x - px).powi(2) + (z - pz).powi(2) > radius.powi(2) {
                continue;
            }
            if visible(entities, slot, player, percentage)
                && player.out.can_send_bulk()
                && !player.body_gone()
            {
                has_viewers = true;
                player.tracking.insert(id);
                if slot.is_mob() && entities.mob(slot).ty.hooks.boss_bar.is_some() {
                    player.bossbars.push((id, entities.mob(slot).uuid));
                }
                let packets = pairing_packets
                    .get_or_insert_with(|| super::edits::introduce(entities, slot, kinds));
                let links = if Vehicle::of(slot).is_some_and(|v| {
                    !matches!(v, Vehicle::Root(_)) || entities.links.has_root_riders()
                }) {
                    super::leads::link_packets(entities, player, id)
                } else {
                    Default::default()
                };
                player.out.bundle(packets, &links);
                if let Some(camera) = player.camera
                    && entities.tracking_id(camera) == id
                {
                    player.send(&play::SetCamera(camera));
                }
                if slot.pool() == crate::entity::CARTS
                    && self.commands.permission(&self.shared, player.uuid) >= 2
                    && let Some(orders) = super::carts::orders(entities.cart(slot))
                {
                    player.send_bytes(orders);
                }
            }
        }
        has_viewers
    }

    pub(super) fn broadcast_entity(&self, id: i32, body: Bytes) {
        for viewer in self.players.iter().filter(|p| p.tracking.contains(&id)) {
            viewer.send_bytes(body.clone());
        }
    }

    pub(super) fn sweep_entities(&mut self) {
        // A mob that was killed leaves its pieces as its body is removed.
        let mut pieces = Vec::new();
        let mut mounts = Vec::new();
        for index in 0..self.entities.len() {
            let slot = self.entities.at(index);
            if !Entities::is_mob(slot) {
                if self.entities.links.has_root_riders() && self.entities.removed(slot) {
                    self.release_root(slot);
                }
                continue;
            }
            let mob = self.entities.mob(slot);
            if mob.health > 0.0 || mob.death_ticks < 20 {
                continue;
            }
            if mob.vehicle != 0 && !mounts.contains(&mob.vehicle) {
                mounts.push(mob.vehicle);
            }
            // Riders stay on a body until it goes.
            self.abandon(slot);
            let mob = self.entities.mob(slot);
            if let Some(ridden) = mob.ty.hooks.ridden
                && self.entities.links.riders(mob.id).next().is_some()
            {
                ridden(self, slot, false);
            }
            let mob = self.entities.mob(slot);
            if let Some(split) = &mob.ty.hooks.split
                && let Some(ty) = self.world.mob_registry().get(mob.type_id)
            {
                for index in 0..(split.count)(mob, &mut self.rng) {
                    let mut piece = Mob::new(ty, crate::host::uuid().as_u128(), mob.pos);
                    (split.child)(mob, &mut piece, index, &mut self.rng);
                    pieces.push(piece);
                }
            }
        }
        let gone = self.entities.sweep();
        self.untrack_entities(&gone);
        for mount in mounts {
            if self.entities.by_id(mount).is_some() {
                self.send_seats(mount);
            }
        }
        for mut piece in pieces {
            piece.id = self.next_entity_id;
            self.next_entity_id += 1;
            self.entities.add_mob(piece, self.world.mob_registry());
        }
    }

    pub(super) fn untrack_entities(&mut self, gone: &[i32]) {
        if gone.is_empty() {
            return;
        }
        self.world.close_ears(gone);
        for player in &mut self.players {
            // A removed vehicle leaves its passenger at the last seat position.
            if player.controls.vehicle != 0 && gone.contains(&player.controls.vehicle) {
                if let Some(seat) = self.entities.links.vehicle(player.entity_id) {
                    player.controls.vehicle = seat;
                } else {
                    player.controls = Default::default();
                    player.send_teleport(player.position, [0.; 2], super::riding::KEEP_ALL);
                }
            }
            if player.bobber.is_some_and(|id| gone.contains(&id.get())) {
                player.bobber = None;
            }
            let seen: Vec<i32> = gone
                .iter()
                .copied()
                .filter(|id| player.tracking.remove(id))
                .collect();
            if !seen.is_empty() {
                player.remove_untracked_bars();
                player.send(&play::RemoveEntities(&seen));
            }
        }
    }
}

/// How far away players hear of each kind of entity, in blocks, before
/// `entity-broadcast-range-percentage`. `None` for what is never shown.
fn tracking_range(entities: &Entities, slot: Slot) -> Option<f64> {
    use crate::entity::*;
    Some(match slot.pool() {
        ITEMS | ORBS | FANGS => 96.,
        LARGE_FIREBALLS if entities.fireball(slot).guided() => 128.,
        ARROWS | FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES | BOBBERS | EYES => 64.,
        CRYSTALS => 256.,
        CARTS | OMINOUS_ITEMS => 128.,
        FALLING_BLOCKS | FRAMES | PAINTINGS | CUSHIONS | BOATS | TNT | CLOUDS | STANDS => 160.,
        PROPS if entities.prop(slot).command_only() => return None,
        PROPS if matches!(entities.prop(slot).kind, prop::Kind::Lightning { .. }) => 256.,
        PROPS => 160.,
        _ => entities.mob(slot).ty.tracking_range,
    })
}

pub(super) const PLAYER_RANGE: f64 = 512.;

/// How far a vehicle is heard of for the sake of whoever is on it, at any
/// height. Players count for the most.
fn riders_range(entities: &Entities, vehicle: i32) -> f64 {
    let ranges = entities.links.riders(vehicle).map(|id| {
        let own = match entities.by_id(id) {
            Some(slot) => tracking_range(entities, slot).unwrap_or(0.),
            None => PLAYER_RANGE,
        };
        own.max(riders_range(entities, id))
    });
    ranges.fold(0., f64::max)
}

pub(super) fn broadcast_range(range: f64, percentage: u16) -> f64 {
    (range * f64::from(percentage) / 100.).floor()
}

/// Whether something heard of from this far away reaches a player, at
/// `entity-broadcast-range-percentage` and within their view.
pub(super) fn in_range(
    player: &super::Player,
    [x, _, z]: [f64; 3],
    range: f64,
    percentage: u16,
) -> bool {
    let range = broadcast_range(range, percentage).min(f64::from(player.view.radius * 16));
    let [px, _, pz] = player.position;
    (x - px).powi(2) + (z - pz).powi(2) <= range.powi(2)
}

/// Whether a player should have this entity: in a chunk they have, inside
/// their view and near enough for its kind or a rider's. A display's own
/// view range is for the client to go by.
pub(super) fn visible(
    entities: &Entities,
    slot: Slot,
    player: &super::Player,
    percentage: u16,
) -> bool {
    let (id, _, pos) = entities.identity(slot);
    let [x, _, z] = pos;
    if player.body_gone()
        || !player.chunks.sent.contains(&ChunkPos::containing(x, z))
        || entities.removed(slot)
    {
        return false;
    }
    // A stationary viewer keeps a shot until the tracking pass after it
    // enters another section. Delivery and view changes still take precedence.
    if slot.is_projectile()
        && player.tracking.contains(&id)
        && !entities.tracking(slot).check_range()
        && player
            .chunks
            .peer_view
            .is_some_and(|(at, radius, scale, _)| {
                at == [player.position[0], player.position[2]]
                    && radius == player.view.radius
                    && scale == percentage
            })
    {
        return true;
    }
    // The client resolves a fishing line's owner when it receives the spawn.
    if slot.pool() == BOBBERS {
        let owner = entities.bobber(slot).owner;
        if owner != player.entity_id && !player.peers.contains(&owner) {
            return false;
        }
    }
    tracking_range(entities, slot).is_some_and(|range| {
        in_range(player, pos, range, percentage)
            || entities.links.may_have_riders(slot)
                && in_range(player, pos, riders_range(entities, id), percentage)
    })
}

/// What a player needs when an entity comes into view.
pub(super) fn pairing_of(
    entities: &Entities,
    slot: Slot,
    [item, orb]: [i32; 2],
) -> smallvec::SmallVec<[Bytes; 3]> {
    match slot.pool() {
        ITEMS => pairing(entities.item(slot), item).into_iter().collect(),
        ORBS => entities
            .orb(slot)
            .pairing(orb, entities.tracking(slot))
            .into_iter()
            .collect(),
        ARROWS => super::projectiles::pairing(entities.arrow(slot), entities.tracking(slot))
            .into_iter()
            .collect(),
        FALLING_BLOCKS => {
            super::falling_blocks::pairing(entities.falling_block(slot), entities.tracking(slot))
        }
        crate::entity::BOATS => super::boats::pairing(entities.boat(slot))
            .into_iter()
            .collect(),
        crate::entity::CARTS => super::carts::pairing(entities.cart(slot))
            .into_iter()
            .collect(),
        TNT => super::tnt::pairing(entities.tnt(slot))
            .into_iter()
            .collect(),
        FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
            super::fireballs::pairing(entities.fireball(slot), entities.tracking(slot))
        }
        CLOUDS => super::potions::pairing(entities.cloud(slot))
            .into_iter()
            .collect(),
        BOBBERS => super::fishing::pairing(entities.bobber(slot), entities.tracking(slot))
            .into_iter()
            .collect(),
        crate::entity::PAINTINGS => super::paintings::pairing(entities.painting(slot)),
        crate::entity::FRAMES => super::frames::pairing(entities.frame(slot)),
        crate::entity::CUSHIONS => super::cushions::pairing(entities.cushion(slot)),
        crate::entity::STANDS => super::stands::pairing(entities.stand(slot)),
        PROPS => super::props::pairing(entities.prop(slot)),
        CRYSTALS => super::crystals::pairing(entities.crystal(slot)),
        crate::entity::FANGS => {
            smallvec::smallvec![super::mobs::illager::pair_fangs(entities.fangs(slot))]
        }
        crate::entity::OMINOUS_ITEMS => super::ominous::pairing(entities.ominous_item(slot))
            .into_iter()
            .collect(),
        EYES => super::eyes::pairing(entities.eye(slot), entities.tracking(slot))
            .into_iter()
            .collect(),
        _ => super::mobs::pairing(entities.mob(slot)),
    }
}

/// What a player needs when an item comes into view: the entity where
/// viewers last saw it, and its stack.
fn pairing(item: &DroppedItem, kind: i32) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: item.id,
        uuid: Uuid::from_u128(item.uuid),
        kind,
        position: item.sync.base,
        yaw: item.yaw,
        pitch: item.pitch,
        head_yaw: 0.0,
        data: 0,
        velocity: item.sync.velocity,
    });
    let data = small_entity_pairing_data(
        item.id,
        item.saved.fire_visible,
        (play::ITEM_ENTITY_ITEM, EntityData::ItemStack(&item.stack)),
    );
    [add, data]
}

pub(super) fn small_entity_pairing_data(
    id: i32,
    burning: bool,
    data: (u8, EntityData<'_>),
) -> Bytes {
    let values = [(play::ENTITY_SHARED_FLAGS, EntityData::Byte(1)), data];
    encode(&play::SetEntityData {
        entity_id: id,
        values: &values[usize::from(!burning)..],
    })
}

fn stack_data(item: &DroppedItem) -> Bytes {
    encode(&play::SetEntityData {
        entity_id: item.id,
        values: &[(play::ITEM_ENTITY_ITEM, EntityData::ItemStack(&item.stack))],
    })
}

/// The packets that bring viewers up to date with an item this tick, as
/// vanilla's entity tracker sends them: every 20 ticks, or at once after a
/// sharp change or a new stack.
fn changes(item: &mut DroppedItem) -> Vec<Bytes> {
    let mut out = Vec::new();
    let sync = &mut item.sync;
    let due = sync.urgent || sync.ticks.is_multiple_of(20) || sync.stack_changed;
    sync.ticks += 1;
    if due {
        let stack_changed = std::mem::take(&mut sync.stack_changed);
        sync.urgent = false;
        sync.since_teleport += 1;
        let moved: f64 = (0..3).map(|i| (item.pos[i] - sync.base[i]).powi(2)).sum();
        // Counted before this tick's increment, as vanilla counts it.
        let send_position = moved >= MIN_MOVE_SQ || (sync.ticks - 1).is_multiple_of(60);
        let movement = if (item.on_ground && moved >= MIN_MOVE_SQ)
            || sync.since_teleport > 400
            || sync.on_ground != item.on_ground
        {
            sync.on_ground = item.on_ground;
            sync.since_teleport = 0;
            Some(position_sync(
                item.id,
                item.pos,
                [item.yaw, item.pitch],
                item.on_ground,
            ))
        } else if send_position {
            Some(match relative_move(sync.base, item.pos) {
                Some(delta) => encode(&play::MoveEntityPos {
                    entity_id: item.id,
                    delta: play::PositionDelta::Linear(delta),
                    on_ground: item.on_ground,
                }),
                None => position_sync(item.id, item.pos, [item.yaw, item.pitch], item.on_ground),
            })
        } else {
            None
        };

        let velocity = item.vel;
        if velocity_changed(sync.velocity, velocity) {
            sync.velocity = velocity;
            out.push(encode(&play::SetEntityMotion {
                entity_id: item.id,
                velocity,
            }));
        }
        if let Some(movement) = movement {
            out.push(movement);
            sync.base = item.pos;
        }
        if stack_changed {
            out.push(stack_data(item));
        }
    }
    out
}

/// Keep measuring from the last velocity sent. A complete stop always counts.
pub(super) fn velocity_changed(sent: [f64; 3], velocity: [f64; 3]) -> bool {
    let diff: f64 = (0..3).map(|i| (velocity[i] - sent[i]).powi(2)).sum();
    diff > 1.0e-7 || (diff > 0.0 && velocity == [0.; 3])
}

/// The move from what viewers have, in vanilla's 1/4096 block steps, if it fits.
fn relative_move(sent: [f64; 3], pos: [f64; 3]) -> Option<[i16; 3]> {
    let step = |v: f64| (v * 4096.0).round() as i64;
    let mut delta = [0i16; 3];
    for i in 0..3 {
        let steps = step(pos[i]).checked_sub(step(sent[i]))?;
        delta[i] = i16::try_from(steps).ok()?;
    }
    Some(delta)
}

/// The packet that takes viewers from `sent` to where an entity is now, if
/// they'd notice. `jump` sends the place itself whatever the distance.
pub(super) fn step_packet(
    entity_id: i32,
    [sent, pos]: [[f64; 3]; 2],
    [yaw, pitch, head_yaw]: [f32; 3],
    turned: bool,
    on_ground: bool,
    jump: bool,
) -> Option<Bytes> {
    step_packet_with_refresh(
        false,
        entity_id,
        [sent, pos],
        [yaw, pitch, head_yaw],
        turned,
        on_ground,
        jump,
    )
}

pub(super) fn step_packet_with_refresh(
    refresh: bool,
    entity_id: i32,
    [sent, pos]: [[f64; 3]; 2],
    [yaw, pitch, head_yaw]: [f32; 3],
    turned: bool,
    on_ground: bool,
    jump: bool,
) -> Option<Bytes> {
    let (Some(delta), false) = (relative_move(sent, pos), jump) else {
        return Some(encode(&play::EntityPositionSync {
            entity_id,
            path: play::PositionPath::Linear(pos),
            yaw,
            pitch,
            head_yaw,
            on_ground,
        }));
    };
    let delta = play::PositionDelta::Linear(delta);
    Some(match (refresh || moved(sent, pos), turned) {
        (true, true) => encode(&play::MoveEntityPosRot {
            entity_id,
            delta,
            yaw,
            pitch,
            on_ground,
        }),
        (true, false) => encode(&play::MoveEntityPos {
            entity_id,
            delta,
            on_ground,
        }),
        (false, true) => encode(&play::MoveEntityRot {
            entity_id,
            yaw,
            pitch,
            on_ground,
        }),
        (false, false) => return None,
    })
}

/// Whether an entity has gone far enough to be worth a packet.
pub(super) fn moved(from: [f64; 3], to: [f64; 3]) -> bool {
    super::mobs::distance_squared(from, to) >= MIN_MOVE_SQ
}

pub(super) fn position_sync(
    entity_id: i32,
    position: [f64; 3],
    [yaw, pitch]: [f32; 2],
    on_ground: bool,
) -> Bytes {
    encode(&play::EntityPositionSync {
        entity_id,
        path: play::PositionPath::Linear(position),
        yaw,
        pitch,
        head_yaw: yaw,
        on_ground,
    })
}

#[cfg(test)]
mod tests {
    use bytes::{BufMut, BytesMut};
    use glowberry_data::ItemId;
    use glowberry_protocol::{Clientbound, WriteExt, item::StackCodec};

    use super::*;
    use crate::rng::Rng;

    #[test]
    fn a_step_too_far_to_measure_is_sent_as_a_place() {
        let far = [8.0, -1.0e40, 8.0];
        assert_eq!(relative_move([8.0, 80.0, 8.0], far), None);
        assert_eq!(relative_move(far, [8.0, 80.0, 8.0]), None);
        assert_eq!(
            relative_move([8.0; 3], [8.0, 9.0, 7.5]),
            Some([0, 4096, -2048])
        );
        let packet = step_packet(1, [[8.0, 80.0, 8.0], far], [0.0; 3], false, false, false);
        let mut id = BytesMut::new();
        id.put_varint(play::EntityPositionSync::ID);
        assert!(packet.unwrap().starts_with(&id));
    }

    #[test]
    fn item_pairing_omits_default_flags_and_stack_updates_contain_only_the_stack() {
        let stack = ItemStack::new(ItemId::from_name("stick").unwrap(), 2, None);
        let mut item = DroppedItem::new(9, 1, [0.0; 3], [0.0; 3], stack, &mut Rng::seeded(42));
        let expected = |burning| {
            let mut packet = BytesMut::new();
            packet.put_varint(play::SetEntityData::ID);
            packet.put_u8(9);
            if burning {
                packet.put_slice(&[0, 0, 1]);
            }
            packet.put_slice(&[8, 7]);
            item.stack.encode_optional(&mut packet, StackCodec::Trusted);
            packet.put_u8(0xff);
            packet.freeze()
        };
        let unlit = expected(false);
        let lit = expected(true);
        assert_eq!(pairing(&item, 0)[1], unlit);
        item.saved.fire_visible = true;
        assert_eq!(pairing(&item, 0)[1], lit);

        item.stack = item.stack.with_count(3);
        item.sync.stack_changed = true;
        let mut merge = BytesMut::new();
        merge.put_varint(play::SetEntityData::ID);
        merge.put_slice(&[9, 8, 7]);
        item.stack.encode_optional(&mut merge, StackCodec::Trusted);
        merge.put_u8(0xff);
        assert_eq!(changes(&mut item).last(), Some(&merge.freeze()));
    }
}
