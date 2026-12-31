//! Cart actions run on the cart's turn in the entity list. A block hopper
//! below it gets its normal turn later in the block entity phase.
use super::{
    Game,
    boats::VehicleHit,
    commands::{self, voice},
    explosion::{Explosion, Interaction, Source},
};
use crate::{
    block::{Effect, rails},
    block_entity::command::{Orders, Start},
    entity::{
        CARTS, Slot,
        cart::{Cart, Kind},
        intersects,
        mob::block_at,
    },
    world::chunk::ChunkPos,
};
use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, SoundEventId, block, property::POWERED, tags};
use glowberry_protocol::{
    Text, encode,
    item::{Component, ItemStack},
    packets::{
        block::{BlockPos, Hand, Sound},
        play::{self, EntityData, GameMode},
    },
};
use smallvec::SmallVec;
use uuid::Uuid;

#[cfg(test)]
mod tests;
mod tracking;
#[cfg(test)]
mod turns;
pub(super) use tracking::{orders, pairing};

/// The entity event that lights a TNT cart's fuse on the client.
const PRIMED: u8 = 70;

impl Cart {
    pub(in crate::game) fn from_item(
        held: &ItemStack,
        pos: BlockPos,
        state: glowberry_data::BlockState,
        operator: bool,
    ) -> Option<Self> {
        let mut kind = Kind::parse(held.item().name())?;
        // Data may turn it into another kind of cart.
        let saved = match crate::enchantments::component(held, "minecraft:entity_data") {
            Some(Some(Component::EntityData(saved))) if operator => {
                kind = u16::try_from(saved.kind)
                    .ok()
                    .and_then(|id| Kind::parse(glowberry_data::EntityTypeId(id).name()))
                    .unwrap_or(kind);
                Some(&saved.data)
            }
            _ => None,
        };
        let offset = if rails::rise(state).is_some() {
            0.5
        } else {
            0.
        };
        let at = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.0625 + offset,
            f64::from(pos.z) + 0.5,
        ];
        let mut cart = Cart::new(kind, crate::host::uuid().as_u128(), at);
        if let Some(saved) = saved {
            let mut nbt = saved.as_compound().clone();
            nbt.remove("UUID");
            cart = crate::entity::saved::furnished_cart(kind, &nbt, cart);
        }
        if let Some(Some(Component::Text(name))) =
            crate::enchantments::component(held, "minecraft:custom_name")
        {
            cart.data_mut().insert("CustomName", name.clone());
        }
        Some(cart)
    }
}

impl Game {
    pub(super) fn place_cart(&mut self, index: usize, pos: BlockPos, hand: Hand) -> bool {
        let player = &self.players[index];
        let state = self.world.block(pos);
        if !rails::is_rail(state) {
            return false;
        }
        let held = if hand == Hand::Main {
            player.inventory.main_hand()
        } else {
            player.inventory.off_hand()
        };
        if !player.can_place(&self.world, pos, held) {
            return false;
        }
        let Some(cart) = Cart::from_item(held, pos, state, self.is_builder(index)) else {
            return false;
        };
        let consume = player.game_mode != GameMode::Creative;
        let used = held.item();
        self.players[index].statistics.used(used);
        self.spawn_cart(cart, crate::world::vibrations::centre(pos));
        if consume {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        true
    }

    /// Sets a cart down, which is heard from `at`.
    pub(super) fn spawn_cart(&mut self, mut cart: Cart, at: [f64; 3]) {
        cart.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_PLACE,
            at,
            false,
            None,
        );
        self.entities.add_cart(cart);
    }

    pub(super) fn interact_cart(&mut self, index: usize, slot: Slot, hand: Hand) {
        let cart = self.entities.cart(slot);
        let id = cart.id;
        let player = &self.players[index];
        match cart.kind {
            Kind::Rideable
                if !player.sneaking
                    && player.sleep.bed.is_none()
                    && self.entities.links.riders(id).next().is_none() =>
            {
                self.board_vehicle(index, slot, hand);
            }
            Kind::Chest | Kind::Hopper => self.open_vehicle(index, slot),
            Kind::Furnace => {
                let held = if hand == Hand::Main {
                    player.inventory.main_hand()
                } else {
                    player.inventory.off_hand()
                };
                let cart = self.entities.cart_mut(slot);
                if tags::item::FURNACE_MINECART_FUEL.contains(held.item().0) && cart.fuel <= 28400 {
                    cart.sync.dirty |= cart.fuel == 0;
                    cart.fuel += 3600;
                    if player.game_mode != GameMode::Creative {
                        self.players[index].inventory.consume(hand == Hand::Off, 1);
                    }
                }
                if cart.fuel > 0 {
                    let [x, _, z] = self.players[index].position;
                    cart.push = [cart.pos[0] - x, 0., cart.pos[2] - z];
                }
            }
            _ => {}
        }
    }

