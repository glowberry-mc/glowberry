//! Aiming, strafing and drawing for mobs with a registered ranged weapon.

use glowberry_protocol::packets::block::Hand;

use super::{Game, Mob, Pursuit, Slot, Target, distance_squared};
use crate::{
    entity::mob::{
        hostile::Ranged,
        nether::{CROSSBOW, PIGLIN},
    },
    game::projectiles::Shot,
    vitals::Difficulty,
};

const CLOCKWISE: u8 = 1;
const BACKWARDS: u8 = 2;
const OFF_HAND: u8 = 4;

pub(super) fn hand_state(mob: &Mob) -> u8 {
    if mob.type_id.name() == PIGLIN {
        return u8::from(mob.state[3] != 0);
    }
    if mob.state[2] == 0 {
        0
    } else {
        1 | ((mob.state[3] & OFF_HAND) >> 1)
    }
}

pub(super) fn clear(mob: &mut Mob) {
    mob.sync.dirty |= hand_state(mob) != 0;
    if mob.type_id.name() == PIGLIN {
        mob.state[3..].fill(0);
    } else {
        mob.state[..4].fill(0);
    }
}

impl Game {

    fn crossbow_goal(
        &mut self,
        slot: Slot,
        player: usize,
        ranged: &Ranged,
        hand: Hand,
        visible: bool,
        mut target: Target,
    ) -> Target {
        let mob = self.entities.mob_mut(slot);
        mob.set_aggressive(true);
        if !visible || distance_squared(mob.pos, target.feet) > ranged.range.powi(2) {
            clear(mob);
            target.pursuit = Some(Pursuit::Ranged);
            return target;
        }
        let was_using = hand_state(mob) != 0;
        let delay = mob.state[4];
        let release = delay == 1;
        if delay != 0 {
            mob.state[4] -= 1;
        } else if mob.state[3] == ranged.draw {
            mob.state[4] = 20 + self.rng.below(20) as u8;
            mob.state[3] = 0;
        } else {
            mob.state[3] += 1;
        }
        mob.sync.dirty |= was_using != (hand_state(mob) != 0);
        if release {
            self.shoot_mob_arrow(slot, player, ranged, hand, target.feet);
        }
        target
    }

    fn shoot_mob_arrow(
        &mut self,
        slot: Slot,
        player: usize,
        ranged: &Ranged,
        hand: Hand,
        feet: [f64; 3],
    ) {
        let mob = self.entities.mob(slot);
        let difficulty = self.world.difficulty();
        let [x, y, z] = mob.pos;
        let position = [x, y + mob.dimensions()[2] - f64::from(0.1_f32), z];
        let player = &self.players[player];
        let mut direction = [feet[0] - x, feet[1] - position[1], feet[2] - z];
        direction[1] += (player.hitbox().max[1] - feet[1]) / 3.0;
        direction[1] += direction[0].hypot(direction[2]) * ranged.aim_lift;
        let weapon = mob.equipment(if hand == Hand::Main {
            "mainhand"
        } else {
            "offhand"
        });
        let base_damage = (ranged.base_damage)(difficulty, &mut self.rng);
        let (source, silent) = (mob.pos, mob.flags.silent());
        let owner = (mob.id, mob.uuid.as_u128());
        self.launch_projectile(
            ranged.projectile,
            Shot {
                owner,
                position,
                direction,
                inherited: [0.0; 3],
                speed: ranged.velocity,
                spread: (ranged.spread)(difficulty),
                base_damage,
                critical: false,
                pickup: crate::entity::arrow::Pickup::Disallowed,
                ammunition: (ranged.ammunition)(),
                weapon,
            },
        );
        if !silent {
            let pitch = 1.0 / (self.rng.next_f32() * 0.4 + 0.8);
            self.entity_sound(ranged.sound, source, 1.0, pitch);
        }
    }
}
