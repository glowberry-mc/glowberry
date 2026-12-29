//! An armadillo's turn. It rolls up when something it fears comes close, and
//! gives up its shell when it burns.
use super::*;
use crate::{
    block::dispenser,
    entity::intersects,
    game::{bows, tables::Stage},
};
use glowberry_data::{Aabb, SoundEventId};
use vanilla::armadillo::{self, Shell, danger, elapsed, shell};

/// How often it checks on whoever is about, and how often it looks for them,
/// which it does two turns before a check.
const CHECK: u32 = 5;
const LOOK: u32 = 20;
/// How far off it knows of others, and how close they frighten it, sideways
/// and up and down.
const KNOWS: f64 = 16.;
const FEARS: [f64; 3] = [7., 2., 7.];
/// How long it holds a blow against somebody.
const GRUDGE: u32 = 100;
const ROLL: u8 = 11;
/// It starts to unroll with this much of its scare left.
const UNROLL: u8 = 30;
const PEEKS: u8 = 64;
const SCUTES: &str = "minecraft:brush/armadillo";
const BRUSH_WEAR: u16 = 16;

fn around(bounds: Aabb, by: [f64; 3]) -> Aabb {
    Aabb {
        min: std::array::from_fn(|i| bounds.min[i] - by[i]),
        max: std::array::from_fn(|i| bounds.max[i] + by[i]),
    }
}

fn undead(mob: &Mob) -> bool {
    mob.health > 0. && tags::entity_type::UNDEAD.contains(mob.type_id.0)
}

/// Spreads a herd's looks over the ticks.
fn turn(mob: &Mob) -> u32 {
    mob.ticks.wrapping_add((mob.id as u32).wrapping_mul(7))
}

impl Game {
    pub(crate) fn armadillo_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        armadillo::set_danger(mob, danger(mob).saturating_sub(1));
        let fright = armadillo::fright(mob);
        armadillo::set_fright(mob, fright.saturating_sub(1));
        // Fright gets the better of one in its shell before that does anything.
        if danger(mob) > 0 && (fright != 1 || shell(mob) == Shell::Open) {
            self.armadillo_shell(slot);
        } else if shell(mob) == Shell::Open {
            armadillo::set_elapsed(mob, 0);
        }
        self.armadillo_looks(slot);
        if fright == 1 {
            let ticks = 100 + self.rng.below(21) as u8;
            let mob = self.entities.mob_mut(slot);
            mob.reset_navigation();
            mob.frighten(ticks);
        }
        let mob = self.entities.mob_mut(slot);
        if (danger(mob) == 0 || fright == 1) && shell(mob) != Shell::Open {
            self.armadillo_opens(slot);
        // One that just loaded takes a moment to think better of it.
        } else if shell(mob) == Shell::Unrolling && danger(mob) > UNROLL && elapsed(mob) > 2 {
            armadillo::set_shell(mob, Shell::Shut);
            armadillo::set_elapsed(mob, 1);
        }

        let mob = self.entities.mob_mut(slot);
        if mob.panicking() {
            return None;
        }
        if danger(mob) > 0 {
            mob.reset_navigation();
            armadillo::set_pastime(mob, 0);
            return Some(Target {
                feet: mob.pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        if target.is_some_and(|t| t.pursuit.is_some()) {
            return target;
        }
        let clock = armadillo::pastime(mob);
        let (target, clock) = self.mills_about(slot, target, clock, 7, 30);
        armadillo::set_pastime(self.entities.mob_mut(slot), clock);
        Some(target)
    }

    /// Rolls up, peeks out now and then and unrolls.
    fn armadillo_shell(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let turns = elapsed(mob);
        match shell(mob) {
            Shell::Open => {
                // One that has just come out waits a turn.
                if turns > 0 {
                    armadillo::set_elapsed(self.entities.mob_mut(slot), 0);
                } else if mob.on_ground && !mob.panicking() {
                    self.armadillo_rolls_up(slot);
                    armadillo::set_elapsed(self.entities.mob_mut(slot), 1);
                }
                return;
            }
            Shell::Rolling if turns >= ROLL => {
                armadillo::set_shell(self.entities.mob_mut(slot), Shell::Shut);
                self.armadillo_noise(slot, "minecraft:entity.armadillo.land", None);
            }
            Shell::Shut if danger(mob) <= UNROLL => {
                armadillo::set_shell(self.entities.mob_mut(slot), Shell::Unrolling);
                self.armadillo_noise(slot, "minecraft:entity.armadillo.unroll_start", None);
            }
            _ => {}
        }
        let mob = self.entities.mob_mut(slot);
        armadillo::set_elapsed(mob, elapsed(mob).saturating_add(1));
        let peek = armadillo::peek(mob);
        armadillo::set_peek(mob, peek.saturating_sub(1));
        if peek == 0 {
            armadillo::set_peek(mob, 149 + self.rng.below(301) as u16);
            if turns > 0 && shell(mob) == Shell::Shut {
                let (entity_id, event) = (mob.id, PEEKS);
                self.broadcast_entity(entity_id, encode(&play::EntityEvent { entity_id, event }));
            }
        }
    }

    fn armadillo_can_hide(&self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        !mob.panicking()
            && mob.travel_fluid(&self.world).is_none()
            && !mob.flags.leashed()
            && mob.vehicle == 0
            && self.entities.links.riders(mob.id).next().is_none()
    }

    /// Sees whether whatever it fears is still about.
    fn armadillo_looks(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let turn = turn(mob);
        if turn % LOOK == LOOK - 2 {
            let area = around(mob.bbox(), [KNOWS; 3]);
            let players = self
                .players
                .iter()
                .any(|p| p.game_mode != GameMode::Spectator && intersects(&area, &p.hitbox()));
            let mut dead = false;
            self.entities.visit_sections(&area, |other| {
                dead = dead || other.is_mob() && undead(self.entities.mob(other));
            });
            armadillo::set_knows(self.entities.mob_mut(slot), [players, dead]);
        }
        if !turn.is_multiple_of(CHECK) {
            return;
        }
        let danger = if !self.armadillo_can_hide(slot) {
            0
        } else if self.armadillo_scared(slot) {
            armadillo::SCARE
        } else {
            return;
        };
        armadillo::set_danger(self.entities.mob_mut(slot), danger);
    }

    fn armadillo_scared(&self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let blow = self.entities.attackers.get(&mob.id);
        let attacker = blow
            .filter(|&&(_, tick)| mob.ticks.wrapping_sub(tick) < GRUDGE)
            .map(|&(id, _)| id);
        let [players, dead] = armadillo::knows(mob);
        if !players && !dead && attacker.is_none() {
            return false;
        }
        let area = around(mob.bbox(), FEARS);
        let mut scared = self.players.iter().any(|p| {
            p.game_mode != GameMode::Spectator
                && !p.vitals.is_dead()
                && (players && p.sprinting
                    || players && self.entities.links.vehicle(p.entity_id).is_some()
                    || attacker == Some(p.entity_id))
                && intersects(&area, &p.hitbox())
        });
        self.entities.visit_sections(&area, |other| {
            if !scared && other.is_mob() {
                let mob = self.entities.mob(other);
                scared = (dead && undead(mob) || attacker == Some(mob.id) && mob.health > 0.)
                    && intersects(&area, &mob.bbox());
            }
        });
        scared
    }

    fn armadillo_rolls_up(&mut self, slot: Slot) {
        let peek = 150 + self.rng.below(301) as u16;
        let mob = self.entities.mob_mut(slot);
        mob.vel = [0.; 3];
        armadillo::set_shell(mob, Shell::Rolling);
        armadillo::set_peek(mob, peek);
        let pos = mob.pos;
        self.armadillo_noise(slot, "minecraft:entity.armadillo.roll", Some(0.2));
        self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, pos);
    }

    fn armadillo_opens(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        armadillo::set_shell(mob, Shell::Open);
        let pos = mob.pos;
        self.armadillo_noise(slot, "minecraft:entity.armadillo.unroll_finish", Some(0.2));
        self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, pos);
    }

