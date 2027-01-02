//! Contact is detected during movement. Keep the tree in its original pools
//! until the destination is ready so a save always sees one complete tree.
use super::{
    Axis, BlockPos, ChunkPos, Dimension, Game, gateways::Route, load_exit, portal, scaled_exit,
};
use crate::entity::{
    self, Slot,
    riding::{LeadTarget, Vehicle},
    saved::StoredEntity,
};
use crate::world::View;
use glowberry_data::{Aabb, BlockState, block, property::AXIS};
use smallvec::SmallVec;

pub(in crate::game) fn pane(state: BlockState, pos: BlockPos) -> Option<Aabb> {
    let (axis, low, high) = if state == block::END_GATEWAY {
        (1, 0., 1.)
    } else if state == block::END_PORTAL {
        (1, 6. / 16., 12. / 16.)
    } else if portal::is_portal(state) {
        (
            if state.get(AXIS) == Some(Axis::X) {
                2
            } else {
                0
            },
            6. / 16.,
            10. / 16.,
        )
    } else {
        return None;
    };
    let min = [pos.x, pos.y, pos.z].map(f64::from);
    let mut shape = Aabb {
        min,
        max: min.map(|v| v + 1.),
    };
    shape.min[axis] += low;
    shape.max[axis] = min[axis] + high;
    Some(shape)
}

pub(in crate::game) struct Crossing {
    pub(in crate::game) id: i32,
    from: Dimension,
    source: ChunkPos,
    to: Dimension,
    way: Way,
    held: [ChunkPos; 2],
    delay: u8,
}

/// What a crossing goes through.
enum Way {
    Nether(portal::Gate),
    End,
    Gateway(Route),
}

impl entity::Entities {
    pub(in crate::game) fn exit_views(&self) -> impl Iterator<Item = View> + '_ {
        self.portal_exits
            .iter()
            .map(|&(center, _)| View { center, radius: 1 })
    }

    fn hold_exit(&mut self, center: ChunkPos, now: u64) {
        // Renewal moves the exit to the back, so the oldest expires first.
        let exits = &mut self.portal_exits;
        if let Some(i) = exits.iter().position(|&(pos, _)| pos == center) {
            exits.remove(i);
        } else if exits.len() == 64 {
            exits.remove(0);
        }
        exits.push((center, now + 300));
    }
}

impl Crossing {
    pub(in crate::game) fn holds(&self, dimension: Dimension, pos: ChunkPos) -> bool {
        let [low, high] = self.held;
        // Somebody touching a gateway can be in the chunk next to it.
        let gate = match &self.way {
            Way::Gateway(route) => route.source(),
            Way::Nether(_) | Way::End => self.source,
        };
        (dimension == self.from && [self.source, gate].contains(&pos))
            || (dimension == self.to
                && (low.x..=high.x).contains(&pos.x)
                && (low.z..=high.z).contains(&pos.z))
    }
}

pub(super) fn update_cooldown(
    entities: &mut entity::Entities,
    slot: Slot,
    update: impl FnOnce(u16) -> u16,
) -> u16 {
    if slot.is_mob() {
        let mob = entities.mob_mut(slot);
        let old = mob.portal_cooldown();
        let ticks = update(old);
        if old != ticks {
            mob.set_portal_cooldown(ticks);
        }
        return ticks;
    }
    let timer = match slot.pool() {
        entity::CRYSTALS => &mut entities.crystal_mut(slot).saved.portal_cooldown,
        entity::ITEMS => &mut entities.item_mut(slot).saved.portal_cooldown,
        entity::ORBS => &mut entities.orb_mut(slot).saved.portal_cooldown,
        entity::CARTS => &mut entities.cart_mut(slot).cargo.saved.portal_cooldown,
        entity::BOATS => &mut entities.boat_mut(slot).cargo.saved.portal_cooldown,
        entity::TNT => &mut entities.tnt_mut(slot).portal_cooldown,
        entity::ARROWS => &mut entities.arrow_mut(slot).portal_cooldown,
        entity::FALLING_BLOCKS => &mut entities.falling_block_mut(slot).portal_cooldown,
        entity::STANDS => &mut entities.stand_mut(slot).portal_cooldown,
        entity::FIREBALLS | entity::LARGE_FIREBALLS | entity::ICE_BALLS..=entity::WIND_CHARGES => {
            &mut entities.fireball_mut(slot).portal_cooldown
        }
        _ => return 0,
    };
    *timer = update(*timer);
    *timer
}

fn duration(entities: &entity::Entities, slot: Slot) -> u16 {
    match slot.pool() {
        entity::BOATS | entity::CARTS => 10,
        entity::ARROWS
        | entity::FIREBALLS
        | entity::LARGE_FIREBALLS
        | entity::ICE_BALLS..=entity::WIND_CHARGES => 2,
        _ if slot.is_mob() && entities.player_count(slot) > 0 => 10,
        _ => 300,
    }
}

fn piglin_chance(world: &crate::world::World) -> u32 {
    let rules = world.game_rules();
    if world.dimension().environment() == Dimension::Overworld
        && rules.get_bool("minecraft:spawn_mobs", true)
        && rules.get_bool("minecraft:spawn_monsters", true)
    {
        world.difficulty() as u32
    } else {
        0
    }
}

impl Game {
    pub(in crate::game) fn tick_portal_spawn(&mut self, mut pos: BlockPos) {
        use crate::entity::mob::{BABY_AGE, Mob, nether::ZOMBIFIED};
        use glowberry_features::random::FeatureRandom;
        let difficulty = self.world.difficulty();
        let chance = piglin_chance(&self.world);
        if chance == 0 || self.rng.below(2000) >= chance {
            return;
        }
        while pos.y > self.world.min_y() && portal::is_portal(self.world.block(pos)) {
            pos.y -= 1;
        }
        let Some(ty) = self
            .world
            .mob_registry()
            .get(glowberry_data::EntityTypeId::from_name(ZOMBIFIED).unwrap())
        else {
            return;
        };
        if !ty.has_spawn_ground(self.world.block(pos)) {
            return;
        }
        pos.y += 1;
        let uuid = crate::host::uuid().as_u128();
        let mut mob = Mob::new(
            ty,
            uuid,
            [
                f64::from(pos.x) + 0.5,
                f64::from(pos.y),
                f64::from(pos.z) + 0.5,
            ],
        );
        let mut random = FeatureRandom::new(uuid as i64);
        mob.yaw = random.next_f32() * 360.;
        mob.head_yaw = mob.yaw;
        if random.next_f32() < 0.05 {
            mob.set_age(BABY_AGE);
        }
        self.world.with_spot([pos.x, pos.y, pos.z], |spot| {
            mob.set_generated(spot, 0, difficulty, &mut random);
        });
        mob.set_portal_cooldown(300);
        mob.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_mob(mob, self.world.mob_registry());
    }

