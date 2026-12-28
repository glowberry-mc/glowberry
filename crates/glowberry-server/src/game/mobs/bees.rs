//! Flight, pollination and defence on the entity tick. The hive clock runs
//! later, with the block entities, so an emerging bee moves next tick.

mod hive;
#[cfg(test)]
mod tests;
#[cfg(test)]
use hive::hive_data;

use super::{Game, Mob, Pursuit, Slot, StoredEntity, Target, distance_squared, hostile, nearest};
use crate::{
    block::{self},
    effects::{Effect, EffectId},
    entity::{
        intersects,
        mob::{
            FlightGoal, TravelFluid, anger, approach_angle, block_at, heading,
            vanilla::bee::{self, Flight},
        },
    },
    game::{effects::Living, ray::Ray},
    world::World,
};
use glowberry_data::{
    Aabb, BlockState,
    property::{Direction, FACING},
    tags,
};
use glowberry_protocol::packets::block::{BlockPos, Hand};
use smallvec::SmallVec;

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|c| f64::from(c) + 0.5)
}

fn is_hive(state: BlockState) -> bool {
    tags::block::BEEHIVES.contains(state.block().0)
}

fn flower(state: BlockState) -> bool {
    tags::block::BEE_ATTRACTIVE.contains(state.block().0) && state.get_str("half") != Some("lower")
}

fn find_flower(world: &World, here: BlockPos) -> Option<BlockPos> {
    // Workers search outwards in block steps. At equal distances the
    // western column comes first, and the southern flower within a column.
    nearest(world, here, [5; 2], flower, |p| {
        let steps = here.x.abs_diff(p.x) + here.y.abs_diff(p.y) + here.z.abs_diff(p.z);
        Some((steps, p.x, std::cmp::Reverse(p.z)))
    })
}

enum Aim {
    Waypoint(f64),
    Flower,
    Hover,
}

/// Face the target before accelerating. Turning changes the direction of
/// thrust, leaving the worker's momentum to carry it past a narrow gap.
fn approach(mob: &mut Mob, to: [f64; 3], aim: Aim) {
    if mob.ty.hooks.flight == Some(FlightGoal::Pollinate) && !mob.flags.no_gravity() {
        mob.flags.set_no_gravity();
        mob.sync.dirty = true;
    }
    let [x, y, z] = mob.pos;
    let [dx, dy, dz] = [to[0] - x, to[1] - y, to[2] - z];
    let horizontal = dx.hypot(dz);
    if horizontal > 0.01 || matches!(aim, Aim::Flower) {
        mob.yaw = approach_angle(mob.yaw, heading(dx, dz), 90.0);
        mob.head_yaw = mob.yaw;
    }
    mob.pitch = approach_angle(mob.pitch, (-dy).atan2(horizontal).to_degrees() as f32, 20.0);
    let flying_speed = mob
        .registered_attribute("minecraft:flying_speed")
        .unwrap_or_default();
    let acceleration = 0.02 * flying_speed;
    let speed = match aim {
        Aim::Waypoint(speed) => speed,
        // Workers slow to their pollination speed on the final approach.
        Aim::Flower => 0.35,
        Aim::Hover => {
            // Brake near the hover point. Mob::tick applies air drag.
            let thrust = acceleration * 0.35;
            for (velocity, delta) in mob.vel.iter_mut().zip([dx, dy, dz]) {
                let desired = (delta * 0.25).clamp(-thrust / 0.09, thrust / 0.09);
                *velocity += (desired - *velocity).clamp(-thrust, thrust);
            }
            return;
        }
    };
    // From rest on the ground, vanilla moves 0.09 blocks at speed 0.3
    // and 0.04 at 0.2. Lift and forward thrust follow the same square.
    // In the air, forward and vertical inputs of equal size are scaled back
    // to unit length together, which caps the thrust of a fast flight.
    let push = if mob.on_ground {
        (mob.speed() * speed).powi(2)
    } else {
        0.02 * (flying_speed * speed).min(std::f64::consts::FRAC_1_SQRT_2)
    };
    let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
    mob.vel[0] -= sin * push;
    // A bee level with its target pushes down, so one that lands runs along
    // the ground instead of taking off again.
    mob.vel[1] += if dy > 0.0 { push } else { -push };
    mob.vel[2] += cos * push;
}

