//! A boat takes its turn before its passengers. The first player can send
//! vehicle positions, or drive from input until the first report arrives.
use super::{Game, GameMode, Hand, Player, play, riding::PositionUpdate};
use crate::{
    entity::{
        BOATS, CARTS, Slot,
        boat::{Boat, Kind, Pilot, WIDTH, WaterContact},
        intersects,
        mob::block_at,
        physics,
        riding::Vehicle,
    },
    world::{chunk::ChunkPos, vibrations::Cause},
};
use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, game_event, tags};
use glowberry_protocol::{encode, item::Component, packets::play::EntityData};
use smallvec::SmallVec;
use uuid::Uuid;

/// Only creative attacks destroy a vehicle outright and suppress its drops.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VehicleHit {
    Normal,
    Creative,
    Attributed { creative: bool, bypass: bool },
}

impl VehicleHit {
    pub(super) fn creative(self) -> bool {
        matches!(
            self,
            Self::Creative | Self::Attributed { creative: true, .. }
        )
    }

    pub(super) fn bypasses_invulnerability(self) -> bool {
        self.creative() || matches!(self, Self::Attributed { bypass: true, .. })
    }
}

impl Game {
    pub(super) fn place_boat(&mut self, index: usize, hand: Hand, kind: Kind, at: [f64; 3]) {
        let player = &self.players[index];
        let boat = Boat::new(kind, crate::host::uuid().as_u128(), at, [player.yaw, 0.]);
        let bounds = boat.bounds();
        if !self
            .world
            .has_entity_chunk(ChunkPos::of_block(block_at(at)))
            || physics::is_stuck(&self.world, &bounds)
        {
            return;
        }
        let eye = player.actor().eye_position();
        let mut blocked = false;
        self.entities.visit_sections(&bounds, |other| {
            if let Some(b) = self.entities.bounds(other) {
                blocked |= other.pool() == BOATS && intersects(&bounds, &b)
                    || (other.is_mob() || matches!(other.pool(), BOATS | CARTS))
                        && (0..3).all(|i| (b.min[i]..b.max[i]).contains(&eye[i]));
            }
        });
        if blocked {
            return;
        }
        let item = player.inventory.slot(super::bows::hand_slot(player, hand));
        let item = item.clone();
        if player.game_mode != GameMode::Creative {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        self.players[index].statistics.used(item.item());
        self.launch_boat(boat, &item);
    }

    pub(super) fn launch_boat(
        &mut self,
        mut boat: Boat,
        item: &glowberry_protocol::item::ItemStack,
    ) {
        if let Some(Some(Component::Text(name))) =
            crate::enchantments::component(item, "minecraft:custom_name")
        {
            boat.cargo.data_mut().insert("CustomName", name.clone());
        }
        boat.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_PLACE,
            boat.pos,
            false,
            None,
        );
        self.entities.add_boat(boat);
    }

    pub(super) fn interact_boat(&mut self, index: usize, slot: Slot, hand: Hand) {
        if self.lead_interaction(index, slot, hand) {
            return;
        }
        let boat = self.entities.boat(slot);
        let id = boat.id;
        let player = &self.players[index];
        let full = self.entities.links.riders(id).count() >= boat.kind.capacity();
        if player.sneaking || full || boat.submerged != 0 {
            if boat.kind.chest() {
                self.open_vehicle(index, slot);
            }
        } else if player.controls.vehicle != id && player.sleep.bed.is_none() {
            self.board_vehicle(index, slot, hand);
        }
    }

    fn driven_boat(&self, index: usize) -> Option<Slot> {
        let player = &self.players[index];
        let id = player.controls.vehicle;
        let slot = self.entities.by_id(id)?;
        (slot.pool() == BOATS
            && !self.entities.removed(slot)
            && self.entities.links.riders(id).next() == Some(player.entity_id))
        .then_some(slot)
    }

    pub(super) fn open_ridden_boat(&mut self, index: usize) {
        if let Some(slot) = self.driven_boat(index)
            && self.entities.boat(slot).kind.chest()
        {
            self.open_vehicle(index, slot);
        }
    }

    pub(super) fn paddle_boat(&mut self, index: usize, paddles: [bool; 2]) {
        if let Some(slot) = self.driven_boat(index) {
            self.players[index].controls.paddles = paddles;
            self.entities.boat_mut(slot).set_paddles(paddles);
        }
    }