    pub(in crate::game) fn tick_portal_cooldown(&mut self, slot: Slot) {
        update_cooldown(&mut self.entities, slot, |t| t.saturating_sub(1));
    }

    pub(in crate::game) fn entity_portal(&mut self, slot: Slot, entry: Option<BlockPos>) -> bool {
        let Some(entry) = entry else { return false };
        let is_gateway = self.world.block(entry) == block::END_GATEWAY;
        if is_gateway
            && (self.entities.parent(slot).is_some()
                || !self
                    .entities
                    .bounds(slot)
                    .is_some_and(|body| self.wake_gateway(entry, &body)))
        {
            return false;
        }
        if update_cooldown(&mut self.entities, slot, |t| t) > 0 {
            let ticks = duration(&self.entities, slot);
            update_cooldown(&mut self.entities, slot, |_| ticks);
            return false;
        }
        if self.entities.parent(slot).is_some() || self.crossings.len() >= 64 {
            return false;
        }
        let from = self.dimension();
        let (to, way) = if is_gateway {
            (from, Way::Gateway(Route::new(entry)))
        } else if self.world.block(entry) == block::END_PORTAL {
            (
                if from == Dimension::End {
                    self.world.spawn_dimension()
                } else {
                    Dimension::End
                },
                Way::End,
            )
        } else {
            let to = if from == Dimension::Nether {
                Dimension::Overworld
            } else {
                Dimension::Nether
            };
            let Some(gate) = portal::Gate::around(|p| self.world.block(p), entry) else {
                return false;
            };
            (to, Way::Nether(gate))
        };
        let (id, _, [x, _, z]) = self.entities.identity(slot);
        let source = ChunkPos::containing(x, z);
        let at_once = duration(&self.entities, slot) == 2
            && !(is_gateway && slot.pool() == entity::ROCKETS)
            || slot.pool() == entity::FALLING_BLOCKS
            || is_gateway && slot.pool() == entity::CRYSTALS;
        self.crossings.push(Crossing {
            id,
            from,
            source,
            to,
            way,
            held: [source; 2],
            // Counted at the end of each tick, this one included.
            delay: if at_once { 1 } else { 2 },
        });
        true
    }

