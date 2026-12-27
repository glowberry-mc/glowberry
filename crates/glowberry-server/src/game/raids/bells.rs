//! Bell swings start at the block event, before mobs move. Resonance
//! checks the same listeners after movement, in the block entity phase.

use super::*;
use crate::{game::mobs::distance_squared, world::raids::Bell};
use glowberry_block_updates::block::vanilla::Family;
use glowberry_data::Aabb;

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5)
}

impl Game {
    pub(in crate::game) fn is_bell(&self, pos: BlockPos) -> bool {
        self.rules.behaviour(self.world.block(pos)).family == Family::Bell
    }

    pub(in crate::game) fn hear_bell(&mut self, pos: BlockPos) {
        let origin = centre(pos);
        let area = Aabb {
            min: origin.map(|n| n - 48.5),
            max: origin.map(|n| n + 48.5),
        };
        let mut villagers = SmallVec::<[Slot; 8]>::new();
        let mut raiders = Vec::new();
        self.entities.visit_sections(&area, |slot| {
            if !slot.is_mob() {
                return;
            }
            let mob = self.entities.mob(slot);
            if mob.health <= 0. {
                return;
            }
            if tags::entity_type::RAIDERS.contains(mob.type_id.0) && intersects(&area, &mob.bbox())
            {
                raiders.push(mob.id);
            } else if mob.villager().is_some()
                && !mob.no_ai
                && distance_squared(origin, mob.pos) < 32. * 32.
                && self.world.raids.near(block_at(mob.pos), RANGE).is_none()
            {
                villagers.push(slot);
            }
        });
        self.alert_villagers(&villagers);
        let bells = &mut self.world.raids.bells;
        if let Some(bell) = bells.iter_mut().find(|b| b.pos == pos) {
            bell.ticks = 0;
            // Another strike restarts the delay without repeating the sound.
            if bell.resonate.is_some() {
                bell.resonate = Some(40);
            }
            bell.raiders = raiders;
        } else if !raiders.is_empty() {
            bells.push(Bell {
                pos,
                ticks: 0,
                resonate: None,
                raiders,
            });
        }
    }

    pub(in crate::game) fn tick_bells(&mut self) {
        if self.world.raids.bells.is_empty() {
            return;
        }
        let mut bells = std::mem::take(&mut self.world.raids.bells);
        bells.retain_mut(|bell| {
            if !self.is_bell(bell.pos) {
                return false;
            }
            bell.ticks += 1;
            let at = centre(bell.pos);
            let near = |game: &Game, id, range: f64| {
                let slot = game.entities.by_id(id).filter(|s| s.is_mob())?;
                let mob = game.entities.mob(slot);
                (mob.health > 0. && distance_squared(mob.pos, at) < range * range).then_some(slot)
            };
            match bell.resonate {
                None if bell.ticks >= 5
                    && bell.raiders.iter().any(|&id| near(self, id, 32.).is_some()) =>
                {
                    self.entity_sound_from(
                        "minecraft:block.bell.resonate",
                        at,
                        1.,
                        1.,
                        SoundSource::Blocks as i32,
                    );
                    bell.resonate = Some(39);
                }
                Some(0) => {
                    let glow = EffectId::named("minecraft:glowing").unwrap();
                    for &id in &bell.raiders {
                        if let Some(slot) = near(self, id, 48.) {
                            self.add_effect(Living::Mob(slot), Effect::new(glow, 60, 0, true));
                        }
                    }
                    return false;
                }
                Some(left) => bell.resonate = Some(left - 1),
                None => return bell.ticks < 49,
            }
            true
        });
        if !bells.is_empty() {
            self.world.raids.bells = bells;
        }
    }
}
