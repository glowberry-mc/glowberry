//! The blaze's attack goal: close in when the target is within a pace or
//! two, otherwise stand off and shoot bursts of small fireballs.

use glowberry_protocol::packets::block::LevelEvent;

use super::{Game, Pursuit, Slot, Target, distance_squared};
use crate::{
    block::Effect,
    entity::mob::{block_at, vanilla::blaze},
    game::{effects::Living, ray::Ray},
};

/// Ticks before it tries another blow, and how close it has to be.
const MELEE_INTERVAL: u8 = 20;
const MELEE_RANGE_SQUARED: f64 = 4.0;
/// How long the burst waits to start, between shots, and before the next.
const CHARGE_TICKS: u8 = 60;
const SHOT_INTERVAL: u8 = 6;
const REST_TICKS: u8 = 100;
/// Ticks between redraws of how high above its eyes the target may be
/// before the blaze rises.
const HEIGHT_PERIOD: u32 = 100;
const BLAZE_SHOOT: i32 = 1018;

impl Game {
    /// One tick of the goal for the blaze in `slot`, chasing `target` (an
    /// index into the players) if it has one.
    pub(super) fn fireball_goal(&mut self, slot: Slot, target: Option<usize>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        // The goal ends with its target: the charge drops and it starts over.
        let Some(index) = target else {
            blaze::set_charged(mob, false);
            blaze::set_unseen_ticks(mob, 0);
            let mut state = mob.goals.hostile();
            state.melee_ticks = 0;
            mob.goals.set_hostile(state);
            return None;
        };
        let player = &self.players[index];
        let eyes = player.actor().eye_position();
        let feet = player.position;
        let [x, y, z] = mob.pos;
        let sees = !Ray::between([x, y + mob.dimensions()[2], z], eyes).hits_collision(&self.world);
        let distance = distance_squared(mob.pos, feet);
        let reach = mob.follow_range();
        let height = mob.dimensions()[1];
        let mut state = mob.goals.hostile();
        state.attack_cooldown = state.attack_cooldown.saturating_sub(1);
        blaze::set_unseen_ticks(
            mob,
            if sees {
                0
            } else {
                blaze::unseen_ticks(mob).saturating_add(1)
            },
        );
        let mut pursuit = None;
        let mut strike = false;
        let mut shots = 0;
        if distance < MELEE_RANGE_SQUARED {
            // Too close to shoot, and no blow without a clear line.
            if sees {
                if state.attack_cooldown == 0 {
                    state.attack_cooldown = MELEE_INTERVAL;
                    strike = true;
                }
                pursuit = Some(Pursuit::Direct);
            }
        } else if distance < reach * reach && sees {
            if state.attack_cooldown == 0 {
                state.melee_ticks += 1;
                match state.melee_ticks {
                    1 => {
                        state.attack_cooldown = CHARGE_TICKS;
                        blaze::set_charged(mob, true);
                    }
                    2..=4 => state.attack_cooldown = SHOT_INTERVAL,
                    _ => {
                        state.attack_cooldown = REST_TICKS;
                        state.melee_ticks = 0;
                        blaze::set_charged(mob, false);
                    }
                }
                if state.melee_ticks > 1 {
                    shots = 1;
                }
            }
        } else if blaze::unseen_ticks(mob) < 5 {
            pursuit = Some(Pursuit::Direct);
        }
        mob.goals.set_hostile(state);

        // Aiming at the middle of the target, from a little above the middle
        // of the blaze, spread wider the further it has to go.
        let spread = distance.sqrt().sqrt() * 0.5 * 2.297;
        let (id, uuid, pos, silent) = (mob.id, mob.uuid.as_u128(), mob.pos, mob.flags.silent());
        let middle = |base: f64, size: f64| base + size * 0.5;
        if shots > 0 {
            let direction = [
                feet[0] - pos[0] + self.triangle(spread),
                middle(feet[1], self.players[index].hitbox().max[1] - feet[1])
                    - middle(pos[1], height),
                feet[2] - pos[2] + self.triangle(spread),
            ];
            if !silent {
                self.apply_effects([Effect::Event {
                    except: None,
                    event: LevelEvent {
                        event: BLAZE_SHOOT,
                        pos: block_at(pos),
                        data: 0,
                        global: false,
                    },
                }]);
            }
            let origin = [pos[0], middle(pos[1], height) + 0.5, pos[2]];
            self.launch_small_fireball((id, uuid), origin, direction);
        }
        if strike {
            self.strike_living(slot, Living::Player(index), 6.0);
        }

        // Rising while the target is above its eyes: the lift that holds it up.
        let redraw = self.entities.mob(slot).ticks.is_multiple_of(HEIGHT_PERIOD);
        let offset = redraw.then(|| 0.5 + self.triangle_f32(6.891));
        let mob = self.entities.mob_mut(slot);
        if let Some(offset) = offset {
            blaze::set_height_offset(mob, offset);
        }
        let eye = mob.pos[1] + mob.dimensions()[2];
        if eyes[1] > eye + f64::from(blaze::height_offset(mob)) {
            mob.vel[1] += (f64::from(0.3_f32) - mob.vel[1]) * f64::from(0.3_f32);
            mob.sync.mark_urgent();
        }
        Some(Target {
            feet,
            eyes: Some(eyes[1]),
            pursuit,
        })
    }

    /// A number centred on zero, as the difference of two uniform draws
    /// scaled so its range is `±range`.
    fn triangle(&mut self, range: f64) -> f64 {
        range * (self.rng.next_f64() - self.rng.next_f64())
    }

    fn triangle_f32(&mut self, range: f32) -> f32 {
        range * (self.rng.next_f32() - self.rng.next_f32())
    }
}