    pub(super) fn move_boat(
        &mut self,
        index: usize,
        slot: Slot,
        report: play::VehiclePosition,
        ground: bool,
    ) {
        let player = &self.players[index];
        if player.awaiting_teleport.is_some() || self.driven_boat(index) != Some(slot) {
            return;
        }
        let boat = self.entities.boat(slot);
        let before = boat.pos;
        let delta = std::array::from_fn(|i| report.position[i] - before[i]);
        let distance: f64 = (0..3)
            .map(|i| (player.position[i] + delta[i] - player.last_tick_position[i]).powi(2))
            .sum();
        let clipped = || {
            let movement = physics::collide(&self.world, &boat.bounds(), delta);
            let obstacles = self.boat_obstacles(slot, delta);
            let movement = physics::clip_move(&obstacles, &boat.bounds(), movement.delta);
            (0..3).any(|i| (movement.delta[i] - delta[i]).abs() > 0.0625)
        };
        if distance > 100.
            || !self
                .world
                .has_entity_chunk(ChunkPos::of_block(block_at(report.position)))
            || clipped()
        {
            player.send(&play::VehiclePosition {
                position: before,
                rotation: boat.rotation,
            });
            return;
        }
        self.players[index].reported_vehicle(delta);
        let boat = self.entities.boat_mut(slot);
        boat.pos = report.position;
        boat.rotation = report.rotation;
        boat.on_ground = ground;
        let stride = boat.report(&self.world, delta);
        self.entities.refile(slot, before);
        self.position_player(index, Vehicle::Boat(slot));
        if let Some(event) = stride {
            let cause = super::shriekers::cause(&self.entities, &self.players, slot);
            let driver = self.world.blame(cause);
            let pos = self.entities.boat(slot).pos;
            self.hull_strides(slot, event, before, pos);
            self.world.blame(driver);
        }
    }

    pub(super) fn hurt_boat(&mut self, slot: Slot, damage: f32, hit: VehicleHit) -> bool {
        let boat = self.entities.boat_mut(slot);
        if boat.removed || !hit.bypasses_invulnerability() && boat.cargo.saved.invulnerable() {
            return false;
        }
        let creative = hit.creative();
        boat.hurt += damage * 10.;
        boat.hurt_ticks = 10;
        boat.hurt_reversed ^= true;
        boat.sync.dirty = true;
        if creative || boat.hurt > 40. {
            self.destroy_vehicle(slot, !creative);
        }
        true
    }

    fn boat_obstacles(&self, slot: Slot, velocity: [f64; 3]) -> SmallVec<[Aabb; 2]> {
        let mut obstacles = SmallVec::new();
        let mut area = self.entities.boat(slot).bounds();
        for (i, d) in velocity.into_iter().enumerate() {
            area.min[i] -= (-d).max(0.) + 0.1;
            area.max[i] += d.max(0.) + 0.1;
        }
        let id = self.entities.boat(slot).id;
        for player in &self.players {
            if player.controls.vehicle != id
                && player.game_mode != GameMode::Spectator
                && !player.vitals.is_dead()
                && intersects(&area, &player.hitbox())
            {
                obstacles.push(player.hitbox());
            }
        }
        self.entities.visit_sections(&area, |other| {
            if other != slot
                && (other.is_mob() || matches!(other.pool(), BOATS | CARTS))
                && !self.entities.removed(other)
                && let Some(b) = self.entities.bounds(other)
                && intersects(&area, &b)
                && self.entities.root(other) != slot
            {
                obstacles.push(b);
            }
        });
        obstacles
    }