    /// Fire and blasts light a TNT cart, as a fast one's end does. Returns
    /// whether the hit did anything.
    pub(super) fn hurt_cart(
        &mut self,
        slot: Slot,
        damage: f32,
        hit: VehicleHit,
        lights: bool,
    ) -> bool {
        let cart = self.entities.cart_mut(slot);
        if cart.removed || !hit.bypasses_invulnerability() && cart.cargo.saved.invulnerable() {
            return false;
        }
        let creative = hit.creative();
        cart.hurt += damage * 10.;
        cart.hurt_ticks = 10;
        cart.hurt_reversed ^= true;
        cart.sync.dirty = true;
        let tnt = cart.kind == Kind::Tnt;
        if !creative && cart.hurt <= 40. && !(tnt && lights) {
            return true;
        }
        if tnt && (lights || !creative && cart.velocity[0].hypot(cart.velocity[2]) >= 0.1) {
            if cart.fuse < 0 {
                let fuse = (self.rng.below(20) + self.rng.below(20)) as i32;
                self.prime_cart(slot, fuse, matches!(hit, VehicleHit::Attributed { .. }));
            }
            return true;
        }
        self.destroy_vehicle(slot, !creative);
        true
    }

    fn prime_cart(&mut self, slot: Slot, fuse: i32, set_fuse: bool) {
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:tnt_explodes", true)
        {
            // Commands and burning shots still set the fuse silently.
            if set_fuse {
                self.entities.cart_mut(slot).fuse = fuse;
            }
            return;
        }
        let cart = self.entities.cart_mut(slot);
        cart.fuse = fuse;
        let (id, position) = (cart.id, cart.pos);
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: PRIMED,
            }),
        );
        self.apply_effects([Effect::Sound {
            except: None,
            sound: Sound {
                sound: SoundEventId::from_name("minecraft:entity.tnt.primed").unwrap(),
                source: Sound::BLOCKS,
                position,
                volume: 1.,
                pitch: 1.,
                seed: 0,
            },
        }]);
    }

    pub(super) fn explode_cart(
        &mut self,
        slot: Slot,
        speed: f64,
        shot: Option<(Slot, Option<i32>)>,
    ) {
        let cart = self.entities.cart_mut(slot);
        cart.removed = true;
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:tnt_explodes", true)
        {
            return;
        }
        let base = cart
            .data()
            .and_then(|n| n.float("explosion_power"))
            .unwrap_or(4.)
            .clamp(0., 128.);
        let factor = cart
            .data()
            .and_then(|n| n.float("explosion_speed_factor"))
            .unwrap_or(1.)
            .clamp(0., 128.);
        let blast = Explosion {
            centre: cart.pos,
            power: base + factor * (self.rng.next_f64() * 1.5 * speed.min(5.)) as f32,
            fire: false,
            interaction: if cart.fuse >= 0 {
                Interaction::PrimedCart
            } else {
                Interaction::Tnt
            },
            source: Some(Source {
                entity_id: cart.id,
                cause_id: shot.and_then(|(_, cause)| cause),
                silent: false,
            }),
        };
        if let Some((shot, _)) = shot {
            blast.push_projectile(&self.world, self.entities.arrow_mut(shot));
        }
        self.explode(blast);
    }

    pub(super) fn tick_cart(&mut self, slot: Slot) {
        let cart = self.entities.cart(slot);
        let (id, before, kind) = (cart.id, cart.pos, cart.kind);
        if cart.removed
            || !self
                .world
                .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            return;
        }
        let rider = self.entities.links.riders(id).next();
        let limit = self.world.cart_speed_limit();
        let mut obstacles = SmallVec::<[Aabb; 2]>::new();
        let mut area = cart.bounds();
        let reach = limit.unwrap_or(0.4) + 0.1;
        for i in [0, 2] {
            area.min[i] -= reach;
            area.max[i] += reach;
        }
        for player in &self.players {
            if player.controls.vehicle != id
                && player.game_mode != GameMode::Spectator
                && intersects(&area, &player.hitbox())
            {
                obstacles.push(player.hitbox());
            }
        }
        if limit.is_some() {
            self.entities.visit_sections(&area, |other| {
                if other != slot
                    && other.pool() == CARTS
                    && let Some(bounds) = self.entities.bounds(other)
                    && intersects(&area, &bounds)
                    && self.entities.root(slot) != self.entities.root(other)
                {
                    obstacles.push(bounds);
                }
            });
        }
        let cart = self.entities.cart_mut(slot);
        cart.age = cart.age.wrapping_add(1);
        cart.command_delay = cart.command_delay.saturating_sub(1);
        cart.sync.dirty |= cart.hurt_ticks > 0 || cart.hurt > 0.;
        cart.hurt_ticks = cart.hurt_ticks.saturating_sub(1);
        cart.hurt = (cart.hurt - 1.).max(0.);
        // A passenger still travels over the rail before its mount seats it again.
        if cart.vehicle != 0 {
            cart.velocity = [0.; 3];
        }
        let speed = cart.velocity[0].hypot(cart.velocity[2]);
        let push = rider
            .filter(|_| speed < 0.1)
            .and_then(|id| self.players.iter().find(|p| p.entity_id == id))
            .filter(|p| p.controls.input.0 & 1 != 0)
            .map(|player| {
                let (sin, cos) = f64::from(player.yaw).to_radians().sin_cos();
                [-0.001 * sin, 0.001 * cos]
            });
        let path = cart.advance(&self.world, limit, rider.is_some(), push, &obstacles);
        cart.sync.impulse |= limit.is_some() && path.contacts > 0;
        let pos = cart.pos;
        if pos[1] < f64::from(self.world.min_y()) - 64. {
            cart.removed = true;
            self.entities.refile(slot, before);
            return;
        }
        self.entities.refile(slot, before);
        if let Some(event) = path.stride {
            let y = path.tread.unwrap_or(pos[1].floor());
            self.hull_strides(slot, event, before, [pos[0], y, pos[2]]);
        }
        // A cart reports each landing twice.
        for _ in 0..2 {
            self.body_came_down(slot, before, self.entities.cart(slot).on_ground);
        }
        if path.splashed {
            self.vehicle_splash(slot, pos, self.entities.cart(slot).velocity, None);
        }
        if self.vehicle_contact(slot) {
            return;
        }
        let powered = path.activator == Some(true);
        if kind == Kind::Rideable && powered {
            self.eject_vehicle(id);
            let cart = self.entities.cart_mut(slot);
            if cart.hurt_ticks == 0 {
                cart.hurt_ticks = 10;
                cart.hurt = 50.;
                cart.hurt_reversed ^= true;
            }
            cart.sync.dirty = true;
        }
        self.cart_contacts(slot, limit.is_some(), path.contacts, path.off_rail);
        let bounds = self.entities.cart(slot).bounds();
        let mut detectors = path.detectors;
        let y = pos[1].floor() as i32;
        for x in bounds.min[0].floor() as i32..=bounds.max[0].floor() as i32 {
            for z in bounds.min[2].floor() as i32..=bounds.max[2].floor() as i32 {
                let at = BlockPos::new(x, y, z);
                if self.world.block(at).block() == block::DETECTOR_RAIL.block()
                    && !detectors.contains(&at)
                {
                    detectors.push(at);
                }
            }
        }
        if !detectors.is_empty() {
            // One that can't be filled yet reads as empty.
            let _ = self.unpack_vehicle(slot, None);
            let mut level = blocks!(self);
            for at in detectors {
                let state = level.block(at);
                if state.block() == block::DETECTOR_RAIL.block()
                    && state.get(POWERED) == Some(false)
                {
                    rails::detect(&mut level, at, state);
                }
            }
            let effects = level.effects;
            self.apply_effects(effects);
        }
        match kind {
            Kind::Furnace => {
                let cart = self.entities.cart_mut(slot);
                if cart.fuel > 0 {
                    cart.fuel -= 1;
                    if cart.fuel == 0 {
                        cart.push = [0.; 3];
                        cart.sync.dirty = true;
                    }
                }
            }
            Kind::Hopper => {
                if let Some(powered) = path.activator {
                    self.entities.cart_mut(slot).enabled = !powered;
                }
                self.collect_cart(slot);
            }
            Kind::Tnt => {
                if powered && self.entities.cart(slot).fuse < 0 {
                    self.prime_cart(slot, 80, false);
                }
                let cart = self.entities.cart_mut(slot);
                if path.landed >= 3. {
                    self.explode_cart(slot, path.landed / 10., None);
                } else if cart.fuse == 0 || path.impact && speed >= 0.1 {
                    self.explode_cart(slot, speed, None);
                } else if cart.fuse > 0 {
                    cart.fuse -= 1;
                }
            }
            Kind::Spawner => self.tick_spawner(block_at(pos), Some(slot)),
            Kind::Command if powered => self.run_cart_command(slot),
            _ => {}
        }
    }

    /// Runs a command cart's command, at most once every four ticks.
    fn run_cart_command(&mut self, slot: Slot) {
        let cart = self.entities.cart(slot);
        if cart.command_delay != 0 || self.is_cart_waiting(cart.id) {
            return;
        }
        let now = self.world.game_time();
        let works = self
            .world
            .game_rules()
            .get_bool("minecraft:command_blocks_work", true);
        let mut orders = cart.data().map(Orders::read).unwrap_or_default();
        let start = orders.start(now, works);
        if start == Start::Already {
            return;
        }
        let (id, pos) = (cart.id, cart.pos);
        let name = commands::entity_display_name(self.world.board(), &self.entities, slot);
        let track = orders.track;
        let cart = self.entities.cart_mut(slot);
        cart.command_delay = crate::entity::cart::COMMAND_DELAY;
        orders.write(cart.data_mut());
        if let Start::Run(command) = start {
            let post = voice::Post {
                name,
                track,
                pos,
                rot: [0.; 2],
                entity_id: Some(id),
            };
            let voice = voice::perform(self, post, &command);
            if self.entities.removed(slot) {
                // One that has crossed over starts afresh, like any other.
            } else if voice.is_waiting() {
                self.hold_cart(id, now, voice);
            } else {
                self.finish_cart_command(id, now, &voice);
            }
        } else {
            self.show_orders(slot);
        }
    }

    /// Notes how a cart's command went, unless the cart went with it.
    pub(super) fn finish_cart_command(&mut self, id: i32, at: i64, voice: &voice::Voice) {
        let Some(slot) = self.entities.by_id(id) else {
            return;
        };
        let cart = self.entities.cart_mut(slot);
        let mut orders = cart.data().map(Orders::read).unwrap_or_default();
        orders.finish(at, voice.successes(), voice.take_output());
        orders.write(cart.data_mut());
        self.show_orders(slot);
    }

    /// The same for a cart: any one in the player's dimension will do.
    pub(super) fn edit_command_cart(&mut self, index: usize, id: i32, command: &str, track: bool) {
        if !self.is_builder(index) {
            voice::refuse_edit(self, index);
            return;
        }
        let Some(slot) = self.entities.by_id(id) else {
            return;
        };
        if slot.pool() != CARTS || self.entities.cart(slot).kind != Kind::Command {
            return;
        }
        let cart = self.entities.cart_mut(slot);
        let mut orders = cart.data().map(Orders::read).unwrap_or_default();
        orders.replace(command, track);
        orders.write(cart.data_mut());
        self.show_orders(slot);
        voice::confirm_edit(self, index, command);
    }
}

