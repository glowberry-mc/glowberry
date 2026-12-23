//! A happy ghast's turn. A ghastling flies as an allay does and keeps company.
//! A grown one drifts as a ghast does, until somebody rides it or stands on it.

use glowberry_data::{Aabb, game_event, tags};
use glowberry_protocol::{
    encode,
    packets::{block::Hand, play::SetEquipment},
};
use smallvec::SmallVec;

use super::{
    Game, GameMode, Mob, Slot,
    allay::fly,
    distance_squared,
    ghast::{on_course, push_off, sink, somewhere},
};
use crate::{
    entity::{
        mob::{
            approach_angle, block_at, heading,
            vanilla::happy_ghast::{
                Errand, LAZE, drifter_mut, harnessed, hold_still, keep_home, near_ground, settle,
                slacken, still, treats,
            },
        },
        physics,
    },
    inventory::equipment,
    world::Dimension,
};

#[cfg(test)]
mod tests;

/// How far somebody can be for a ghastling to join them, and how near it is
/// already with them.
const COMPANY: std::ops::Range<f64> = 3.0..16.;
/// How many cells short of them it stops.
const CLOSE: u32 = 2;
const FOLLOW_PACE: f32 = 1.1;
/// A turn of a ghastling's flight at pace 1, for each unit of flying speed.
const FLAP: f64 = 1. / 12.;
/// A grown one stops this far from a treat.
const TREAT_DISTANCE: f64 = 7.;
/// How many places it considers before it settles for the last.
const TRIES: u32 = 64;
const SEATS: usize = 4;

const HEAL_EVERY: u32 = 600;
/// In the clouds or in the rain.
const SOAKED_HEAL_EVERY: u32 = 20;
/// The overworld's layer of clouds.
const CLOUDS: [f64; 2] = [192.33, 196.33];

const GOGGLES_DOWN: &str = "minecraft:entity.happy_ghast.harness_goggles_down";
const GOGGLES_UP: &str = "minecraft:entity.happy_ghast.harness_goggles_up";