/// An angry bee checks whether to start its attack on one goal update in
/// every 20 ticks of its life. Until then it wanders as before.
fn attack_check(mob: &Mob) -> bool {
    mob.goal_update() && mob.ticks % 20 < 2
}

impl Game {
    /// A wither rose poisons even a bee that has already been fed.
    pub(crate) fn offer_bee_rose(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let player = &mut self.players[index];
        let item = player
            .inventory
            .slot(super::super::bows::hand_slot(player, hand))
            .item();
        if item.name() != "minecraft:wither_rose" {
            return false;
        }
        player.statistics.used(item);
        self.spend_food(index, hand == Hand::Off, item);
        let wither = EffectId::named("minecraft:wither").unwrap();
        self.add_effect(Living::Mob(slot), Effect::new(wither, 40, 0, true));
        true
    }

    pub(crate) fn bee_hurt_by(&mut self, slot: Slot, index: usize) {
        // A hit before the first turn hurts, but never starts retaliation.
        if self.entities.mob(slot).ticks != 0 {
            self.queue_neutral_anger(slot, index);
        }
    }

    pub(crate) fn alert_bees(&mut self, slot: Slot, index: usize) {
        let pos = self.entities.mob(slot).pos;
        for mate in self.nearby_bees(Some(slot), pos, 16.0) {
            self.alert_neutral_mate(mate, index);
        }
    }

    fn nearby_bees(
        &self,
        source: Option<Slot>,
        [x, y, z]: [f64; 3],
        radius: f64,
    ) -> SmallVec<[Slot; 8]> {
        let bounds = Aabb {
            min: [x - radius, y - 6.0, z - radius],
            max: [x + radius, y + 6.0, z + radius],
        };
        let mut nearby = SmallVec::<[Slot; 8]>::new();
        self.entities.visit_sections(&bounds, |slot| {
            if Some(slot) != source && slot.is_mob() {
                let mob = self.entities.mob(slot);
                if mob.type_id.name() == bee::NAME
                    && intersects(&bounds, &mob.bbox())
                    && if source.is_some() {
                        !self.neutral_mate_busy(mob)
                    } else {
                        anger(mob).is_none()
                    }
                {
                    nearby.push(slot);
                }
            }
        });
        nearby
    }

    /// A bee takes its target as its anger starts, but its attack waits for
    /// the next check. If the bee takes it on a check tick, that check only
    /// counts the bee's current route as one to the player's block, so the
    /// attack later keeps flying it. Another hit changes neither the
    /// wait nor the attack, and nor does anger at a player it cannot target.
    pub(crate) fn bee_anger_activated(&mut self, slot: Slot, index: usize) {
        let acquired = self.acquire_on_activate(slot, index);
        let mob = self.entities.mob_mut(slot);
        if !acquired || bee::has(mob, bee::ATTACK) {
            return;
        }
        bee::set_attack(mob, bee::ATTACK_TAKEN);
        if attack_check(mob) {
            mob.retarget_path(block_at(self.players[index].position));
        }
    }

