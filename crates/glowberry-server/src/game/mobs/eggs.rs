//! Zombies with nobody to chase go looking for turtle eggs to stamp on.

use super::*;
use crate::{
    block::{self},
    entity::mob::{EggRaid, block_at},
    world::World,
};
use glowberry_data::BlockState;

const RANGE: [i32; 2] = [23, 3];
/// Ticks between looks around.
const SEARCH: u32 = 20;
const FIRST_SOUND: u8 = 40;
const BREAK: u8 = FIRST_SOUND + 61;

fn is_eggs(state: BlockState) -> bool {
    state.block() == glowberry_data::block::TURTLE_EGG.block()
}

fn nearest_eggs(world: &World, from: BlockPos) -> Option<BlockPos> {
    nearest(world, from, RANGE, is_eggs, |at| {
        let [x, y, z] = [at.x - from.x, at.y - from.y, at.z - from.z];
        Some(x * x + y * y + z * z)
    })
}

impl Game {
    /// Walks to the nest and stamps on it. A target worth attacking comes first.
    pub(super) fn egg_raid(&mut self, slot: Slot, busy: bool) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if !mob.ty.hooks.raids_eggs {
            return None;
        }
        // It only goes back in at the end, so giving up anywhere ends the raid.
        let id = mob.id;
        let raid = self.entities.egg_raids.remove(&id);
        let mob = self.entities.mob(slot);
        let pos = mob.pos;
        // The first search comes on the first goal update after a second.
        let searches = mob.ticks >= SEARCH && mob.ticks % SEARCH < 2 && mob.goal_update();
        if mob.no_ai || mob.health <= 0. || busy || mob.panicking() || mob.vehicle != 0 {
            return None;
        }
        let mut raid = match raid.filter(|raid| is_eggs(self.world.block(raid.pos))) {
            Some(raid) => raid,
            None => {
                if !searches {
                    return None;
                }
                let pos = nearest_eggs(&self.world, block_at(pos))?;
                EggRaid { pos, stamps: 0 }
            }
        };
        let [x, y, z] = [raid.pos.x, raid.pos.y, raid.pos.z].map(f64::from);
        let mut target = Target {
            feet: [x + 0.5, y, z + 0.5],
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 1.,
                close: 0.,
            }),
        };
        if (mob.on_ground || raid.stamps >= FIRST_SOUND) && block_at(pos) == raid.pos {
            let rules = self.world.game_rules();
            if !rules.get_bool("minecraft:mob_griefing", true) {
                return None;
            }
            target.pursuit = Some(Pursuit::Hold);
            raid.stamps += 1;
            if raid.stamps > FIRST_SOUND {
                // The first sound starts a run of alternating hops and stamps.
                self.entities.mob_mut(slot).vel[1] = if raid.stamps.is_multiple_of(2) {
                    -0.3
                } else {
                    0.3
                };
            }
            if raid.stamps >= BREAK {
                let mut level = blocks!(self);
                block::crush_eggs(&mut level, raid.pos);
                let effects = level.effects;
                self.apply_effects(effects);
                return Some(target);
            }
            if raid.stamps >= FIRST_SOUND && (raid.stamps - FIRST_SOUND).is_multiple_of(6) {
                let pitch = 0.9 + self.rng.next_f32() * 0.2;
                self.entity_sound("minecraft:entity.zombie.destroy_egg", pos, 0.5, pitch);
            }
        }
        self.entities.egg_raids.insert(id, raid);
        Some(target)
    }
}

#[cfg(test)]
mod tests;