impl Game {
    fn cart_contacts(&mut self, slot: Slot, improved: bool, contacts_per_cart: u8, off_rail: bool) {
        let cart = self.entities.cart(slot);
        let (id, pos) = (cart.id, cart.pos);
        let reach = |margin: f64| {
            let mut bounds = cart.bounds();
            for axis in [0, 2] {
                bounds.min[axis] -= margin;
                bounds.max[axis] += margin;
            }
            bounds
        };
        let near = reach(0.2);
        let cart_contact = if improved { reach(1e-6) } else { near };
        let mut contacts = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(&near, |other| {
            let area = if other.is_mob() { &near } else { &cart_contact };
            if other != slot
                && (other.pool() == CARTS || other.is_mob())
                && !self.entities.removed(other)
                && (self.entities.parent(other).is_none()
                    || other.pool() == CARTS && self.entities.cart(other).vehicle == id)
                && self
                    .entities
                    .bounds(other)
                    .is_some_and(|b| intersects(&b, area))
            {
                contacts.push(other);
            }
        });
        for other in contacts {
            let other_pos = self.entities.identity(other).2;
            let cart = self.entities.cart(slot);
            let [vx, _, vz] = cart.velocity;
            let fast_rideable = cart.kind == Kind::Rideable && vx * vx + vz * vz > 0.01;
            if other.is_mob() {
                if !fast_rideable {
                    continue;
                }
                if self.entities.links.riders(id).next().is_none()
                    && self.entities.stacks(slot, other)
                {
                    self.mob_event(other, glowberry_data::game_event::ENTITY_MOUNT, pos);
                    self.pick_up_passenger(slot, other);
                } else if self.is_pushable_entity(other)
                    && self.entities_may_push(slot, other)
                    && let Some([x, z]) = super::push::push_delta(pos, other_pos)
                {
                    let cart = self.entities.cart_mut(slot);
                    cart.velocity[0] -= x;
                    cart.velocity[2] -= z;
                    cart.sync.impulse = true;
                    let mob = self.entities.mob_mut(other);
                    mob.vel[0] += x;
                    mob.vel[2] += z;
                }
                continue;
            }
            let other_cart = self.entities.cart(other);
            if cart.vehicle == other_cart.id || !self.entities_may_push(slot, other) {
                continue;
            }
            if other_cart.vehicle == id {
                // The mount initiates the contact, but its passenger supplies
                // the facing for the standard impulse.
                let pushes = if improved {
                    off_rail && cart.kind == Kind::Rideable
                } else {
                    fast_rideable
                };
                if pushes {
                    self.push_cart(other, slot, improved, 1);
                }
            } else if !improved || contacts_per_cart != 0 {
                self.push_cart(slot, other, improved, contacts_per_cart);
            }
        }
        if improved {
            return;
        }
        let cart = self.entities.cart(slot);
        let [vx, _, vz] = cart.velocity;
        if cart.kind != Kind::Rideable || vx * vx + vz * vz <= 0.01 {
            return;
        }
        for index in 0..self.players.len() {
            let player = &self.players[index];
            if player.controls.vehicle == id
                || !self.is_pushable_player(index)
                || !self.entity_player_may_push(slot, index)
                || !intersects(&near, &player.hitbox())
            {
                continue;
            }
            if let Some([x, z]) = super::push::push_delta(pos, player.position) {
                let cart = self.entities.cart_mut(slot);
                cart.sync.impulse = true;
                cart.velocity[0] -= x;
                cart.velocity[2] -= z;
            }
        }
    }