    fn defend(&mut self, slot: Slot, flight: &mut Flight) -> bool {
        let range = self.entities.mob(slot).follow_range();
        let Some(index) = self.neutral_player_target(slot, range) else {
            bee::set_attack(self.entities.mob_mut(slot), 0);
            return false;
        };
        let victim = Living::Player(index);
        let (target, eyes, bounds) = self.melee_target(victim);
        let mob = self.entities.mob_mut(slot);
        let close = distance_squared(mob.pos, eyes) < 4.0;
        bee::set(mob, bee::ROLLING, close);
        flight.progress = 0;
        let start = !bee::has(mob, bee::ATTACKING);
        if start {
            if bee::has(mob, bee::ATTACK_TAKEN) || !attack_check(mob) {
                bee::set_attack(mob, bee::ATTACK_WAITING);
                self.wander_in_air(slot);
                return true;
            }
            bee::set_attack(mob, bee::ATTACKING);
        }
        if hostile::melee_reach(mob.bbox(), bounds, 0.8)
            && !Ray::between(mob.pos, eyes).hits_collision(&self.world)
            && self.strike_living(slot, victim, 2.0)
        {
            self.clear_neutral_anger(slot);
            let mob = self.entities.mob_mut(slot);
            bee::set(mob, bee::STUNG, true);
            if !mob.flags.silent() {
                self.entity_sound(
                    "minecraft:entity.bee.sting",
                    self.entities.mob(slot).pos,
                    1.0,
                    1.0,
                );
            }
        } else {
            let mob = self.entities.mob_mut(slot);
            mob.chase_melee(
                &self.world,
                &mut self.pathfinder,
                target.feet,
                start,
                &mut self.rng,
            );
            if let Some(step) = mob.follow_path(&self.world, 1.4) {
                approach(mob, step.point, Aim::Waypoint(1.4));
            }
        }
        true
    }

    // Workers sharing a flower jostle one another. Apply each bee's
    // share of the separation as it moves, easing off at the edge.
    fn separate_bees(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let mut velocity = mob.vel;
        let bounds = mob.bbox();
        self.entities.visit_sections(&bounds, |other| {
            if other == slot || !other.is_mob() {
                return;
            }
            let neighbour = self.entities.mob(other);
            if neighbour.type_id != mob.type_id || !intersects(&bounds, &neighbour.bbox()) {
                return;
            }
            let dx = mob.pos[0] - neighbour.pos[0];
            let dz = mob.pos[2] - neighbour.pos[2];
            let distance = dx.abs().max(dz.abs());
            if distance >= 0.01 {
                let overlap = (mob.dimensions()[0] + neighbour.dimensions()[0]) * 0.5 - distance;
                let push = 0.2 * overlap;
                velocity[0] += dx * push;
                velocity[2] += dz * push;
            }
        });
        self.entities.mob_mut(slot).vel = velocity;
    }

