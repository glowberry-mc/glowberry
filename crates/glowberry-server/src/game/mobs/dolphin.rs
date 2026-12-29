//! A dolphin comes up for air first. Fed, it leads the way to a wreck or a
//! ruin; otherwise it leaps, plays with whatever floats and keeps swimmers
//! company.

use super::*;
use crate::{
    effects::{Effect, EffectId},
    entity::mob::{TravelFluid, block_at, navigation::Errand},
    game::{effects::Living, ray::Ray},
    world::{World, chunk::ChunkPos},
};
use glowberry_data::{Aabb, block, villagers::MapTarget};
use std::task::Poll;
use vanilla::dolphin::{self, COMPANY, FED, GRUDGE, LOYAL, PLAYING, RESTLESS, has, set};

/// Notices a swimmer this close, and gives one up beyond `RANGE`.
const NOTICE: f64 = 10.;
const RANGE: f64 = 16.;
const BESIDE: f64 = 2.5;
const GRACE: i32 = 100;
const TOYS: f64 = 8.;
/// Goal updates between looks for a toy or tries at a leap, on average.
const TOY_CHANCE: u32 = 60;
const LEAP_CHANCE: u32 = 50;
/// Goal updates left before choosing another waypoint ahead of the boat.
const BOAT_WAIT: usize = 1;
const RUNWAY: i32 = 6;
const ARRIVED: f64 = 4.;
/// On the way to a landmark the next waypoint is up to `LEG` away, within
/// `COURSE` degrees of straight there and a block up or down. It picks another
/// once it comes within `AHEAD`.
const LEG: f64 = 16.;
const COURSE: f64 = 22.5;
const AHEAD: f64 = 12.;

/// The way to a landmark. Only dolphins that have been fed have one.
pub(crate) enum Guide {
    Searching(Box<crate::world::MapSearch>),
    Leading(BlockPos),
}

impl Guide {
    pub(crate) fn load_view(&self) -> Option<crate::world::View> {
        match self {
            Self::Searching(search) => search.load_view(),
            Self::Leading(_) => None,
        }
    }
}

fn grow(at: Aabb, by: f64) -> Aabb {
    Aabb {
        min: at.min.map(|v| v - by),
        max: at.max.map(|v| v + by),
    }
}

/// Straight there in open water, or round whatever is in the way.
fn swim_to(world: &World, mob: &Mob, feet: [f64; 3], speed: f64) -> Target {
    let pursuit = if Ray::between(mob.pos, feet).hits_collision(world) {
        Pursuit::Walk { speed }
    } else {
        Pursuit::Swim { speed }
    };
    Target {
        feet,
        eyes: None,
        pursuit: Some(pursuit),
    }
}

/// Leaps follow the nearest compass point.
fn compass(mob: &Mob) -> [i32; 2] {
    let quarter = (mob.yaw / 90.).round() as i32;
    [[0, 1], [-1, 0], [0, -1], [1, 0]][quarter.rem_euclid(4) as usize]
}

/// Water ahead at the surface, with room above it to clear.
fn runway(world: &World, mob: &Mob) -> bool {
    let ([dx, dz], from) = (compass(mob), block_at(mob.pos));
    (0..=RUNWAY).all(|ahead| {
        let at = BlockPos::new(from.x + dx * ahead, from.y, from.z + dz * ahead);
        let above = |dy| world.block(BlockPos::new(at.x, at.y + dy, at.z));
        above(0).data().fluid.is_water() && above(1).data().is_air() && above(2).data().is_air()
    })
}