/// Harnesses one that has none, or climbs onto one that has.
pub(crate) fn handle(game: &mut Game, index: usize, slot: Slot, hand: Hand) -> bool {
    let mob = game.entities.mob(slot);
    let player = &game.players[index];
    if mob.age < 0 || player.sneaking {
        return false;
    }
    let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
    let cause = player.cause();
    if !harnessed(mob) {
        let held = player
            .inventory
            .slot(super::super::bows::hand_slot(player, hand));
        let Some(gear) =
            equipment::wearable(held, mob.type_id).filter(|gear| gear.equip_on_interact)
        else {
            return false;
        };
        let stack = held.with_count(1);
        game.entities
            .mob_mut(slot)
            .set_equipment("body", &stack, Some(2.));
        if player.game_mode != GameMode::Creative {
            game.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        game.mob_event(slot, game_event::EQUIP, pos);
        game.broadcast_entity(
            id,
            encode(&SetEquipment {
                entity_id: id,
                slots: &[(6, stack)],
            }),
        );
        if let Some(sound) = gear.sound.filter(|_| !silent) {
            game.entity_sound(sound.name(), pos, 1., 1.);
        }
    } else if player.controls.vehicle != id {
        if game.shear_gear(index, slot, hand) {
            return true;
        }
        let player = &game.players[index];
        if player.sleep.bed.is_some() || game.entities.links.riders(id).count() >= SEATS {
            return false;
        }
        game.climb_aboard(index, id);
    }
    game.world
        .caused_event(&game.rules, game_event::ENTITY_INTERACT, pos, false, cause);
    true
}

/// Its goggles come down for its first rider. When the last one leaves, that
/// is where it lives.
pub(crate) fn ridden(game: &mut Game, slot: Slot, aboard: bool) {
    let mob = game.entities.mob_mut(slot);
    if !aboard {
        settle(mob);
    }
    if !mob.flags.silent() {
        let pos = mob.pos;
        game.entity_sound(if aboard { GOGGLES_DOWN } else { GOGGLES_UP }, pos, 1., 1.);
    }
}

/// Stops for whoever stands on it, and heals. Both go on without AI.
pub(crate) fn after_move(game: &mut Game, slot: Slot) {
    #[cfg(test)]
    tests::pin(game, slot);
    let mob = game.entities.mob(slot);
    if mob.health <= 0. {
        game.world.set_solid(mob.id, None);
        return;
    }
    let (id, body) = (mob.id, mob.bbox());
    let trodden = game.players.iter().any(|player| {
        let [x, y, z] = player.position;
        player.game_mode != GameMode::Spectator
            && player.controls.vehicle != id
            && (body.min[0] - 1.0..body.max[0] + 1.).contains(&x)
            && (body.min[2] - 1.0..body.max[2] + 1.).contains(&z)
            && (body.max[1]..body.max[1] + 2.).contains(&y)
    });
    let mends = mob.health < mob.max_health()
        && mob.ticks.is_multiple_of(SOAKED_HEAL_EVERY)
        && (mob.ticks.is_multiple_of(HEAL_EVERY) || game.soaked(mob, &body));
    let mob = game.entities.mob_mut(slot);
    hold_still(mob, trodden);
    slacken(mob);
    if mends {
        mob.health = (mob.health + 1.).min(mob.max_health());
    }
    let firm = still(mob) && mob.age >= 0;
    game.world.set_solid(id, firm.then_some(body));
}

impl Game {
    fn soaked(&self, mob: &Mob, body: &Aabb) -> bool {
        let [low, high] = CLOUDS;
        self.world.dimension() == Dimension::Overworld && body.max[1] > low && body.min[1] < high
            || super::super::beacons::rain(&self.world, block_at(mob.pos))
    }

    pub(super) fn fly_happy_ghast(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            mob.reset_navigation();
            return;
        }
        if mob.age < 0 {
            // Its head comes round after its body.
            mob.head_yaw = approach_angle(mob.head_yaw, mob.yaw, 10.);
        }
        mob.clear_small_motion();
        if physics::fluid_over(&self.world, mob.pos).is_some() && self.rng.below(5) != 0 {
            mob.vel[1] += 0.04;
        }
        if mob.age < 0 {
            self.steer_ghastling(slot);
        } else {
            self.float_about(slot);
        }
    }

    /// The nearest player in sight of its treats who holds one.
    fn tempter(&self, mob: &Mob) -> Option<usize> {
        let range = mob
            .registered_attribute("minecraft:tempt_range")
            .unwrap_or_default();
        let treats = treats(mob);
        self.players
            .iter()
            .enumerate()
            .filter(|(_, player)| {
                !player.vitals.is_dead() && player.game_mode != GameMode::Spectator
            })
            .map(|(index, player)| (index, distance_squared(mob.pos, player.position)))
            .filter(|&(index, distance)| {
                let inventory = &self.players[index].inventory;
                distance < range * range
                    && [inventory.main_hand(), inventory.off_hand()]
                        .iter()
                        .any(|stack| !stack.is_empty() && treats.contains(stack.item().0))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }

    fn float_about(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let rider = self.entities.links.riders(mob.id).next();
        let steered = rider.is_some_and(|id| {
            self.players
                .iter()
                .any(|player| player.entity_id == id && super::super::riding::controls(player, mob))
        });
        if steered {
            return;
        }
        let tempter = self.tempter(mob);
        let mob = self.entities.mob_mut(slot);
        keep_home(mob);
        if still(mob) {
            mob.vel = [0.; 3];
            mob.yaw = (mob.yaw / 90.).round() * 90.;
            mob.head_yaw = mob.yaw;
            return;
        }
        mob.yaw = heading(mob.vel[0], mob.vel[2]);
        mob.head_yaw = mob.yaw + (approach_angle(mob.yaw, mob.head_yaw, 75.) - mob.yaw);
        let pos = mob.pos;
        let mut flight = drifter_mut(mob).flight;
        if let Some(index) = tempter {
            let player = &self.players[index];
            let [x, y, z] = player.position;
            flight.destination = [x, y + f64::from(player.eye_height()), z];
            let centre = [pos[0], pos[1] + mob.dimensions()[1] * 0.5, pos[2]];
            if distance_squared(centre, flight.destination) < TREAT_DISTANCE.powi(2) {
                drifter_mut(mob).flight = flight;
                return;
            }
        } else if !on_course(&flight, pos) {
            flight.destination = self.pick_place(slot);
        }
        let mob = self.entities.mob_mut(slot);
        push_off(&self.world, &mut self.rng, mob, &mut flight);
        drifter_mut(mob).flight = flight;
    }

    /// Somewhere near home and not too far off the ground. Failing that it
    /// comes down, wherever that is.
    fn pick_place(&mut self, slot: Slot) -> [f64; 3] {
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        let drifter = drifter_mut(mob);
        let mut to = pos;
        for _ in 0..TRIES {
            to = somewhere(pos, &mut self.rng);
            let at = block_at(to);
            if drifter.allows(at) && near_ground(&self.world, at) {
                return to;
            }
        }
        sink(&self.world, pos, to)
    }

    fn steer_ghastling(&mut self, slot: Slot) {
        self.pick_company(slot);
        let mob = self.entities.mob_mut(slot);
        let on_course = mob.path_target().is_some();
        let panicking = mob.panicking();
        let errand = drifter_mut(mob).errand.filter(|_| !panicking);
        let visit = errand.and_then(|errand| {
            let (id, pace) = match errand {
                Errand::Tempted(id) => (id, self.entities.mob(slot).ty.tempt_speed as f32),
                Errand::Follow(id) => (id, FOLLOW_PACE),
            };
            Some((self.whereabouts(id)?, pace))
        });
        let mob = self.entities.mob_mut(slot);
        let (to, pace) = if let Some((feet, pace)) = visit {
            let to = self.call_on(slot, feet, CLOSE, pace);
            let mob = self.entities.mob_mut(slot);
            if mob.path_target().is_none() && matches!(errand, Some(Errand::Follow(_))) {
                drifter_mut(mob).errand = None;
            }
            (to, pace.into())
        } else {
            let drifter = drifter_mut(mob);
            drifter.errand = None;
            drifter.patience = drifter.patience.saturating_sub(1);
            if !on_course || drifter.patience == 0 {
                drifter.patience = 150 + self.rng.below(101) as u8;
                mob.reset_navigation();
            }
            let step = mob.navigate(&self.world, &mut self.pathfinder, None, &mut self.rng);
            let pace = if panicking { mob.ty.panic_speed } else { 1. };
            (step.map(|step| step.point), pace)
        };
        let mob = self.entities.mob_mut(slot);
        mob.calm();
        // It plans on one tick and sets off on the next.
        if let Some(to) = to
            && on_course
            && mob.vehicle == 0
        {
            let speed = mob
                .registered_attribute("minecraft:flying_speed")
                .unwrap_or_default();
            fly(mob, to, speed * FLAP * pace);
        }
    }

    /// Where whoever it is after has got to.
    fn whereabouts(&self, id: i32) -> Option<[f64; 3]> {
        if let Some(slot) = self.entities.by_id(id) {
            let mob = self.entities.mob(slot);
            return (mob.health > 0.).then_some(mob.pos);
        }
        self.players
            .iter()
            .find(|player| player.entity_id == id && player.game_mode != GameMode::Spectator)
            .map(|player| player.position)
    }

    /// A treat draws it away from anything else. Otherwise it looks for
    /// company each time it has nowhere to go.
    fn pick_company(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        keep_home(mob);
        let drifter = drifter_mut(mob);
        drifter.sated = drifter.sated.saturating_sub(1);
        let (sated, errand) = (drifter.sated, drifter.errand);
        let mob = self.entities.mob(slot);
        let tempter = (sated == 0 && !mob.panicking())
            .then(|| self.tempter(mob))
            .flatten();
        let next = if let Some(index) = tempter {
            Some(Errand::Tempted(self.players[index].entity_id))
        } else if let Some(Errand::Tempted(_)) = errand {
            None
        } else if errand.is_some() || mob.path_target().is_some() || mob.panicking() {
            return;
        } else {
            self.company(slot).map(Errand::Follow)
        };
        if next == errand {
            return;
        }
        let mob = self.entities.mob_mut(slot);
        let drifter = drifter_mut(mob);
        if matches!(errand, Some(Errand::Tempted(_))) {
            drifter.sated = LAZE;
        }
        drifter.errand = next;
        mob.reset_navigation();
    }

    /// The nearest player, or else the nearest friendly creature, unless they
    /// are already together.
    fn company(&self, slot: Slot) -> Option<i32> {
        let mob = self.entities.mob(slot);
        let far = COMPANY.end * COMPANY.end;
        let player = self
            .players
            .iter()
            .filter(|player| !player.vitals.is_dead() && player.game_mode != GameMode::Spectator)
            .map(|player| (distance_squared(mob.pos, player.position), player.entity_id))
            .filter(|&(distance, _)| distance < far)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let friend = player.or_else(|| {
            let area = Aabb {
                min: mob.pos.map(|v| v - COMPANY.end),
                max: mob.pos.map(|v| v + COMPANY.end),
            };
            let mut found = SmallVec::<[(f64, i32); 8]>::new();
            self.entities.visit_sections(&area, |other| {
                if other == slot || !other.is_mob() {
                    return;
                }
                let friend = self.entities.mob(other);
                let distance = distance_squared(mob.pos, friend.pos);
                if distance < far
                    && friend.age >= 0
                    && friend.health > 0.
                    && tags::entity_type::FOLLOWABLE_FRIENDLY_MOBS.contains(friend.type_id.0)
                {
                    found.push((distance, friend.id));
                }
            });
            found.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))
        });
        friend
            .filter(|&(distance, _)| distance > COMPANY.start * COMPANY.start)
            .map(|(_, id)| id)
    }
}
