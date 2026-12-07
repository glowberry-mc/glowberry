//! Aiming, strafing and drawing for mobs with a registered ranged weapon.

use patinamc_protocol::packets::block::Hand;

use super::{Game, Mob, Pursuit, Slot, Target, distance_squared};
use crate::{entity::mob::hostile::Ranged, game::projectiles::Shot, vitals::Difficulty};

const CLOCKWISE: u8 = 1;
const BACKWARDS: u8 = 2;
const OFF_HAND: u8 = 4;

pub(super) fn hand_state(mob: &Mob) -> u8 {
    if mob.state[2] == 0 {
        0
    } else {
        1 | ((mob.state[3] & OFF_HAND) >> 1)
    }
}

pub(super) fn clear(mob: &mut Mob) {
    mob.sync.dirty |= hand_state(mob) != 0;
    mob.state[..4].fill(0);
}

impl Game {
}