    /// Delayed gateway trips finish at the start of the traveller's next
    /// turn. It still moves at the exit, in its original place in the pass.
    pub(in crate::game) fn waiting_for_crossing(&mut self, slot: Slot) -> bool {
        let id = self.entities.identity(slot).0;
        let Some(index) = self.crossings.iter().position(|trip| trip.id == id) else {
            return false;
        };
        let trip = &self.crossings[index];
        if !matches!(trip.way, Way::Gateway(_)) || trip.delay != 1 || self.pace.is_still() {
            return true;
        }
        let mut trip = self.crossings.remove(index);
        if self.waiting_for_exit(&mut trip) {
            // The end-of-tick pass counts the current turn too.
            trip.delay = 2;
            self.crossings.insert(index, trip);
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.note_command();
        false
    }

    pub(in crate::game) fn run_crossings(&mut self) {
        let mut queue = std::mem::take(&mut self.crossings);
        #[cfg(not(target_arch = "wasm32"))]
        let waiting = queue.len();
        queue.retain_mut(|trip| self.waiting_for_exit(trip));
        #[cfg(not(target_arch = "wasm32"))]
        if queue.len() < waiting {
            self.note_command();
        }
        self.crossings = queue;
    }

    /// Retry only while waiting for the delay or for chunks. If the root
    /// was removed or mounted in the meantime its original trip is over.
    fn waiting_for_exit(&mut self, trip: &mut Crossing) -> bool {
        // A trip starts on a tick the entity would have had. What it then
        // waits for is only the disk and the workers.
        if trip.delay > 0 {
            if self.pace.is_still() {
                return true;
            }
            trip.delay -= 1;
            if trip.delay > 0 {
                return true;
            }
        }
        self.enter(trip.from);
        let Some(root) = self.entities.by_id(trip.id) else {
            return false;
        };
        if self.entities.parent(root).is_some() || self.entities.removed(root) {
            return false;
        }
        let Some(bounds) = self.entities.bounds(root) else {
            return false;
        };
        let (_, _, pos) = self.entities.identity(root);
        let width = bounds.max[0] - bounds.min[0];
        let height = bounds.max[1] - bounds.min[1];
        if trip.to == Dimension::Nether
            && !self
                .world
                .game_rules()
                .get_bool("minecraft:allow_entering_nether_using_portals", true)
        {
            let ticks = duration(&self.entities, root);
            update_cooldown(&mut self.entities, root, |_| ticks);
            return false;
        }
        self.enter(trip.to);
        let (target, turn) = if let Way::Gateway(route) = &mut trip.way {
            match self.follow_gateway(route, &mut trip.held) {
                Err(()) => return true,
                Ok(None) => return false,
                Ok(Some(target)) => (target, 0.),
            }
        } else if let Way::Nether(gate) = trip.way {
            let exit = scaled_exit(pos, trip.from, trip.to, self.world.border());
            let other = match self.exit_gate(exit, gate.axis, &mut trip.held) {
                Err(()) => return true,
                Ok(None) => return false,
                Ok(Some(other)) => other,
            };
            let mut standing = gate.standing(pos, width, height);
            if Vehicle::of(root).is_some_and(|v| !matches!(v, Vehicle::Root(_))) {
                standing[2] = 0.;
            }
            (
                other.position(standing, width, height),
                if gate.axis == other.axis { 0. } else { 90. },
            )
        } else if trip.from != Dimension::End {
            if !load_exit(
                &mut self.world,
                &mut trip.held,
                BlockPos::new(100, 50, 0),
                2,
            ) {
                return true;
            }
            self.build_end_platform();
            ([100.5, 50., 0.5], 0.)
        } else {
            let [x, y, z] = self.world.spawn().pos;
            let spawn = BlockPos::new(x, y, z);
            if !load_exit(&mut self.world, &mut trip.held, spawn, 1) {
                return true;
            }
            let Some(chunk) = self.world.loaded(ChunkPos::of_block(spawn)) else {
                return true;
            };
            let surface = chunk.height(3, (x & 15) as usize, (z & 15) as usize);
            (
                [
                    f64::from(spawn.x) + 0.5,
                    f64::from(surface),
                    f64::from(spawn.z) + 0.5,
                ],
                0.,
            )
        };
        let chunk = ChunkPos::containing(target[0], target[2]);
        if !self.world.has_entity_chunk(chunk)
            || self
                .entity_chunks
                .get(&chunk)
                .is_some_and(|state| state.failed())
        {
            return false;
        }
        if matches!(trip.way, Way::Gateway(_)) {
            self.leave_gateway(root, target);
        } else {
            self.transfer_tree(trip.id, trip.from, trip.to, target, Some(turn));
        }
        false
    }

    /// An ownerless pearl arrives at rest, even when launched with momentum.
    fn leave_gateway(&mut self, root: Slot, target: [f64; 3]) {
        // Same-level trips finish the falling block's movement step.
        // Dimension transfers take the velocity before drag.
        if root.pool() == entity::FALLING_BLOCKS {
            self.entities.falling_block_mut(root).apply_drag();
        }
        let velocity = if root.pool() == entity::PEARLS && self.entities.fireball(root).owner == 0 {
            [0.; 3]
        } else {
            self.entities.velocity(root)
        };
        self.entities.put(root, target);
        // An arrow can touch the gateway on its very first flight.
        // Its shot is heard at the exit, before it moves again.
        if root.pool() == entity::ARROWS {
            let arrow = self.entities.arrow_mut(root);
            if !arrow.has_been_shot {
                arrow.has_been_shot = true;
                let owner = arrow.owner;
                self.shot_event(owner, target);
            }
        }
        for (axis, speed) in velocity.into_iter().enumerate() {
            self.entities.set_velocity(root, axis, speed);
        }
        // An arrow finishes its flight after crossing a gateway, spending
        // the first tick here. A dimension transfer ends the flight early.
        let ticks = duration(&self.entities, root) - u16::from(root.pool() == entity::ARROWS);
        update_cooldown(&mut self.entities, root, |_| ticks);
        self.settle_entity(root, None);
        self.keep_exit(target);
        self.views_changed |= root.pool() == entity::PEARLS;
    }

    /// Keeps the chunks round an exit loaded for a while.
    fn keep_exit(&mut self, target: [f64; 3]) {
        let center = ChunkPos::containing(target[0], target[2]);
        self.entities.hold_exit(center, self.ticks);
        self.views_changed = true;
        for pos in (View { center, radius: 1 }).chunks() {
            self.world.chunk(pos);
        }
    }

    /// `portal` is how far a portal turns what it carries. Its exit chunks
    /// also stay loaded for a while, which a command's don't.
    pub(in crate::game) fn transfer_tree(
        &mut self,
        root_id: i32,
        from: Dimension,
        to: Dimension,
        target: [f64; 3],
        portal: Option<f32>,
    ) -> Option<Slot> {
        let turn = portal.unwrap_or(0.);
        // The End portal leaves everything facing west.
        let to_platform = portal.is_some() && from != to && to == Dimension::End;
        self.enter(from);
        let root = self.entities.by_id(root_id)?;
        // Riders arrive before what carries them, which sets their turn in
        // the tick.
        let mut ids = SmallVec::<[(i32, Option<i32>); 4]>::new();
        let mut waiting = SmallVec::<[(i32, Option<i32>); 4]>::new();
        waiting.push((root_id, None));
        while let Some(next) = waiting.pop() {
            ids.push(next);
            let riders = self.entities.links.riders(next.0);
            waiting.extend(riders.map(|id| (id, Some(next.0))));
        }
        ids.reverse();
        let timer = duration(&self.entities, root);
        let mut moving = Vec::with_capacity(ids.len());
        let mut uuids = SmallVec::<[uuid::Uuid; 4]>::new();
        let mut players = SmallVec::<[(i32, i32); 2]>::new();
        for &(id, parent) in &ids {
            if let Some(slot) = self.entities.by_id(id) {
                let uuid = self.entities.identity(slot).1;
                if from != to {
                    self.enter(to);
                    if !self.uuid_available(uuid) {
                        return None;
                    }
                    self.enter(from);
                }
                if self.entities.removed(slot)
                    || (slot.is_mob() && self.entities.mob(slot).health <= 0.)
                {
                    return None;
                }
                let mut value = if slot.pool() == entity::PEARLS {
                    let mut pearl = self.entities.fireball(slot).clone();
                    // The destination has no pearl ticket until its first flight step.
                    pearl.pearl_renewal = 0;
                    StoredEntity::Fireball(pearl)
                } else {
                    self.entities.snapshot_single(slot)?
                };
                if !relocate(&mut value, target, turn, to_platform) {
                    return None;
                }
                // Its command can still be running. It hears no more of it.
                if let StoredEntity::Cart(cart) = &mut value
                    && let Some(told) = self.voice.as_ref().and_then(|voice| voice.told(id))
                {
                    cart.data_mut().insert("LastOutput", told);
                }
                uuids.push(uuid::Uuid::from_u128(uuid));
                moving.push((value, id, parent));
            } else if let Some(parent) = parent
                && self.players.iter().any(|p| p.entity_id == id)
            {
                players.push((id, parent));
            } else {
                return None;
            }
        }
        // Removing the source tree prunes the old links and any unused knots.
        // The snapshots already carry the durable endpoints.
        let gone = self
            .entities
            .remove_where(|entities, s| entities.root(s) == root);
        for lead in &mut self.entities.links.leads {
            // It has gone for good, unlike one that unloaded.
            if matches!(lead.target, LeadTarget::Entity(uuid) if uuids.contains(&uuid)) {
                lead.unresolved_ticks = 100;
            }
        }
        // A round trip within a frozen tick must not leave a second flash
        // running under the same entity id when the bolt returns.
        self.bolts.retain(|bolt| !gone.contains(&bolt.id));
        self.untrack_entities(&gone);
        // Old parts can still be carrying riders. A client builds the new
        // parts from the body id, so give the whole set a fresh range.
        let mut changed = SmallVec::<[(i32, i32); 1]>::new();
        for (value, id, _) in &mut moving {
            if let StoredEntity::Mob(mob) = value
                && let Some(parts) = mob.ty.hooks.parts
            {
                let old = *id;
                let count = i32::from(parts.count());
                *id = self.next_entity_id;
                self.next_entity_id += count + 1;
                changed.push((old, *id));
                for player in &mut self.players {
                    if let Some(camera) = &mut player.camera
                        && (old..=old + count).contains(camera)
                    {
                        *camera = *id + (*camera - old);
                    }
                }
            }
        }
        let destination = |id| {
            changed
                .iter()
                .find_map(|&(old, new)| (old == id).then_some(new))
                .unwrap_or(id)
        };
        self.enter(to);
        if portal.is_some() {
            self.keep_exit(target);
        }
        let mut seats = SmallVec::<[(i32, Slot); 4]>::new();
        for (value, id, parent) in moving {
            let slot = self.install_entity(value, id);
            if let Some(parent) = parent {
                seats.push((destination(parent), slot));
            } else if portal.is_some() {
                update_cooldown(&mut self.entities, slot, |_| timer);
            }
        }
        for (parent, slot) in seats {
            if let Some(mount) = self.entities.by_id(parent) {
                self.entities.mount(mount, slot);
            }
        }
        self.transfer_observers(from);
        for (id, parent) in players {
            self.enter(from);
            let Some(index) = self.players.iter().position(|p| p.entity_id == id) else {
                continue;
            };
            let p = &mut self.players[index];
            p.controls = Default::default();
            let angles = [p.yaw + turn, p.pitch];
            let index = self.change_dimension(index, to, target, angles, false);
            self.board_player(index, destination(parent));
        }
        self.entities.by_id(destination(root_id))
    }
}

fn place<T>(at: &mut T, target: T) -> bool {
    *at = target;
    true
}

fn relocate(value: &mut StoredEntity, target: [f64; 3], turn: f32, end: bool) -> bool {
    let (pos, velocity, yaw) = match value {
        StoredEntity::Mob(m) => {
            m.head_yaw += if end { 90. - m.yaw } else { turn };
            m.sync.base = target;
            crate::entity::mob::vanilla::illager::leave_raid(m);
            (&mut m.pos, &mut m.vel, &mut m.yaw)
        }
        StoredEntity::Item(e) => {
            e.sync.base = target;
            (&mut e.pos, &mut e.vel, &mut e.yaw)
        }
        StoredEntity::Orb(e) => {
            e.target = None;
            (&mut e.pos, &mut e.velocity, &mut e.rotation[0])
        }
        StoredEntity::Boat(e) => {
            e.sync.base = target;
            (&mut e.pos, &mut e.velocity, &mut e.rotation[0])
        }
        StoredEntity::Stand(e) => {
            e.sent_pos = target;
            e.wake();
            (&mut e.pos, &mut e.vel, &mut e.yaw)
        }
        StoredEntity::Cart(e) => {
            e.sync.base = target;
            e.command_delay = entity::cart::COMMAND_DELAY;
            (&mut e.pos, &mut e.velocity, &mut e.rotation[0])
        }
        StoredEntity::Arrow(e) => (&mut e.pos, &mut e.velocity, &mut e.rotation[0]),
        StoredEntity::Fireball(e) => (&mut e.pos, &mut e.velocity, &mut e.rotation[0]),
        StoredEntity::FallingBlock(e) => (&mut e.pos, &mut e.velocity, &mut e.rotation[0]),
        StoredEntity::Tnt(e) => (&mut e.pos, &mut e.velocity, &mut e.rotation[0]),
        // Portals leave the rest alone, so only a command brings them here.
        StoredEntity::Crystal(e) => (&mut e.pos, &mut e.velocity, &mut e.rotation[0]),
        StoredEntity::Eye(e) => (&mut e.pos, &mut e.velocity, &mut e.rotation[0]),
        StoredEntity::Prop(e) => {
            e.rotation[0] += if end { 90. - e.rotation[0] } else { turn };
            let target = e.anchored(target);
            return place(&mut e.pos, target);
        }
        StoredEntity::Cloud(e) => return place(&mut e.pos, target),
        StoredEntity::OminousItem(e) => {
            e.sync = Default::default();
            return place(&mut e.pos, target);
        }
        StoredEntity::Fangs(e) => {
            e.sync = Default::default();
            return place(&mut e.pos, target);
        }
        StoredEntity::Frame(e) => return place(&mut e.anchor, entity::mob::block_at(target)),
        StoredEntity::Painting(e) => return place(&mut e.anchor, entity::mob::block_at(target)),
        StoredEntity::Cushion(e) => {
            e.move_to(target);
            e.rotation[0] += if end { 90. - e.rotation[0] } else { turn };
            return true;
        }
        StoredEntity::Tree(_) | StoredEntity::Raw(_) => return false,
    };
    *pos = target;
    let turn = if end { 90. - *yaw } else { turn };
    *yaw += turn;
    let [x, _, z] = *velocity;
    if turn == 0. {
        return true;
    }
    if turn == 90. {
        velocity[0] = -z;
        velocity[2] = x;
        return true;
    }
    // Rounding to 65,536 steps per turn matches the recorded End velocity.
    let index = (turn.to_radians() * 10_430.378) as i32;
    let (sin, cos) = (f64::from(index) * std::f64::consts::TAU / 65536.).sin_cos();
    let (sin, cos) = (f64::from(sin as f32), f64::from(cos as f32));
    velocity[0] = x * cos - z * sin;
    velocity[2] = z * cos + x * sin;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity_chunks::tests::{TestWorld, load, open_game, open_game_on_threads};
    use crate::world::wait::Wait;
    use glowberry_nbt::{Compound, Tag};
    use uuid::Uuid;

    const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

    fn gate(game: &mut Game, axis: Axis) {
        let state = block::NETHER_PORTAL.with(AXIS, axis).unwrap();
        for y in 100..103 {
            for i in 0..2 {
                let pos = if axis == Axis::X {
                    BlockPos::new(7 + i, y, 8)
                } else {
                    BlockPos::new(1, y, 1 + i)
                };
                game.world.set_block(pos, state);
            }
        }
    }

    // Prewrite the search area so the cold exit tests disk IO without
    // waiting for sixteen chunks of Nether terrain to generate.
    fn nether_fixture(game: &mut Game) {
        game.enter(Dimension::Nether);
        for x in -2..=1 {
            for z in -2..=1 {
                game.world.add_test_chunk(ChunkPos { x, z }, 0);
                game.world
                    .set_block(BlockPos::new(16 * x, 0, 16 * z), block::BEDROCK);
            }
        }
        gate(game, Axis::Z);
        game.enter(Dimension::Overworld);
    }

    /// The chunks around a portal exit or a respawn point stay loaded while
    /// a player waits for the rest. Their entities have to stay with them.
    #[test]
    fn mobs_stay_in_chunks_a_traveller_waits_for() {
        use super::super::{Arrival, Travel};
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-wait-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        let pig = |game: &mut Game| {
            let data = Compound::new().with("NoAI", true);
            game.summon("minecraft:pig", [8.5, 100., 8.5], data)
                .unwrap();
        };
        pig(&mut game);
        game.travels.push(Travel {
            conn: 1,
            from: Dimension::Nether,
            to: Dimension::Overworld,
            arrival: Arrival::EndPlatform,
            held: [ORIGIN; 2],
        });
        game.ticks = 20;
        game.finish_dimension_tick();
        assert!(game.world.loaded(ORIGIN).is_some());
        let stayed = game.entities.len();
        game.travels.clear();
        pig(&mut game);
        game.shutdown();
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        assert_eq!((stayed, game.entities.len()), (1, 2));
        game.shutdown();
    }

    #[test]
    fn portal_leads_expire_in_the_destination() {
        let trace = std::env::var("GLOWBERRY_PORTAL_LEASH")
            .ok()
            .map(|path| std::fs::read_to_string(path).unwrap());
        for (case, drop_tick) in [("playerlong", 102), ("knotlong", 104)] {
            if let Some(trace) = &trace {
                let rows = || trace.lines().filter(|row| row.starts_with(case));
                let change = |needle: &str| {
                    rows()
                        .find(|row| row.contains(needle))
                        .unwrap()
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .parse::<usize>()
                        .unwrap()
                };
                assert_eq!(change(" N entity.minecraft.cow"), 2);
                assert_eq!(
                    change(" N entity.minecraft.item leash=null 1 minecraft:lead"),
                    drop_tick
                );
                for row in rows() {
                    let tick = row
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    assert_eq!(row.contains("cow leash=null"), tick >= drop_tick);
                    assert_eq!(row.contains("leash_knot"), case == "knotlong" && tick < 103);
                    assert_eq!(
                        row.contains("leashed=true"),
                        tick < 2 || (case == "knotlong" && tick < drop_tick)
                    );
                }
            }
            for reload in [false, true] {
                replay_lead(case == "knotlong", drop_tick, reload);
            }
        }
    }

    fn replay_lead(fence: bool, drop_tick: usize, reload: bool) {
        use crate::{entity::saved::uuid_words, game::entity_chunks::tests::join_probe};
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-leads-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        gate(&mut game, Axis::X);
        nether_fixture(&mut game);
        let _rx = join_probe(&mut game, [7.5, 100., 6.5]);
        let endpoint = if fence {
            game.world
                .set_block(BlockPos::new(7, 100, 6), block::OAK_FENCE);
            Tag::int_array([7, 100, 6])
        } else {
            Tag::compound(Compound::new().with("UUID", uuid_words(game.players[0].uuid.as_u128())))
        };
        let data = Compound::new()
            .with("leash", endpoint.clone())
            .with("NoAI", true)
            .with("NoGravity", true);
        let cow = game
            .summon("minecraft:cow", [7.6, 100., 8.4], data)
            .unwrap();
        let id = game.entities.identity(cow).0;
        for tick in 1..=2 {
            game.tick_entities();
            game.run_crossings();
            game.enter(Dimension::Overworld);
            if fence && tick == 1 {
                let knot = game.entities.knots().next().unwrap().id;
                game.players[0].tracking.insert(knot);
            } else if fence {
                assert!(game.players[0].tracking.is_empty());
            }
            game.sweep_entities();
            assert_eq!(
                game.entities.len(),
                usize::from(tick == 1) * (1 + usize::from(fence))
            );
        }
        assert!(game.entities.knots().next().is_none());
        game.enter(Dimension::Nether);
        let drop_tick = drop_tick + if reload { 50 } else { 0 };
        for tick in 2..=drop_tick {
            let slot = game.entities.by_id(id).unwrap();
            if reload && tick == 52 {
                let saved = game
                    .entities
                    .snapshot_single(slot)
                    .unwrap()
                    .into_nbt()
                    .unwrap();
                assert_eq!(saved.get("leash"), Some(&endpoint));
                let restored = StoredEntity::read_counting(
                    saved,
                    game.world.mob_registry(),
                    &mut Default::default(),
                )
                .unwrap();
                game.entities.remove_where(|e, s| e.identity(s).0 == id);
                game.install_entity(restored, id);
            }
            game.tick_entities();
            game.sweep_entities();
            let cow = game.entities.mob(game.entities.by_id(id).unwrap());
            assert_eq!(
                cow.flags.leashed(),
                fence && tick < drop_tick,
                "tick {tick}"
            );
            let links = &game.entities.links;
            assert_eq!(
                game.entities.knots().count(),
                usize::from(fence && tick < drop_tick - 1),
                "tick {tick}"
            );
            assert_eq!(
                links.leads.len(),
                usize::from(tick < drop_tick),
                "tick {tick}"
            );
            if let Some(link) = links.leads.first() {
                assert_eq!(link.holder != 0, fence);
            }
            assert_eq!(
                game.entities.len(),
                1 + usize::from(tick == drop_tick) + game.entities.knots().count(),
                "tick {tick}"
            );
        }
        let item = game.entities.item(game.entities.at(1));
        assert_eq!(item.stack.item().name(), "minecraft:lead");
        assert_eq!(item.stack.count(), 1);
        assert_eq!(
            item.pos,
            game.entities.mob(game.entities.by_id(id).unwrap()).pos
        );
        game.shutdown();
    }

    #[test]
    fn only_root_contact_can_take_a_rider_through() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-rider-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        nether_fixture(&mut game);
        let passenger = Compound::new()
            .with("NoGravity", true)
            .with("NoAI", true)
            .with(
                "Passengers",
                vec![Tag::compound(
                    Compound::new().with("id", "pig").with("NoAI", true),
                )],
            );
        let cow = game
            .summon("minecraft:cow", [7.6, 100., 8.4], passenger.clone())
            .unwrap();
        game.world
            .set_block(BlockPos::new(7, 102, 8), block::NETHER_PORTAL);
        let mut rider_ticks = 4;
        let mut yaw = 90.;
        let mut cooldown = 10;
        if let Ok(path) = std::env::var("GLOWBERRY_PORTAL_REVIEW") {
            let trace = std::fs::read_to_string(path).unwrap();
            rider_ticks = trace
                .lines()
                .filter(|l| l.starts_with("rideronly ") && l.contains(" A entity.minecraft.pig "))
                .count()
                - 1;
            let arrival = |kind: &str| {
                trace
                    .lines()
                    .find(|l| l.starts_with(&format!("cartpig 2 B entity.minecraft.{kind} ")))
                    .unwrap()
            };
            yaw = arrival("pig")
                .split_whitespace()
                .nth(10)
                .unwrap()
                .parse()
                .unwrap();
            cooldown = arrival("minecart")
                .split_whitespace()
                .nth(11)
                .unwrap()
                .parse()
                .unwrap();
        }
        for _ in 0..rider_ticks {
            game.tick_entities();
            assert!(game.crossings.is_empty());
        }
        assert_eq!(
            game.entities
                .links
                .riders(game.entities.identity(cow).0)
                .count(),
            1
        );
        game.entities.remove_where(|_, _| true);
        gate(&mut game, Axis::X);
        let cart = game
            .summon("minecraft:minecart", [7.6, 100., 8.4], passenger)
            .unwrap();
        let id = game.entities.identity(cart).0;
        let rider = game.entities.links.riders(id).next().unwrap();
        game.tick_entities();
        game.run_crossings();
        game.run_crossings();
        assert_eq!(game.dimension(), Dimension::Nether);
        let cart = game.entities.by_id(id).unwrap();
        let pig = game.entities.by_id(rider).unwrap();
        assert_eq!(game.entities.root(pig), cart);
        assert_eq!(game.entities.mob(pig).yaw, yaw);
        assert_eq!(update_cooldown(&mut game.entities, cart, |t| t), cooldown);
        game.shutdown();
    }