    pub(super) fn fly_bee(&mut self, slot: Slot, target: Option<Target>) -> bool {
        let mob = self.entities.mob_mut(slot);
        if mob.health <= 0.0 || mob.no_ai {
            mob.reset_navigation();
            return false;
        }
        // A bee has no sound variant. Its spare byte counts consecutive
        // wet ticks independently of air supply and is never inherited.
        let wet_ticks = if mob.travel_fluid(&self.world) == Some(TravelFluid::Water) {
            mob.voice.saturating_add(1)
        } else {
            0
        };
        mob.voice = wet_ticks;
        if wet_ticks > 20 {
            self.damage_mob(slot, 1., "minecraft:drown", None, 0, false);
            let mob = self.entities.mob_mut(slot);
            if mob.health <= 0. {
                mob.reset_navigation();
                return false;
            }
        }
        self.entities.mob_mut(slot).clear_drift();
        self.separate_bees(slot);
        let mob = self.entities.mob(slot);
        let mut flight = Flight::of(mob);
        flight.excluded = flight.excluded.saturating_sub(1);
        flight.search_delay = flight.search_delay.saturating_sub(1);
        let nectar = bee::has(mob, bee::NECTAR);
        let stung = bee::has(mob, bee::STUNG);
        let pos = mob.pos;
        if !nectar {
            flight.elapsed = flight.elapsed.saturating_add(1);
        }
        if stung {
            flight.progress = flight.progress.saturating_add(1);
            if mob.ticks.wrapping_add(1).is_multiple_of(5)
                && self
                    .rng
                    .below(u32::from(1200_u16.saturating_sub(flight.progress).max(1)))
                    == 0
            {
                self.damage_mob(slot, f32::MAX, "minecraft:generic", None, 0, true);
                return false;
            }
        }
        if !stung && self.defend(slot, &mut flight) {
            flight.store(self.entities.mob_mut(slot));
            return false;
        }
        if let Some(target) = target.filter(|t| t.pursuit.is_some()) {
            let mut to = target.feet;
            to[1] = target.eyes.unwrap_or(to[1]) + 0.1;
            if distance_squared(pos, to) > 1.0 {
                self.fly_to(slot, to, 1.25);
            } else {
                self.entities.mob_mut(slot).reset_navigation();
            }
        } else if !stung
            && (nectar || hive::shelter(&self.world) || flight.elapsed > 3600)
            && flight.excluded == 0
        {
            if nectar && flight.crops < 10 && self.rng.below(30) == 0 {
                self.pollinate_crops(block_at(pos), &mut flight);
            }
            if self.return_home(slot, &mut flight) {
                return true;
            }
        } else if !stung && !nectar && !self.world.rain_falling() {
            // The first flower search is delayed even with a remembered flower.
            if flight.elapsed == 1 {
                flight.search_delay = self.rng.between(20, 60) as u8;
            }
            if flight.search_delay == 0 {
                self.visit_flower(slot, &mut flight);
            } else {
                self.wander_in_air(slot);
            }
        } else {
            self.wander_in_air(slot);
        }
        flight.store(self.entities.mob_mut(slot));
        false
    }

    /// False once a route search has failed on a goal update.
    pub(super) fn fly_to(&mut self, slot: Slot, destination: [f64; 3], speed: f32) -> bool {
        let mob = self.entities.mob_mut(slot);
        if block_at(mob.pos) == block_at(destination) {
            mob.reset_navigation();
            approach(mob, destination, Aim::Waypoint(speed.into()));
            return true;
        }
        let target = Target {
            feet: destination,
            eyes: None,
            pursuit: Some(Pursuit::Visit { speed, close: 0.0 }),
        };
        if let Some(step) = mob.navigate(
            &self.world,
            &mut self.pathfinder,
            Some(&target),
            &mut self.rng,
        ) {
            approach(mob, step.point, Aim::Waypoint(speed.into()));
            true
        } else {
            !mob.goal_update()
        }
    }

    pub(super) fn wander_in_air(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if let Some(step) = mob.navigate(&self.world, &mut self.pathfinder, None, &mut self.rng) {
            approach(mob, step.point, Aim::Waypoint(1.0));
        }
    }

    fn return_home(&mut self, slot: Slot, flight: &mut Flight) -> bool {
        let mob = self.entities.mob_mut(slot);
        let available = |pos| hive::occupants(&self.world, pos).len() < 3;
        let mut home = bee::home(mob).filter(|&p| {
            distance_squared(mob.pos, centre(p)) < 32.0 * 32.0
                && is_hive(self.world.block(p))
                && available(p)
        });
        if home.is_none() && flight.search_delay == 0 && mob.goal_update() {
            home = nearest(&self.world, block_at(mob.pos), [20; 2], is_hive, |pos| {
                let distance = distance_squared(mob.pos, centre(pos));
                (distance <= 20.0 * 20.0 && available(pos)).then_some(distance)
            });
            flight.search_delay = 200;
        }
        bee::set_home(mob, home);
        let Some(home) = home else {
            self.wander_in_air(slot);
            return false;
        };
        if distance_squared(mob.pos, centre(home)) < 4.0 {
            return self.enter_hive(slot, home);
        }
        let facing = self
            .world
            .block(home)
            .get(FACING)
            .unwrap_or(Direction::North);
        let front = block::relative(home, facing);
        let destination = centre(front);
        // A failed local route means the entrance is blocked, even
        // if the worker is still moving. Discard an interrupted flower
        // visit when heading for shelter without nectar.
        let flying = self.fly_to(slot, destination, 1.0);
        let mob = self.entities.mob_mut(slot);
        flight.progress = if bee::has(mob, bee::NECTAR) {
            flight.progress + 1
        } else {
            0
        };
        if !flying || flight.progress > 600 {
            mob.reset_navigation();
            bee::set_home(mob, None);
            flight.search_delay = 200;
            flight.progress = 0;
        }
        false
    }