    pub(super) fn tick_boat(&mut self, slot: Slot) {
        if !self.entities.links.leads.is_empty() {
            self.tick_lead(slot);
        }
        let boat = self.entities.boat(slot);
        let (id, before) = (boat.id, boat.pos);
        if boat.removed
            || boat.vehicle != 0
            || !self
                .world
                .has_entity_chunk(ChunkPos::of_block(block_at(before)))
        {
            return;
        }
        let mut driver = self
            .entities
            .links
            .riders(id)
            .next()
            .and_then(|rider| self.players.iter_mut().find(|p| p.entity_id == rider));
        let pilot = match driver.as_deref_mut() {
            Some(p) if p.controls.reported => Pilot::Reported,
            Some(p) => {
                let mut keys = p.controls.input;
                // A paddle packet alone can express forward travel or a turn.
                // Explicit keys also distinguish reversing and combined inputs.
                if keys.0 & 15 == 0 {
                    keys.0 |= match p.controls.paddles {
                        [true, true] => 1,
                        [true, false] => 8,
                        [false, true] => 4,
                        [false, false] => 0,
                    };
                }
                // Wait for the first steering input with client physics. Once
                // rowing, releasing the keys lets the hull coast.
                p.controls.awaiting_drive &= keys.0 & 15 == 0;
                if !p.controls.awaiting_drive {
                    Pilot::Keys(keys)
                } else {
                    Pilot::Reported
                }
            }
            None => Pilot::Free,
        };
        let reported = driver
            .as_deref()
            .filter(|_| boat.water == WaterContact::Dry)
            .map(|p| p.controls.reported);
        let driver = driver.as_deref().map_or_else(Cause::default, Player::cause);
        let obstacles = self.boat_obstacles(slot, boat.velocity);
        let boat = self.entities.boat_mut(slot);
        boat.age = boat.age.wrapping_add(1);
        boat.sync.dirty |= boat.hurt_ticks > 0 || boat.hurt > 0.;
        boat.hurt_ticks = boat.hurt_ticks.saturating_sub(1);
        // The final whole point can leave a fractional deficit for the next hit.
        if boat.hurt > 0. {
            boat.hurt -= 1.;
        }
        let velocity = boat.velocity;
        let path = boat.advance(&self.world, pilot, &obstacles);
        // One that starts in water makes no splash.
        let splashed = path.wet && boat.water != WaterContact::Wet && boat.age != 1;
        boat.water = if path.wet {
            WaterContact::Wet
        } else {
            WaterContact::Dry
        };
        let gone = boat.pos[1] < f64::from(self.world.min_y()) - 64.;
        boat.removed = gone;
        if splashed {
            self.vehicle_splash(slot, before, velocity, reported);
        }
        self.entities.refile(slot, before);
        if !gone && self.vehicle_contact(slot) {
            return;
        }
        if path.bubbling > 0 && self.world.listening() {
            self.bubbles_break(slot, driver, path.bubbling);
        }
        if let Some(event) = path.stride {
            let pos = self.entities.boat(slot).pos;
            self.hull_strides(slot, event, before, pos);
        }
        if path.eject || gone {
            self.eject_vehicle(id);
        } else {
            self.boat_contacts(slot, matches!(pilot, Pilot::Free));
        }
    }

    /// A boat or a cart has gone far enough to be felt again.
    pub(super) fn hull_strides(&mut self, slot: Slot, event: u16, before: [f64; 3], pos: [f64; 3]) {
        if event == game_event::STEP {
            let half = self
                .entities
                .bounds(slot)
                .map_or(0., |b| (b.max[0] - b.min[0]) * 0.5);
            self.world
                .foot_event(&self.rules, event, pos, before, half, false);
        } else {
            self.world.game_event(&self.rules, event, pos, false, None);
        }
    }

    /// Each cell of bubbles under a hull splashes on one tick in fifty, which is
    /// the driver's doing if it has one.
    fn bubbles_break(&mut self, slot: Slot, driver: Cause, cells: u8) {
        let pos = self.entities.boat(slot).pos;
        for _ in 0..cells {
            if self.rng.below(50) == 0 {
                self.world
                    .caused_event(&self.rules, game_event::SPLASH, pos, false, driver);
            }
        }
    }

    fn boat_contacts(&mut self, slot: Slot, boarding: bool) {
        let boat = self.entities.boat(slot);
        let (id, pos) = (boat.id, boat.pos);
        let mut area = boat.bounds();
        for i in [0, 2] {
            area.min[i] -= 0.2;
            area.max[i] += 0.2;
        }
        // Hulls push only where their sides overlap. The measured inset
        // still allows contact at a rise of 0.5525 blocks.
        let inset = f64::from(0.01_f32);
        area.min[1] += inset;
        area.max[1] -= inset;
        let mut contacts = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(&area, |other| {
            if slot != other
                && (other.is_mob() || matches!(other.pool(), BOATS | CARTS))
                && self.entities.parent(other).is_none()
                && self
                    .entities
                    .bounds(other)
                    .is_some_and(|b| intersects(&area, &b))
            {
                contacts.push(other);
            }
        });
        for other in contacts {
            let boat = self.entities.boat(slot);
            if boarding
                && boat.submerged == 0
                && other.is_mob()
                && self.entities.links.riders(id).count() < boat.kind.capacity()
                && self.entities.mob(other).health > 0.
                && self.entities.mob(other).dimensions()[0] < WIDTH
                && !tags::entity_type::CANNOT_BE_PUSHED_ONTO_BOATS
                    .contains(self.entities.mob(other).type_id.0)
                && self.entities.stacks(slot, other)
            {
                self.mob_event(other, glowberry_data::game_event::ENTITY_MOUNT, pos);
                self.pick_up_passenger(slot, other);
                continue;
            }
            if !self.is_pushable_entity(other) || !self.entities_may_push(slot, other) {
                continue;
            }
            let at = self.entities.identity(other).2;
            // Non-boats must also be at or below the keel.
            if other.pool() != BOATS && at[1] > pos[1] {
                continue;
            }
            let Some([x, z]) = super::riding::contact_push(pos, at) else {
                continue;
            };
            if self.entities.links.riders(id).next().is_none() {
                let boat = self.entities.boat_mut(slot);
                boat.velocity[0] -= x;
                boat.velocity[2] -= z;
                boat.sync.impulse = true;
            }
            if self
                .entities
                .links
                .riders(self.entities.identity(other).0)
                .next()
                .is_none()
            {
                match other.pool() {
                    BOATS => {
                        let velocity = &mut self.entities.boat_mut(other).velocity;
                        velocity[0] += x;
                        velocity[2] += z;
                    }
                    CARTS => {
                        let velocity = &mut self.entities.cart_mut(other).velocity;
                        velocity[0] += x;
                        velocity[2] += z;
                    }
                    _ => {
                        let mob = self.entities.mob_mut(other);
                        mob.vel[0] += x;
                        mob.vel[2] += z;
                    }
                }
            }
        }
        if self.entities.links.riders(id).next().is_none() {
            for index in 0..self.players.len() {
                if !self.is_pushable_player(index) || !self.entity_player_may_push(slot, index) {
                    continue;
                }
                let player = &self.players[index];
                if player.position[1] <= pos[1]
                    && intersects(&area, &player.hitbox())
                    && let Some([x, z]) = super::riding::contact_push(pos, player.position)
                {
                    let boat = self.entities.boat_mut(slot);
                    boat.velocity[0] -= x;
                    boat.velocity[2] -= z;
                    boat.sync.impulse = true;
                }
            }
        }
    }
}