    /// Some of its noises vary by `wobble`, and are higher from the young.
    fn armadillo_noise(&mut self, slot: Slot, sound: &str, wobble: Option<f32>) {
        let mob = self.entities.mob(slot);
        if mob.flags.silent() {
            return;
        }
        let (pos, young) = (mob.pos, mob.age < 0);
        let pitch = wobble.map_or(1., |wobble| {
            let base = if young { 1.5 } else { 1. };
            (self.rng.next_f32() - self.rng.next_f32()) * wobble + base
        });
        self.entity_sound(sound, pos, 1., pitch);
    }

    /// It won't stay in its shell to burn.
    pub(crate) fn armadillo_stung(&mut self, slot: Slot, kind: DamageKind) {
        let mob = self.entities.mob(slot);
        if mob.no_ai || !kind.has(tags::damage_type::PANIC_ENVIRONMENTAL_CAUSES) {
            return;
        }
        if shell(mob) != Shell::Open {
            self.armadillo_opens(slot);
            armadillo::set_elapsed(self.entities.mob_mut(slot), 1);
        }
        let wait = 1 + self.rng.below(LOOK) as u8;
        armadillo::set_fright(self.entities.mob_mut(slot), wait);
    }

    pub(crate) fn armadillo_struck(&mut self, slot: Slot, _: i32, _: bool) {
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0. || !self.armadillo_can_hide(slot) {
            return;
        }
        armadillo::set_danger(self.entities.mob_mut(slot), armadillo::SCARE);
        if shell(self.entities.mob(slot)) == Shell::Open {
            self.armadillo_rolls_up(slot);
        }
    }

    /// Brushes a scute off a grown one.
    fn brush_scute(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        if mob.age < 0 {
            return false;
        }
        let pos = mob.pos;
        let stage = Stage::mob(&self.players, &self.entities, slot);
        for stack in loot::entity_roll(&mut self.world, SCUTES, mob, stage) {
            self.mob_drop(pos, stack);
        }
        let silent = self.entities.mob(slot).flags.silent();
        let sound = (!silent).then(|| SoundEventId::from_name("minecraft:entity.armadillo.brush"));
        self.dispenser_sound(pos, sound.flatten(), 1., 1., 6);
        let event = glowberry_data::game_event::ENTITY_INTERACT;
        // The armadillo's own, before that of a player with the brush.
        self.mob_event(slot, event, pos);
        true
    }

    pub(crate) fn brush_armadillo(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let player = &self.players[index];
        let held = player.inventory.slot(bows::hand_slot(player, hand));
        let item = held.item();
        if item.name() != "minecraft:brush" || !self.brush_scute(slot) {
            return false;
        }
        self.players[index].statistics.used(item);
        self.damage_held_item(index, hand == Hand::Off, BRUSH_WEAR);
        true
    }

    pub(crate) fn dispenser_brushes(
        &mut self,
        slot: Slot,
        target: dispenser::Target,
        _: &ItemStack,
    ) -> bool {
        matches!(target, dispenser::Target::Brush) && self.brush_scute(slot)
    }
}

#[cfg(test)]
mod tests;