    fn visit_flower(&mut self, slot: Slot, flight: &mut Flight) {
        let mob = self.entities.mob_mut(slot);
        let remembered = bee::flower(mob).filter(|&pos| flower(self.world.block(pos)));
        if remembered.is_none() {
            flight.progress = 0;
        }
        if flight.progress == 0 {
            if !mob.goal_update() {
                return;
            }
            flight.hovering = 0;
            // The route establishes whether the flower is reachable. The
            // final approach steers directly, so a worker can still get
            // caught against glass beside an opening.
            let local = find_flower(&self.world, block_at(mob.pos)).filter(|&plant| {
                let target = if self.world.block(plant).data().collision.boxes().is_empty() {
                    plant
                } else {
                    block::relative(plant, Direction::Up)
                };
                self.pathfinder.can_reach_place(&self.world, mob, target)
            });
            let Some(plant) = local else {
                bee::set_flower(mob, remembered);
                flight.search_delay = self.rng.between(20, 60) as u8;
                self.wander_in_air(slot);
                return;
            };
            // The search clock restarts on the first tick of an attempt,
            // even when glass prevents the worker from reaching the flower.
            flight.elapsed = 1;
            bee::set_flower(mob, Some(plant));
            mob.reset_navigation();
        }
        let plant = bee::flower(mob).expect("active flower visit");
        // Once a worker spots a flower it flies straight towards it. Glass
        // can interrupt the approach for the full 600 ticks of a visit.
        if flight.progress >= 600 {
            bee::set_flower(mob, None);
            flight.progress = 0;
            flight.search_delay = 200;
            return;
        }
        flight.progress += 1;
        let mut destination = centre(plant);
        destination[1] += 0.1;
        if !self.world.block(plant).data().collision.boxes().is_empty() {
            destination[1] += 0.5;
        }
        // Workers sharing a flower still gather nectar when a neighbour
        // pushes them away from the centre, up to a block from the hover point.
        if distance_squared(mob.pos, destination) < 1.0 {
            mob.reset_navigation();
            flight.hovering += 1;
            if flight.hovering.is_multiple_of(60) && !mob.flags.silent() {
                let pos = mob.pos;
                self.entity_sound("minecraft:entity.bee.pollinate", pos, 1.0, 1.0);
            }
            if flight.hovering > 400 && self.rng.below(5) == 0 {
                bee::set(self.entities.mob_mut(slot), bee::NECTAR, true);
                flight.elapsed = 0;
                flight.crops = 0;
                flight.progress = 0;
                flight.search_delay = 0;
                return;
            }
            let angle = f64::from(flight.progress) * 0.08;
            destination[0] += angle.sin() * 0.25;
            destination[2] += angle.cos() * 0.25;
            approach(self.entities.mob_mut(slot), destination, Aim::Hover);
        } else {
            approach(mob, destination, Aim::Flower);
        }
    }

    fn pollinate_crops(&mut self, mut pos: BlockPos, flight: &mut Flight) {
        let mut level = blocks!(self);
        for _ in 0..2 {
            pos = block::relative(pos, Direction::Down);
            if flight.crops < 10 && block::bee_growth(&mut level, pos) {
                flight.crops += 1;
                level.level_event(None, 2005, pos, 0);
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }
}
