//! Lets a lifeless body that has settled skip its ticks.

use std::num::NonZeroU64;

use super::*;
use crate::entity::stand::{acts_inside, acts_underfoot, fold, fold_blocks};

impl Mob {
    /// Whether the last tick changed nothing, so the next would not either.
    /// `before` is the position and velocity it started from.
    pub fn settle(&mut self, world: &dyn Terrain, before: ([f64; 3], [f64; 3])) {
        let still = before == (self.pos, self.vel)
            && !crate::inventory::is_enchanted(&self.equipment("feet"));
        // It never goes anywhere, so the field for a destination is free.
        self.nav_target = match still.then(|| self.rest(world)).flatten() {
            Some(rest) => rest.get() as i64,
            None => 0,
        };
    }

    /// Whether a settled body can skip this tick.
    pub fn undisturbed(&self, world: &dyn Terrain) -> bool {
        self.nav_target != 0
            && self.rest(world).map(|rest| rest.get() as i64) == Some(self.nav_target)
    }

    /// To call after changing how a settled body moves.
    pub fn wake(&mut self) {
        if self.ty.hooks.lifeless {
            self.nav_target = 0;
        }
    }

    /// Folds where it is and the blocks around it into one number, unless
    /// something in it is still counting or a block acts on it.
    fn rest(&self, world: &dyn Terrain) -> Option<NonZeroU64> {
        let idle = self.health > 0.
            && (self.on_ground || self.no_ai || self.flags.no_gravity())
            && self.fall == 0.
            && self.vehicle == 0
            && self.fire <= 0
            && self.air == 300
            && self.frozen_ticks == 0
            && self.hurt_ticks == 0
            && self.spawn_protection == 0
            && self.player_damage_ticks == 0
            && self.sync.arrows_stuck == 0
            && self.sync.flags & MobSync::BOOTS_CHANGED == 0
            && self.flags.0 < MobFlags::DAMAGE_TICK
            && self.portal_cooldown() == 0
            && self.effects.iter().next().is_none()
            && !self.ty.hooks.restless.is_some_and(|restless| restless(self))
            // What a piston moves can hold it up from a block away.
            && world.piston_world().is_none_or(|world| world.moving_blocks.is_empty());
        if !idle {
            return None;
        }
        let blocks = fold_blocks(world, self.bbox(), |state, inside| {
            inside && (acts_inside(state) || world.acts_inside(state))
                || acts_underfoot(state)
                || state.block() == block::BRITTLE_ICE.block()
        })?;
        let place = self.pos.iter().chain(&self.vel);
        let hash = place.fold(blocks.get(), |hash, axis| fold(hash, axis.to_bits()));
        NonZeroU64::new(hash)
    }
}
