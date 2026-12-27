use super::*;
use crate::entity::mob::{block_at, villager::Errand};
use crate::game::raids::RANGE;
use glowberry_block_updates::block::vanilla::ring_bell;

impl Game {
    fn hiding_place(&self, slot: Slot, here: u8, range: i64) -> Option<BlockPos> {
        let mob = self.entities.mob(slot);
        let home = mob
            .villager()?
            .memories
            .home
            .filter(|p| p.dimension == here);
        let origin = block_at(mob.pos);
        self.places_near(origin, Kind::Bed)
            .into_iter()
            .find(|&(distance, _)| distance <= range * range)
            .map(|(_, pos)| pos)
            .or_else(|| home.map(|p| p.pos))
    }

    pub(in crate::game) fn alert_villager(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.no_ai || self.world.raids.near(block_at(mob.pos), RANGE).is_some() {
            return;
        }
        let bed = self.hiding_place(slot, dimension_index(self.world.dimension()), 32);
        let mob = self.entities.mob_mut(slot);
        mob.reset_navigation();
        mob.villager_mut().unwrap().brain.errand = Errand::Alarm { bed, left: 300 };
    }

    pub(super) fn shelter_goal(&mut self, slot: Slot, here: u8, now: i64) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let villager = mob.villager()?;
        let mut errand = villager.brain.errand;
        let warning = matches!(errand, Errand::Warn | Errand::Shelter { .. });
        if !warning && !matches!(errand, Errand::Alarm { .. }) && self.world.raids.list.is_empty() {
            return None;
        }
        let pos = mob.pos;
        let meeting = villager
            .memories
            .meeting_point
            .filter(|p| p.dimension == here);
        if !self.world.raids.list.is_empty()
            && self.rng.below(20) == 0
            && let Some(i) = self.world.raids.near(block_at(pos), RANGE)
        {
            if self.world.raids.list[i].wave == 0 {
                errand = Errand::Warn;
            } else if !matches!(errand, Errand::Shelter { .. }) {
                errand = Errand::Shelter {
                    bed: self.hiding_place(slot, here, 24),
                };
            }
        } else if warning
            && self.rng.below(100) == 0
            && self.world.raids.near(block_at(pos), RANGE).is_none()
        {
            errand = Errand::None;
        }
        let goal = match errand {
            Errand::None | Errand::Share { .. } => {
                if warning {
                    self.entities.mob_mut(slot).villager_mut()?.brain.errand = Errand::None;
                }
                return None;
            }
            Errand::Warn => {
                if let Some(place) = meeting
                    && self.is_bell(place.pos)
                {
                    if closer_than(place.pos, pos, 3.) && self.rng.below(20) == 0 {
                        let state = self.world.block(place.pos);
                        let mut level = blocks!(self);
                        ring_bell(&mut level, place.pos, state);
                        let effects = level.effects;
                        self.apply_effects(effects);
                    }
                    Some(visit(place.pos, 0.75, 2.))
                } else {
                    None
                }
            }
            Errand::Alarm { bed, left } => {
                errand = if left <= 1 {
                    Errand::None
                } else {
                    Errand::Alarm {
                        bed,
                        left: left - 1,
                    }
                };
                bed.map(|at| visit(at, 0.625, 3.))
            }
            Errand::Shelter { bed } => bed.map(|at| visit(at, 0.7, 1.)),
        };
        self.end_courtship(slot);
        self.wake_villager(slot, now);
        self.entities.mob_mut(slot).villager_mut()?.brain.errand = errand;
        Some(goal.unwrap_or(Target {
            feet: pos,
            eyes: None,
            pursuit: Some(Pursuit::Hold),
        }))
    }
}