impl Game {
    pub(crate) fn dolphin_goal(&mut self, slot: Slot, _: Option<Target>) -> Option<Target> {
        // Whatever stops it leading the way, its search and the chunks
        // that holds go with the entry unless it is put back below.
        let id = self.entities.mob(slot).id;
        let guide = self.entities.guides.remove(&id);
        let mob = self.entities.mob(slot);
        if mob.health <= 0. {
            return None;
        }
        let wet = mob.travel_fluid(&self.world) == Some(TravelFluid::Water);
        let damp = wet || self.world.rains_at(block_at(mob.pos));
        if dolphin::dry(self.entities.mob_mut(slot), damp) {
            self.damage_mob(slot, 1., "minecraft:dry_out", None, 0, false);
        }
        let mob = self.entities.mob_mut(slot);
        let driver = has(mob, dolphin::BOAT).then_some(mob.goal_target);
        let ahead = has(mob, dolphin::AHEAD);
        if driver.is_some() {
            set(mob, dolphin::BOAT | dolphin::AHEAD, false);
            mob.goal_target = 0;
        }
        if mob.no_ai {
            return None;
        }
        if mob.goal_update() {
            self.throw_toy(slot);
        }
        let mob = self.entities.mob(slot);
        if mob.health <= 0. || mob.vehicle != 0 || !wet {
            return None;
        }
        if dolphin::breathless(mob) {
            let [x, y, z] = mob.pos;
            if let Some(guide) = guide.filter(|_| has(mob, FED)) {
                self.entities.guides.insert(id, guide);
            }
            return Some(Target {
                feet: [x, y + 8., z],
                eyes: None,
                pursuit: Some(Pursuit::Swim { speed: 1. }),
            });
        }
        if has(mob, FED)
            && let Some(target) = self.guide(slot, guide)
        {
            return Some(target);
        }
        if let Some(course) = self.follow_boat(slot, driver, ahead) {
            return Some(course);
        }
        let mob = self.entities.mob(slot);
        if mob.goal_update() && self.rng.below(LEAP_CHANCE) == 0 && runway(&self.world, mob) {
            self.leap_out(slot);
            return None;
        }
        let foe = self.foe(slot);
        self.swim_along(slot)
            .or_else(|| self.settle_grudge(slot, foe?))
            .or_else(|| self.chase_toy(slot))
    }