    #[test]
    fn primed_tnt_keeps_its_offset_through_both_portals() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        for x in -1..=1 {
            for z in -1..=1 {
                game.world.add_test_chunk(ChunkPos { x, z }, 0);
            }
        }
        gate(&mut game, Axis::X);
        nether_fixture(&mut game);
        let start = [7.75, 101., 8.375];
        let slot = game
            .summon(
                "minecraft:tnt",
                start,
                Compound::new().with("NoGravity", true),
            )
            .unwrap();
        let id = game.entities.tnt(slot).id;
        for (to, expected) in [
            (Dimension::Nether, [1.375, 101., 1.75]),
            (Dimension::Overworld, start),
        ] {
            game.tick_entities();
            game.run_crossings();
            game.run_crossings();
            game.enter(to);
            let slot = game.entities.by_id(id).unwrap();
            let tnt = game.entities.tnt_mut(slot);
            assert_eq!(tnt.pos, expected);
            assert_eq!(tnt.portal_cooldown, 300);
            tnt.portal_cooldown = 0;
        }
        game.shutdown();
    }

    #[test]
    fn a_guided_shot_crosses_and_falls_without_its_target() {
        use crate::entity::{fireball, saved};
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
        crate::game::commands::console(&mut game, "difficulty normal");
        load(&mut game, ORIGIN);
        game.world.forced.set(ORIGIN, true);
        gate(&mut game, Axis::X);
        nether_fixture(&mut game);
        let pig = game
            .summon(
                "minecraft:pig",
                [14.5, 101., 8.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        let target = game.entities.mob(pig).uuid.as_u128();
        let data = Compound::new()
            .with("Target", saved::uuid_words(target))
            .with("Steps", 20)
            .with("Dir", 5i8)
            .with("TXD", 0.15);
        let shot = game
            .summon(fireball::BULLET_NAME, [7.6, 101., 8.4], data)
            .unwrap();
        let id = game.entities.fireball(shot).id;
        game.tick_entities();
        game.run_crossings();
        game.run_crossings();
        game.enter(Dimension::Nether);
        let shot = game.entities.by_id(id).unwrap();
        assert!(game.entities.fireball(shot).guided());
        assert!(game.entities.fireball(shot).portal_cooldown > 0);
        game.tick_fireball(shot);
        assert_eq!(game.entities.fireball(shot).velocity[1], -0.04);
    }

    fn waiting_ring() -> (TestWorld, Game, crate::net::OutboundReceiver, ChunkPos) {
        let (dir, mut game, packets) = crate::game::tests::joined_game();
        game.shared.config.view_distance.set(6);
        game.shared.config.simulation_distance.set(2);
        game.set_view(
            0,
            View {
                center: ORIGIN,
                radius: 2,
            },
        );
        game.finish_dimension_tick();
        let pos = ChunkPos { x: 5, z: 0 };
        assert!(game.world.forced.still(pos));
        (dir, game, packets, pos)
    }

    #[test]
    fn portal_arrivals_wake_a_waiting_ring_until_expiry() {
        let (_dir, mut game, _packets, pos) = waiting_ring();
        game.keep_exit([88., -60., 8.]);
        game.finish_dimension_tick();
        assert!(!game.world.forced.entities_wait(pos));
        game.ticks += 300;
        game.finish_dimension_tick();
        assert!(game.world.forced.still(pos));
        game.shutdown();
    }

    #[test]
    fn pearl_arrivals_wake_only_the_held_chunk_until_expiry() {
        let (_dir, mut game, _packets, pos) = waiting_ring();
        game.entities
            .pearl_holds
            .push((pos, game.world.game_time() + 1));
        game.views_changed = true;
        game.finish_dimension_tick();
        assert!(!game.world.forced.entities_wait(pos));
        assert!(game.world.forced.still(ChunkPos { x: 4, z: 0 }));
        game.world.tick();
        game.finish_dimension_tick();
        assert!(game.world.forced.still(pos));
        game.shutdown();
    }

    #[test]
    fn portal_item_ticks_until_the_last_arrival_expires() {
        for renew in [false, true] {
            let dir =
                TestWorld(std::env::temp_dir().join(format!("glowberry-exit-{}", Uuid::new_v4())));
            let mut game = open_game(&dir.0);
            load(&mut game, ORIGIN);
            gate(&mut game, Axis::X);
            nether_fixture(&mut game);
            game.enter(Dimension::Nether);
            for z in 1..=2 {
                game.world
                    .set_block(BlockPos::new(1, 99, z), block::OBSIDIAN);
            }
            let send = |game: &mut Game, item: &str| {
                game.enter(Dimension::Overworld);
                let data = Compound::new().with(
                    "Item",
                    Tag::compound(Compound::new().with("id", item).with("count", 1_i32)),
                );
                let slot = game
                    .summon("minecraft:item", [7.6, 101., 8.4], data)
                    .unwrap();
                let id = game.entities.identity(slot).0;
                game.tick_entities();
                game.run_crossings();
                game.run_crossings();
                game.enter(Dimension::Nether);
                assert!(game.entities.by_id(id).is_some());
                id
            };
            let id = send(&mut game, "minecraft:stone");
            let initial = game.entities.item(game.entities.by_id(id).unwrap()).age;
            let expiry = if renew { 320 } else { 300 };
            for tick in 1..=expiry {
                game.ticks = tick;
                game.tick_entities();
                let item = game.entities.item(game.entities.by_id(id).unwrap());
                assert_eq!(item.age, initial + tick as i16);
                assert!(game.world.has_entity_chunk(ORIGIN));
                if renew && tick == 20 {
                    send(&mut game, "minecraft:dirt");
                }
                game.finish_dimension_tick();
            }
            assert!(game.entities.is_empty());
            assert_eq!(game.world.loaded_chunks(), 0);
            // The last chunk has left the game, but IO still owns its save.
            assert!(!game.world.is_idle());
            game.flush_dimensions();
            assert!(game.world.is_idle());
            game.enter(Dimension::Overworld);
            game.ticks += 601;
            game.close_idle_dimensions();
            assert!(!game.is_open(Dimension::Nether));
            game.shutdown();
        }
    }

    #[test]
    fn portal_tree_survives_saves_on_both_sides() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-portals-{}", Uuid::new_v4())));
        let mut game = open_game_on_threads(&dir.0);
        load(&mut game, ORIGIN);
        gate(&mut game, Axis::X);
        nether_fixture(&mut game);
        let data = Compound::new().with("NoAI", true).with(
            "Passengers",
            vec![Tag::compound(
                Compound::new().with("id", "pig").with("NoAI", true),
            )],
        );
        let slot = game
            .summon("minecraft:cow", [7.6, 101., 8.4], data)
            .unwrap();
        let (id, uuid, _) = game.entities.identity(slot);
        let rider = game.entities.links.riders(id).next().unwrap();
        let pig = game
            .entities
            .identity(game.entities.by_id(rider).unwrap())
            .1;
        game.tick_entities();
        game.run_crossings();
        assert_eq!(game.crossings.len(), 1);
        game.save_and_flush();
        game.shutdown();
        let mut game = open_game_on_threads(&dir.0);
        load(&mut game, ORIGIN);
        let cow = game.entities.find_mob_by_uuid(uuid).unwrap();
        let rider = game.entities.find_mob_by_uuid(pig).unwrap();
        assert_eq!(game.entities.root(rider), cow);
        assert!(!game.entities.excluded_from_spawn_caps(cow));
        assert!(game.entities.excluded_from_spawn_caps(rider));
        game.tick_entities();
        game.run_crossings();
        assert!(!game.is_open(Dimension::Nether));
        game.run_crossings();
        assert!(game.is_open(Dimension::Nether));
        assert_eq!(game.crossings.len(), 1);
        game.enter(Dimension::Overworld);
        game.unload_chunks();
        assert_eq!(game.entities.len(), 2);
        game.enter(Dimension::Nether);
        let [low, high] = game.crossings[0].held;
        for x in low.x..=high.x {
            for z in low.z..=high.z {
                load(&mut game, ChunkPos { x, z });
            }
        }
        game.enter(Dimension::Overworld);
        let mob = game.entities.mob_mut(cow);
        mob.vel = [0.03, 0.01, 0.02];
        mob.yaw = 12.;
        mob.pitch = 5.;
        game.run_crossings();
        assert!(game.crossings.is_empty());
        let cow = game
            .entities
            .mob(game.entities.find_mob_by_uuid(uuid).unwrap());
        assert_eq!((cow.yaw, cow.pitch, cow.portal_cooldown()), (102., 5., 300));
        assert!((cow.vel[0] + 0.02).abs() < 1e-10 && (cow.vel[2] - 0.03).abs() < 1e-10);
        assert!((cow.pos[0] - 1.5).abs() < 1e-10 && (cow.pos[2] - 1.6).abs() < 1e-10);
        game.save_and_flush();
        game.ticks += 300;
        game.finish_dimension_tick();
        game.enter(Dimension::Overworld);
        game.flush_dimensions();
        game.ticks += 601;
        game.close_idle_dimensions();
        assert!(!game.is_open(Dimension::Nether));
        game.shutdown();
        let mut game = open_game_on_threads(&dir.0);
        load(&mut game, ORIGIN);
        assert!(game.entities.is_empty());
        game.enter(Dimension::Nether);
        load(&mut game, ORIGIN);
        let cow = game.entities.find_mob_by_uuid(uuid).unwrap();
        let rider = game.entities.find_mob_by_uuid(pig).unwrap();
        assert_eq!(game.entities.len(), 2);
        assert_eq!(game.entities.root(rider), cow);
        assert!(!game.entities.excluded_from_spawn_caps(cow));
        assert!(game.entities.excluded_from_spawn_caps(rider));
        assert_eq!(game.entities.mob(cow).portal_cooldown(), 300);
        game.shutdown();
    }

    #[test]
    fn a_disabled_nether_and_continued_contact_reset_the_timer() {
        use glowberry_anvil::{RuleValue, gamerules::find_rule};
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-refused-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        gate(&mut game, Axis::X);
        let rule = find_rule("minecraft:allow_entering_nether_using_portals").unwrap();
        game.world.set_game_rule(rule, RuleValue::Bool(false));
        let pig = game
            .summon(
                "minecraft:pig",
                [7.6, 100., 8.4],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        for expected in [0, 300, 300] {
            game.tick_entities();
            game.run_crossings();
            assert!(!game.is_open(Dimension::Nether));
            assert_eq!(game.entities.mob(pig).portal_cooldown(), expected);
        }
        assert!(game.entities.mob(pig).extra.is_none());
        for _ in 0..300 {
            game.tick_portal_cooldown(pig);
        }
        assert!(game.entities.mob(pig).extra.is_none());
        game.shutdown();
    }

    #[test]
    fn recorded_portal_creation_in_a_cold_nether() {
        let Ok(path) = std::env::var("GLOWBERRY_PORTAL_BLOCKS") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-exit-{}", Uuid::new_v4())));
        // The Java plot has structures disabled. With them enabled a
        // fortress occupies this exit.
        let mut game = crate::game::entity_chunks::tests::open_game_with_mobs(
            &dir.0,
            crate::entity::mob::MobRegistry::vanilla(),
            false,
        );
        load(&mut game, ORIGIN);
        gate(&mut game, Axis::X);
        game.summon(
            "minecraft:pig",
            [7.6, 100., 8.4],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
        assert!(!game.is_open(Dimension::Nether));
        if trace.starts_with("border\n") {
            for cmd in [
                "execute in minecraft:the_nether run worldborder center 6 6",
                "execute in minecraft:the_nether run worldborder set 8",
            ] {
                crate::game::commands::console(&mut game, cmd);
            }
        }
        game.tick_entities();
        let mut wait = Wait::new("the Nether exit");
        while !game.crossings.is_empty() {
            wait.on_world(&game.world);
            game.run_crossings();
            game.world.tick();
            game.install_entities();
        }
        assert_eq!(game.dimension(), Dimension::Nether);
        assert!(game.world.loaded(ORIGIN).is_some());
        for row in trace
            .lines()
            .filter_map(|line| line.strip_prefix("inside "))
        {
            let (x, inside) = row.split_once(' ').unwrap();
            let pos = BlockPos::new(x.parse().unwrap(), 64, 5);
            assert_eq!(game.world.border().contains(pos), inside == "true", "{row}");
        }
        let mut opening = 0;
        for row in trace.lines().filter(|row| row.starts_with("exit ")) {
            let mut fields = row.split_whitespace().skip(1);
            let [x, y, z] = std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
            let expected = if row.contains("nether_portal") {
                opening += 1;
                block::NETHER_PORTAL.with(AXIS, Axis::X).unwrap()
            } else {
                block::OBSIDIAN
            };
            assert_eq!(game.world.block(BlockPos::new(x, y, z)), expected, "{row}");
        }
        assert_eq!(opening, 6);
        game.shutdown();
    }

    #[test]
    fn arrow_crossing_lava_ignites_before_the_fire_countdown() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-arrow-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        game.world.forced.set(ORIGIN, true);
        game.world.set_block(BlockPos::new(3, 101, 2), block::LAVA);
        let shot = Compound::new()
            .with("NoGravity", true)
            .with("Motion", [4., 0., 0.].map(Tag::Double).to_vec());
        let slot = game
            .summon("minecraft:arrow", [1.5, 101.5, 2.5], shot)
            .unwrap();
        game.tick_entities();
        let arrow = game.entities.arrow(slot);
        assert_eq!((arrow.pos, arrow.fire), ([5.5, 101.5, 2.5], 299));
        game.shutdown();
    }

    #[test]
    fn recorded_portal_arrivals() {
        let Ok(path) = std::env::var("GLOWBERRY_PORTAL_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-travel-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        game.world.forced.set(ORIGIN, true);
        gate(&mut game, Axis::X);
        nether_fixture(&mut game);
        for name in [
            "shulker_bullet",
            "pig",
            "item",
            "experience_orb",
            "oak_boat",
            "minecart",
            "arrow",
            "snowball",
            "ender_pearl",
            "falling_block",
            "tnt",
        ] {
            game.enter(Dimension::Overworld);
            let mut nbt = Compound::new()
                .with("NoGravity", true)
                .with("Motion", [0.03, 0.01, 0.02].map(Tag::Double).to_vec())
                .with("Rotation", [12., 5.].map(Tag::Float).to_vec());
            if name == "pig" {
                nbt.insert("NoAI", true);
            }
            if name == "falling_block" {
                nbt.insert("BlockState", "minecraft:sand");
                nbt.insert("Time", 1_i32);
            }
            if name == "item" {
                nbt.insert(
                    "Item",
                    Tag::compound(
                        Compound::new()
                            .with("id", "minecraft:stone")
                            .with("count", 1_i32),
                    ),
                );
            }
            let slot = game
                .summon(&format!("minecraft:{name}"), [7.6, 101., 8.4], nbt)
                .unwrap();
            let id = game.entities.identity(slot).0;
            let line = trace
                .lines()
                .find(|l| l.starts_with(&format!("{name} ")) && l.contains(" out "))
                .unwrap();
            let tick = line
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let expected = line
                .split_whitespace()
                .rev()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap();
            game.tick_entities();
            for t in 1..=tick {
                game.run_crossings();
                game.enter(Dimension::Nether);
                assert_eq!(game.entities.by_id(id).is_some(), t == tick, "{line}");
            }
            let arrived = game.entities.by_id(id).unwrap();
            assert_eq!(
                update_cooldown(&mut game.entities, arrived, |t| t),
                expected,
                "{line}"
            );
            let nbt = game
                .entities
                .snapshot_single(arrived)
                .unwrap()
                .into_nbt()
                .unwrap();
            let actual: Vec<_> = nbt
                .double_list("Pos")
                .unwrap()
                .chain(nbt.double_list("Motion").unwrap())
                .chain(nbt.float_list("Rotation").unwrap().map(f64::from))
                .collect();
            let recorded: Vec<f64> = line
                .split_whitespace()
                .skip(4)
                .take(8)
                .map(|s| s.trim_matches(['(', ')', ',']).parse().unwrap())
                .collect();
            // Pin the existing differences in movement before the transfer.
            // NoAI still moves, boats use air drag and thrown items turn immediately.
            for i in 0..8 {
                let tolerance = if i < 6 { 1e-8 } else { 1e-4 };
                if (actual[i] - recorded[i]).abs() <= tolerance {
                    continue;
                }
                let known = match (name, i) {
                    ("pig", 1..=5) => [101.01, 1.63, -0.0182, 0.0098, 0.0273][i - 1],
                    ("oak_boat", 3) => -0.018,
                    ("oak_boat", 5) => 0.027,
                    ("snowball" | "ender_pearl", 6 | 7) => [146.30994, 15.50136][i - 6],
                    _ => panic!("{line}: unexpected arrival {actual:?}"),
                };
                assert!((actual[i] - known).abs() <= tolerance, "{line}: {actual:?}");
            }
            game.tick_portal_cooldown(arrived);
            assert_eq!(
                update_cooldown(&mut game.entities, arrived, |t| t),
                expected - 1
            );
        }
        game.shutdown();
    }

    #[test]
    fn portal_piglins_match_spawn_probe() {
        use glowberry_anvil::{Difficulty, RuleValue, gamerules::find_rule};
        use glowberry_features::random::CarverRandom;
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-portal-spawn-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        load(&mut game, ORIGIN);
        gate(&mut game, Axis::X);
        game.world
            .set_block(BlockPos::new(7, 99, 8), block::OBSIDIAN);
        assert!(block::NETHER_PORTAL.data().takes_random_ticks());
        // The Java recording uses the same 40,000 draws for each difficulty.
        for (difficulty, expected) in [
            (Difficulty::Peaceful, 0),
            (Difficulty::Easy, 15),
            (Difficulty::Normal, 32),
            (Difficulty::Hard, 46),
        ] {
            game.world.set_difficulty(difficulty);
            let mut draws = CarverRandom::new(42);
            let chance = piglin_chance(&game.world) as i32;
            assert_eq!(
                (0..40000).filter(|_| draws.below(2000) < chance).count(),
                expected
            );
        }
        let ty = game
            .world
            .mob_registry()
            .get(glowberry_data::EntityTypeId::from_name("minecraft:zombified_piglin").unwrap())
            .unwrap();
        for (state, valid) in [
            (block::OBSIDIAN, true),
            (block::MAGMA_BLOCK, true),
            (block::GLASS, false),
            (block::OAK_SLAB, false),
            (block::AIR, false),
        ] {
            assert_eq!(ty.has_spawn_ground(state), valid);
        }
        game.rng = crate::rng::Rng::seeded(42);
        for _ in 0..40000 {
            game.tick_portal_spawn(BlockPos::new(7, 101, 8));
            if !game.entities.is_empty() {
                break;
            }
        }
        let mob = game.entities.mob(game.entities.at(0));
        assert_eq!(mob.type_id.name(), "minecraft:zombified_piglin");
        assert_eq!((mob.pos, mob.portal_cooldown()), ([7.5, 100., 8.5], 300));
        for name in ["minecraft:spawn_mobs", "minecraft:spawn_monsters"] {
            let rule = find_rule(name).unwrap();
            game.world.set_game_rule(rule, RuleValue::Bool(false));
            assert_eq!(piglin_chance(&game.world), 0);
            game.world.set_game_rule(rule, RuleValue::Bool(true));
        }
        game.enter(Dimension::Nether);
        assert_eq!(piglin_chance(&game.world), 0);
        game.shutdown();
    }
}
