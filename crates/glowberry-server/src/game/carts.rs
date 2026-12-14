//! Cart actions run on the cart's turn in the entity list. A block hopper
//! below it gets its normal turn later in the block entity phase.
use super::{
    Game, Player,
    explosion::{Explosion, Interaction, Source},
    mobs::distance_to_box,
    redstone::Present,
};
use crate::{
    block::{BlockWorld, Effect, rails},
    entity::{
        CARTS, Slot,
        cart::{Cart, Kind},
        intersects,
        item::BLOCK_DROP_DELAY,
        mob::block_at,
    },
    inventory,
    world::chunk::ChunkPos,
};
use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, ItemId, SoundEventId, block, property::POWERED, tags};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{BlockPos, Hand, Sound},
        play::{self, EntityData, GameMode},
    },
};
use smallvec::SmallVec;
use uuid::Uuid;

pub(super) mod storage;
#[cfg(test)]
mod tests;
mod tracking;
pub(super) use tracking::pairing;

impl Cart {
    pub(in crate::game) fn from_item(
        held: &ItemStack,
        pos: BlockPos,
        state: glowberry_data::BlockState,
    ) -> Option<Self> {
        let kind = Kind::parse(held.item().name())?;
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
        if let Some(Some(glowberry_protocol::item::Component::Text(name))) =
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
        if !rails::is_rail(state) || !player.game_mode.may_build() {
            return false;
        }
        let held = if hand == Hand::Main {
            player.inventory.main_hand()
        } else {
            player.inventory.off_hand()
        };
        let Some(cart) = Cart::from_item(held, pos, state) else {
            return false;
        };
        let consume = player.game_mode != GameMode::Creative;
        self.spawn_cart(cart);
        if consume {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        true
    }

    pub(super) fn spawn_cart(&mut self, mut cart: Cart) {
        cart.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_cart(cart);
    }

    pub(super) fn reachable_cart(&self, index: usize, id: i32) -> Option<Slot> {
        let player = &self.players[index];
        let slot = self.entities.by_id(id)?;
        if slot.pool() != CARTS
            || self.entities.removed(slot)
            || !player.tracking.contains(&id)
            || player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
        {
            return None;
        }
        (distance_to_box(
            player.actor().eye_position(),
            self.entities.cart(slot).bounds(),
        ) < 36.)
            .then_some(slot)
    }

    pub(super) fn interact_cart(&mut self, index: usize, slot: Slot, hand: Hand) {
        let cart = self.entities.cart(slot);
        let id = cart.id;
        let player = &self.players[index];
        match cart.kind {
            Kind::Rideable
                if !player.sneaking
                    && player.controls.vehicle == 0
                    && player.sleep.bed.is_none()
                    && self.entities.links.riders(id).next().is_none() =>
            {
                self.board_player(index, id);
                self.send_seats(id);
                let player = &mut self.players[index];
                player.last_tick_position = player.position;
                player.known_movement = [0.; 3];
                player.vitals.fall_distance = 0.;
            }
            Kind::Chest | Kind::Hopper => self.open_cart(index, slot),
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

    fn eject_cart(&mut self, id: i32) {
        let riders: SmallVec<[_; 1]> = self.entities.links.riders(id).collect();
        for rider in riders {
            if let Some(index) = self.players.iter().position(|p| p.entity_id == rider) {
                self.dismount(index);
            } else {
                self.unseat(rider);
            }
        }
    }

    pub(super) fn hurt_cart(&mut self, slot: Slot, damage: f32, creative: bool, explosion: bool) {
        let cart = self.entities.cart_mut(slot);
        if cart.removed
            || !creative && cart.data().and_then(|n| n.bool("Invulnerable")) == Some(true)
        {
            return;
        }
        cart.hurt += damage * 10.;
        cart.hurt_ticks = 10;
        cart.hurt_reversed ^= true;
        cart.sync.dirty = true;
        if !creative && cart.hurt <= 40. {
            return;
        }
        if !creative
            && cart.kind == Kind::Tnt
            && (explosion || cart.velocity[0].hypot(cart.velocity[2]) >= 0.1)
        {
            if cart.fuse < 0 {
                let fuse = (self.rng.below(20) + self.rng.below(20)) as i32;
                self.prime_cart(slot, fuse);
            }
            return;
        }
        self.destroy_cart(slot, !creative);
    }

    /// Creative breaks and /kill release the inventory without the cart item.
    pub(super) fn destroy_cart(&mut self, slot: Slot, drop_cart: bool) {
        let cart = self.entities.cart_mut(slot);
        let (id, pos, kind) = (cart.id, cart.pos, cart.kind);
        cart.removed = true;
        self.eject_cart(id);
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:entity_drops", true)
        {
            return;
        }
        self.unpack_cart(slot, 0.);
        if let Some(items) = self.entities.cart_mut(slot).items.take() {
            for mut stack in items.into_vec().into_iter().filter(|s| !s.is_empty()) {
                // Pieces of one slot share an origin but scatter independently.
                let offset = pos.map(|v| v + self.rng.next_f64() * 0.75);
                let origin = [offset[0] - 0.375, offset[1], offset[2] - 0.375];
                while !stack.is_empty() {
                    let part = inventory::take(&mut stack, self.rng.between(10, 30) as i32);
                    let velocity = [0., 0.2, 0.]
                        .map(|v| v + 0.11485 * (self.rng.next_f64() - self.rng.next_f64()));
                    self.spawn_item(origin, velocity, part, BLOCK_DROP_DELAY, None);
                }
            }
        }
        if drop_cart {
            let item = ItemId::from_name(kind.name())
                .or_else(|| ItemId::from_name("minecraft:minecart"))
                .unwrap();
            self.mob_drop(pos, ItemStack::new(item, 1, None));
        }
    }

    fn prime_cart(&mut self, slot: Slot, fuse: i32) {
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:tnt_explodes", true)
        {
            return;
        }
        let cart = self.entities.cart_mut(slot);
        cart.fuse = fuse;
        let (id, position) = (cart.id, cart.pos);
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 10,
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

    fn explode_cart(&mut self, slot: Slot, speed: f64) {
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
                cause_id: None,
                silent: false,
            }),
        };
        self.explode(blast);
    }

    pub(super) fn tick_cart(&mut self, slot: Slot) {
        let cart = self.entities.cart(slot);
        let (id, before, kind) = (cart.id, cart.pos, cart.kind);
        if cart.removed
            || cart.vehicle != 0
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
        let powered = path.activator == Some(true);
        if kind == Kind::Rideable && powered {
            self.eject_cart(id);
            let cart = self.entities.cart_mut(slot);
            if cart.hurt_ticks == 0 {
                cart.hurt_ticks = 10;
                cart.hurt = 50.;
                cart.hurt_reversed ^= true;
            }
            cart.sync.dirty = true;
        }
        self.cart_contacts(slot, limit.is_some(), path.contacts);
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
            self.unpack_cart(slot, 0.);
            let view = Present {
                entities: &self.entities,
                players: &self.players,
            };
            let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes)
                .with_entities(&view);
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
                    self.prime_cart(slot, 80);
                }
                let cart = self.entities.cart_mut(slot);
                if path.landed >= 3. {
                    self.explode_cart(slot, path.landed / 10.);
                } else if cart.fuse == 0 || path.impact && speed >= 0.1 {
                    self.explode_cart(slot, speed);
                } else if cart.fuse > 0 {
                    cart.fuse -= 1;
                }
            }
            Kind::Spawner => self.tick_spawner(block_at(pos), Some(slot)),
            Kind::Command if powered => self.run_cart_command(slot),
            _ => {}
        }
    }

    fn run_cart_command(&mut self, slot: Slot) {
        let cart = self.entities.cart(slot);
        if cart.command_delay != 0
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:command_blocks_work", true)
        {
            return;
        }
        let now = self.world.game_time();
        let data = cart.data();
        if data.and_then(|n| n.long("LastExecution")) == Some(now) {
            return;
        }
        // Both LOAD and operator summons execute regardless of allow_op_features.
        let command = data
            .and_then(|n| n.str("Command"))
            .unwrap_or_default()
            .to_owned();
        let (id, origin) = (cart.id, cart.pos);
        let success = !command.is_empty() && super::commands::cart_command(self, origin, &command);
        if let Some(slot) = self.entities.by_id(id) {
            let cart = self.entities.cart_mut(slot);
            cart.command_delay = 4;
            let data = cart.data_mut();
            data.insert("SuccessCount", i32::from(success));
            if data.bool("UpdateLastExecution") != Some(false) {
                data.insert("LastExecution", now);
            }
        }
    }
}

