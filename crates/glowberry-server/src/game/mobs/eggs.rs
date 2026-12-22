//! Zombies with nobody to chase go looking for turtle eggs to stamp on.

use super::*;
use crate::{
    block::{self, BlockWorld},
    entity::mob::{EggRaid, block_at},
    world::World,
};
use glowberry_data::BlockState;

const RANGE: [i32; 2] = [23, 3];
/// Ticks between looks around.
const SEARCH: u32 = 20;
const STAMPS: u8 = 100;
const FIRST_SOUND: u8 = 40;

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
        if !mob.ty.hooks.raids_eggs || mob.no_ai || mob.health <= 0. {
            return None;
        }
        let (id, pos) = (mob.id, mob.pos);
        let searches = mob.ticks.wrapping_add(id as u32).is_multiple_of(SEARCH);
        if busy || mob.panicking() || mob.vehicle != 0 {
            self.entities.egg_raids.remove(&id);
            return None;
        }
        let raid = self.entities.egg_raids.get(&id).copied();
        let mut raid = match raid.filter(|raid| is_eggs(self.world.block(raid.pos))) {
            Some(raid) => raid,
            None => {
                self.entities.egg_raids.remove(&id);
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
        if self.entities.mob(slot).on_ground && block_at(pos) == raid.pos {
            let rules = self.world.game_rules();
            if !rules.get_bool("minecraft:mob_griefing", true) {
                return None;
            }
            target.pursuit = Some(Pursuit::Hold);
            raid.stamps += 1;
            if raid.stamps >= STAMPS {
                self.entities.egg_raids.remove(&id);
                self.entities.mob_mut(slot).vel[1] = 0.3;
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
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