fn metadata(boat: &Boat) -> Bytes {
    let mut values = SmallVec::<[_; 7]>::new();
    if boat.cargo.saved.fire_visible {
        values.push((play::ENTITY_SHARED_FLAGS, EntityData::Byte(1)));
    }
    values.extend([
        (8, EntityData::VarInt(i32::from(boat.hurt_ticks))),
        (
            9,
            EntityData::VarInt(if boat.hurt_reversed { -1 } else { 1 }),
        ),
        (10, EntityData::Float(boat.hurt)),
        (11, EntityData::Bool(boat.paddles[0])),
        (12, EntityData::Bool(boat.paddles[1])),
        (13, EntityData::VarInt(i32::from(boat.bubbles))),
    ]);
    encode(&play::SetEntityData {
        entity_id: boat.id,
        values: &values,
    })
}

pub(super) fn pairing(boat: &Boat) -> SmallVec<[Bytes; 2]> {
    let mut out = SmallVec::new();
    out.push(encode(&play::AddEntity {
        entity_id: boat.id,
        uuid: Uuid::from_u128(boat.uuid),
        kind: i32::from(EntityTypeId::from_name(boat.kind.name()).unwrap().0),
        position: boat.sync.base,
        velocity: boat.sync.velocity,
        yaw: boat.sync.rotation[0],
        pitch: boat.sync.rotation[1],
        head_yaw: 0.,
        data: 0,
    }));
    if boat.cargo.saved.fire_visible
        || boat.hurt > 0.
        || boat.paddles != [false; 2]
        || boat.bubbles > 0
    {
        out.push(metadata(boat));
    }
    out
}

impl Game {
    pub(super) fn sync_boat(&mut self, slot: Slot, has_viewers: bool) {
        let boat = self.entities.boat_mut(slot);
        let id = boat.id;
        let changed = std::mem::take(&mut boat.sync.dirty);
        let impulse = std::mem::take(&mut boat.sync.impulse);
        if boat.removed || !has_viewers {
            boat.sync.base = boat.pos;
            boat.sync.velocity = boat.velocity;
            boat.sync.rotation = boat.rotation;
            return;
        }
        if boat.snare != crate::entity::physics::Snare::Powder
            && !changed
            && !impulse
            && boat.age % 3 != 1
        {
            return;
        }
        boat.sync.since_teleport += 1;
        let moved: f64 = (0..3)
            .map(|i| (boat.pos[i] - boat.sync.base[i]).powi(2))
            .sum();
        let update = if boat.sync.on_ground != boat.on_ground || boat.sync.since_teleport > 400 {
            PositionUpdate::Absolute
        } else if moved >= super::items::MIN_MOVE_SQ || boat.age % 60 == 1 {
            PositionUpdate::Relative
        } else {
            PositionUpdate::Skip
        };
        let mut out = boat.sync.movement(
            id,
            boat.pos,
            boat.velocity,
            boat.rotation,
            boat.on_ground,
            update,
        );
        if changed {
            out.push(metadata(boat));
            if boat.hurt_ticks == 10 {
                out.push(encode(&play::SetEntityMotion {
                    entity_id: id,
                    velocity: boat.velocity,
                }));
            }
        }
        for packet in out {
            self.broadcast_entity(id, packet);
        }
    }
}

#[cfg(test)]
mod tests;