impl Game {
    fn cart_contacts(&mut self, slot: Slot, improved: bool, contacts_per_cart: u8) {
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
                && self.entities.parent(other).is_none()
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
            if other.is_mob()
                && cart.kind == Kind::Rideable
                && vx * vx + vz * vz > 0.01
                && self.entities.links.riders(id).next().is_none()
            {
                self.entities.mount(slot, other);
                self.send_seats(id);
                continue;
            }
            let Some(push) = impulse(pos, other_pos) else {
                continue;
            };
            if other.is_mob() {
                for (i, force) in [0, 2].into_iter().zip(push) {
                    self.entities.cart_mut(slot).velocity[i] -= force;
                    self.entities.mob_mut(other).vel[i] += force * 0.25;
                }
                continue;
            }
            if improved && contacts_per_cart == 0 {
                continue;
            }
            let other_cart = self.entities.cart(other);
            let (engine, other_engine) =
                (cart.kind == Kind::Furnace, other_cart.kind == Kind::Furnace);
            let mut a = cart.velocity;
            let mut b = other_cart.velocity;
            if !improved {
                let yaw = f64::from(cart.rotation[0]).to_radians();
                let [dx, dz] = [other_pos[0] - pos[0], other_pos[2] - pos[2]];
                if (dx * yaw.cos() + dz * yaw.sin()).abs() < 0.8 * dx.hypot(dz) {
                    continue;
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
        if improved {
            return;
        }
        for player in &self.players {
            if player.controls.vehicle == id
                || player.game_mode == GameMode::Spectator
                || !intersects(&near, &player.hitbox())
            {
                continue;
            }
            let [dx, dz] = [0, 2].map(|i| player.position[i] - pos[i]);
            let distance = dx.abs().max(dz.abs()).sqrt();
            if distance >= 0.1 && self.entities.cart(slot).velocity != [0.; 3] {
                let scale = f64::from(0.05_f32) / (distance * distance.max(1.));
                let cart = self.entities.cart_mut(slot);
                cart.sync.impulse = true;
                cart.velocity[0] -= dx * scale;
                cart.velocity[2] -= dz * scale;
            }
        }
    }
}

fn impulse(from: [f64; 3], to: [f64; 3]) -> Option<[f64; 2]> {
    let [x, z] = [0, 2].map(|i| to[i] - from[i]);
    let d = x.hypot(z);
    if d < 0.01 {
        return None;
    }
    let scale = f64::from(0.05_f32) / (d * d.max(1.));
    Some([x * scale, z * scale])
}