    fn push_cart(&mut self, slot: Slot, other: Slot, improved: bool, contacts_per_cart: u8) {
        let cart = self.entities.cart(slot);
        let pos = cart.pos;
        let other_cart = self.entities.cart(other);
        let other_pos = other_cart.pos;
        let Some(push) = super::push::cart_impulse(pos, other_pos) else {
            return;
        };
        let (engine, other_engine) = (cart.kind == Kind::Furnace, other_cart.kind == Kind::Furnace);
        let mut a = cart.velocity;
        let mut b = other_cart.velocity;
        if !improved {
            let yaw = f64::from(cart.rotation[0]).to_radians();
            let [dx, dz] = [other_pos[0] - pos[0], other_pos[2] - pos[2]];
            if (dx * yaw.cos() + dz * yaw.sin()).abs() < 0.8 * dx.hypot(dz) {
                return;
            }
        }
        for (i, force) in [0, 2].into_iter().zip(push) {
            let (u, v) = (a[i], b[i]);
            (a[i], b[i]) = match (engine, other_engine) {
                (true, false) => (u * 0.95, v * 0.2 + u + force),
                (false, true) => (u * 0.2 + v - force, v * 0.95),
                _ if improved => (u, (0..contacts_per_cart).fold(v, |v, _| v * 0.7 + force)),
                _ => (
                    u * 0.2 + (u + v) * 0.5 - force,
                    v * 0.2 + (u + v) * 0.5 + force,
                ),
            };
        }
        self.entities.cart_mut(slot).velocity = a;
        self.entities.cart_mut(other).velocity = b;
        self.entities.cart_mut(slot).sync.impulse = true;
        self.entities.cart_mut(other).sync.impulse = true;
    }
}