    /// The driver must actually move. Steering packets alone do not count.
    fn follow_boat(&mut self, slot: Slot, driver: Option<i32>, ahead: bool) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if (driver.is_none() && !mob.goal_update())
            || mob.flags.leashed()
            || has(mob, GRUDGE | COMPANY | FED | PLAYING)
        {
            return None;
        }
        let (id, boat, distance) = self
            .players
            .iter()
            .filter_map(|player| {
                let id = player.entity_id;
                let hull = player.controls.vehicle;
                if hull == 0
                    || driver.is_some_and(|old| old != id)
                    || player.vitals.is_dead()
                    || player.game_mode == GameMode::Spectator
                    || self.entities.links.riders(hull).next() != Some(id)
                {
                    return None;
                }
                let slot = self.entities.by_id(hull)?;
                if slot.pool() != crate::entity::BOATS || self.entities.removed(slot) {
                    return None;
                }
                let boat = self.entities.boat(slot);
                if ![0, 2].into_iter().any(|i| {
                    player.position[i] != player.last_tick_position[i] || boat.velocity[i] != 0.
                }) {
                    return None;
                }
                let distance = distance_squared(mob.pos, boat.pos);
                (driver.is_some() || distance <= 36.).then_some((id, boat, distance))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))?;
        let [x, y, z] = boat.pos;
        let yaw = boat.rotation[0];
        let mob = self.entities.mob_mut(slot);
        mob.goal_target = id;
        set(mob, dolphin::BOAT, true);
        set(mob, dolphin::AHEAD, ahead);
        if mob.goal_update() {
            // The boat goal adds a move along the previous heading before
            // normal steering, even on turns where it keeps the same route.
            let before = mob.pos;
            if mob.has_path() {
                dolphin::propel(mob, if ahead { 0.01 } else { 0.015 });
            }
            let moved = crate::entity::physics::collide(&self.world, &mob.bbox(), mob.vel);
            for axis in 0..3 {
                mob.pos[axis] += moved.delta[axis];
                if moved.collided[axis] {
                    mob.vel[axis] = 0.;
                }
            }
            self.entities.refile(slot, before);
            let mob = self.entities.mob_mut(slot);
            if driver.is_none() || mob.state[BOAT_WAIT] == 0 {
                let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
                let lead = if ahead { 10. } else { -1. };
                let to = block_at([x - sin * lead, y - 1., z + cos * lead]);
                mob.set_off(&self.world, &mut self.pathfinder, to, Errand::Beside);
                // Reconsider the course every five goal updates, or on the
                // next one when switching between catching up and leading.
                let lead_next = distance < if ahead { 144. } else { 16. };
                set(mob, dolphin::AHEAD, lead_next);
                mob.state[BOAT_WAIT] = if lead_next == ahead { 4 } else { 0 };
            } else {
                mob.state[BOAT_WAIT] -= 1;
            }
        }
        Some(wander::walk(self.entities.mob(slot), 1.))
    }

    fn leap_out(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let [dx, dz] = compass(mob).map(f64::from);
        mob.vel[0] += dx * 0.6;
        mob.vel[1] += 0.7;
        mob.vel[2] += dz * 0.6;
        mob.reset_navigation();
        mob.sync.mark_urgent();
        let (pos, silent) = (mob.pos, mob.flags.silent());
        if !silent {
            self.entity_sound("minecraft:entity.dolphin.jump", pos, 1., 1.);
        }
    }

    /// The player it bears a grudge against. This is what ends the grudge.
    fn foe(&mut self, slot: Slot) -> Option<usize> {
        let mob = self.entities.mob(slot);
        if !has(mob, GRUDGE) {
            return None;
        }
        let index = self
            .players
            .iter()
            .position(|p| p.entity_id == mob.goal_target)
            .filter(|&i| hostile::attackable(&self.players[i]))
            .filter(|&i| {
                let away = distance_squared(mob.pos, self.players[i].position);
                (has(mob, LOYAL) || away < RANGE * RANGE)
                    && self.world.difficulty() != glowberry_anvil::Difficulty::Peaceful
            });
        if index.is_none() {
            let mob = self.entities.mob_mut(slot);
            mob.goal_target = 0;
            set(mob, GRUDGE | LOYAL, false);
        }
        index
    }

    /// Its strolls come before its grudges, so few chases end in a bite.
    fn settle_grudge(&mut self, slot: Slot, index: usize) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let player = &self.players[index];
        if mob.has_path() || distance_squared(mob.pos, player.position) >= RANGE * RANGE {
            return None;
        }
        if mob.goal_update() && self.rng.below(dolphin::STROLL) == 0 {
            set(self.entities.mob_mut(slot), RESTLESS, true);
            return None;
        }
        let feet = player.position;
        let reach = hostile::melee_reach(mob.bbox(), player.hitbox(), 0.8);
        if dolphin::bites(self.entities.mob_mut(slot), reach)
            && self.strike_living(slot, Living::Player(index), 3.)
        {
            let mob = self.entities.mob(slot);
            if !mob.flags.silent() {
                self.entity_sound("minecraft:entity.dolphin.attack", mob.pos, 1., 1.);
            }
        }
        Some(swim_to(&self.world, self.entities.mob(slot), feet, 1.2))
    }

    /// Whoever it swims with gets its grace, now and then again. That is
    /// never the player it bears a grudge against, but others will do.
    fn swim_along(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let grudge = has(mob, GRUDGE);
        let swimmer = |range: f64, known: bool| {
            // The grudge has the only place to keep an id.
            self.players
                .iter()
                .enumerate()
                .filter(|(_, p)| p.motion.swimming())
                .filter(|(_, p)| {
                    if p.entity_id == mob.goal_target {
                        !grudge
                    } else {
                        grudge || !known || mob.goal_target == 0
                    }
                })
                .filter(|(_, p)| p.game_mode != GameMode::Spectator && !p.vitals.is_dead())
                .map(|(i, p)| (i, distance_squared(mob.pos, p.position)))
                .filter(|(_, away)| *away < range * range)
                .min_by(|a, b| a.1.total_cmp(&b.1))
        };
        let current = has(mob, COMPANY).then(|| swimmer(RANGE, true)).flatten();
        let met = current.is_none();
        let update = mob.goal_update();
        let found = current.or_else(|| swimmer(NOTICE, false).filter(|_| update));
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        set(mob, COMPANY, found.is_some());
        if !grudge {
            mob.goal_target = found.map_or(0, |(i, _)| self.players[i].entity_id);
        }
        let (index, away) = found?;
        if (met || update && self.rng.below(6) == 0)
            && let Some(grace) = EffectId::named("minecraft:dolphins_grace")
        {
            let grace = Effect::new(grace, GRACE, 0, true);
            self.add_effect_from(Living::Player(index), grace, Some(id));
        }
        let feet = self.players[index].position;
        if away < BESIDE * BESIDE {
            return Some(Target {
                feet,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        Some(swim_to(&self.world, self.entities.mob(slot), feet, 1.))
    }

    fn chase_toy(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let keen = mob.picks_up_loot()
            && (has(mob, PLAYING)
                || (mob.goal_update() && mob.age >= 0 && self.rng.below(TOY_CHANCE) == 0));
        if !keen {
            return None;
        }
        let mut best = f64::MAX;
        let mut toy = None;
        self.entities
            .visit_items_in(&grow(mob.bbox(), TOYS), |other| {
                let item = self.entities.item(other);
                let away = distance_squared(mob.pos, item.pos);
                if !item.removed
                    && item.pickup_delay == 0
                    && away < best
                    && physics::in_water(&self.world, item.pos)
                {
                    best = away;
                    toy = Some(other);
                }
            });
        set(self.entities.mob_mut(slot), PLAYING, toy.is_some());
        let toy = toy?;
        let mob = self.entities.mob(slot);
        let feet = self.entities.item(toy).pos;
        let touch = grow(mob.bbox(), 0.25);
        if (0..3).all(|i| (touch.min[i]..touch.max[i]).contains(&feet[i])) {
            self.grab_toy(slot, toy);
            return None;
        }
        Some(swim_to(&self.world, mob, feet, 1.2))
    }

    pub(crate) fn grab_toy(&mut self, slot: Slot, toy: Slot) {
        if !self.entities.mob(slot).equipment("mainhand").is_empty() {
            return;
        }
        let item = self.entities.item_mut(toy);
        item.removed = true;
        let (item_id, stack) = (item.id, item.stack.clone());
        let mob = self.entities.mob_mut(slot);
        set(mob, PLAYING, false);
        mob.set_equipment("mainhand", &stack, Some(2.));
        let id = mob.id;
        self.gear_event(slot, &ItemStack::EMPTY, &stack);
        self.broadcast_entity(
            item_id,
            encode(&play::TakeItemEntity {
                item_entity_id: item_id,
                collector_entity_id: id,
                amount: stack.count(),
            }),
        );
        self.show_toy(id, stack);
    }

    pub(crate) fn dolphin_flop(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if !mob.on_ground
            || mob.no_ai
            || mob.health <= 0.
            || mob.vehicle != 0
            || mob.travel_fluid(&self.world) == Some(TravelFluid::Water)
        {
            return;
        }
        mob.vel[0] += self.rng.between_f64(-0.2, 0.2);
        mob.vel[1] += 0.5;
        mob.vel[2] += self.rng.between_f64(-0.2, 0.2);
        mob.yaw = self.rng.next_f32() * 360.;
        mob.head_yaw = mob.yaw;
        mob.on_ground = false;
    }

    /// It lets go on the next goal update, flicking the item ahead of it.
    fn throw_toy(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.extra.is_none() {
            return;
        }
        let stack = mob.equipment("mainhand");
        if stack.is_empty() {
            return;
        }
        let (id, pos) = (mob.id, mob.pos);
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let (rise, level) = f64::from(mob.pitch).to_radians().sin_cos();
        let turn = self.rng.next_f64() * std::f64::consts::TAU;
        let stray = self.rng.next_f64() * 0.02;
        let vel = [
            -sin * level * 0.3 + turn.cos() * stray,
            rise * 0.45,
            cos * level * 0.3 + turn.sin() * stray,
        ];
        self.entities.mob_mut(slot).strip([0]);
        self.gear_event(slot, &stack, &ItemStack::EMPTY);
        self.show_toy(id, ItemStack::EMPTY);
        self.spawn_item(pos, vel, stack, crate::entity::item::THROWN_DELAY, None);
    }

    fn show_toy(&self, id: i32, stack: ItemStack) {
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(0, stack)],
            }),
        );
    }

    /// Leads the way in legs, once a worldgen worker has found the landmark.
    fn guide(&mut self, slot: Slot, guide: Option<Guide>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let (id, pos) = (mob.id, mob.pos);
        let landmark = match guide {
            Some(Guide::Leading(at)) => at,
            Some(Guide::Searching(mut search)) => match self.world.poll_start(&mut search) {
                Poll::Pending => {
                    self.entities.guides.insert(id, Guide::Searching(search));
                    return None;
                }
                Poll::Ready(Some((ChunkPos { x, z }, _))) => BlockPos::new(x * 16, 0, z * 16),
                Poll::Ready(None) => return self.stop_guiding(slot),
            },
            None if self.world.searches_maps() => {
                let target = MapTarget {
                    structures: glowberry_data::spawns::dolphin_located(),
                    decoration: "",
                    radius: 50,
                    zoom: 0,
                    skip_known: false,
                };
                // The others wait their turn, and hold nothing meanwhile.
                let search = self.world.search_landmark(block_at(pos), target)?;
                let search = Guide::Searching(Box::new(search));
                self.entities.guides.insert(id, search);
                return None;
            }
            None => return self.stop_guiding(slot),
        };
        let [dx, dz] = [
            f64::from(landmark.x) - pos[0],
            f64::from(landmark.z) - pos[2],
        ];
        let away = dx.hypot(dz);
        if away < ARRIVED {
            return self.stop_guiding(slot);
        }
        self.entities.guides.insert(id, Guide::Leading(landmark));
        let mob = self.entities.mob(slot);
        if let Some(at) = mob.path_target()
            && (!mob.goal_update()
                || (f64::from(at.x) + 0.5 - pos[0]).hypot(f64::from(at.z) + 0.5 - pos[2]) >= AHEAD)
        {
            return Some(lead_to(at));
        }
        if !mob.goal_update() {
            return None;
        }
        // A shoal or an island ahead can call for a wide turn.
        let bearing = dz.atan2(dx);
        let at = [COURSE, 90.].into_iter().find_map(|spread| {
            (0..10).find_map(|_| {
                let turn = bearing + self.rng.between_f64(-spread, spread).to_radians();
                let reach = LEG * self.rng.next_f64().sqrt();
                let at = block_at([
                    pos[0] + turn.cos() * reach,
                    pos[1] + f64::from(self.rng.below(3)) - 1.,
                    pos[2] + turn.sin() * reach,
                ]);
                (self.world.block(at) == block::WATER).then_some(at)
            })
        })?;
        // It turns for the new waypoint at once, wherever the last leg was going.
        let mob = self.entities.mob_mut(slot);
        mob.set_off(&self.world, &mut self.pathfinder, at, Errand::Visit)
            .then(|| lead_to(at))
    }

    fn stop_guiding(&mut self, slot: Slot) -> Option<Target> {
        set(self.entities.mob_mut(slot), FED, false);
        None
    }

    pub(crate) fn feed_dolphin(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let mob = self.entities.mob_mut(slot);
        let player = &mut self.players[index];
        let held = player
            .inventory
            .slot(super::super::bows::hand_slot(player, hand));
        let item = held.item();
        if mob.health <= 0. || !tags::item::FISHES.contains(item.0) {
            return false;
        }
        let young = mob.can_grow();
        if young {
            // A tenth of its childhood, in whole seconds.
            mob.age += (-mob.age / 20 / 10).max(0) * 20;
        } else {
            set(mob, FED, true);
        }
        let (pos, silent) = (mob.pos, mob.flags.silent());
        player.statistics.used(item);
        if player.game_mode != GameMode::Creative {
            player.inventory.consume(hand == Hand::Off, 1);
        }
        if young {
            self.send_growth_particle(slot);
        }
        if !silent {
            self.entity_sound("minecraft:entity.dolphin.eat", pos, 1., 1.);
        }
        true
    }
}

fn lead_to(at: BlockPos) -> Target {
    Target {
        feet: [at.x, at.y, at.z].map(|v| f64::from(v) + 0.5),
        eyes: None,
        pursuit: Some(Pursuit::Visit {
            speed: 1.12,
            close: 1.5,
        }),
    }
}

#[cfg(test)]
pub(super) mod tests;
