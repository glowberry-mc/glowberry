use super::*;
use crate::entity::mob::{block_at, villager::Errand};
use crate::{game::raids::RANGE, world::raids::block_distance};
use glowberry_block_updates::block::vanilla::ring_bell;

impl Game {
    fn hiding_place(
        &self,
        slot: Slot,
        here: u8,
        range: i32,
        shared: Option<&[BlockPos]>,
    ) -> Option<Place> {
        let mob = self.entities.mob(slot);
        let origin = block_at(mob.pos);
        let mut nearest = None;
        let mut best = i64::from(range * range) + 1;
        let consider = |pos| {
            let distance = block_distance(pos, origin);
            if distance < best {
                best = distance;
                nearest = Some(Place {
                    pos,
                    dimension: here,
                });
            }
        };
        if let Some(beds) = shared {
            beds.iter().copied().for_each(consider);
        } else {
            self.visit_places(origin, origin, range, Kind::Bed, consider);
        }
        nearest.or_else(|| {
            mob.villager()?
                .memories
                .home
                .filter(|p| self.usable_bed(*p, here))
        })
    }

    fn usable_bed(&self, bed: Place, here: u8) -> bool {
        bed.dimension == here && Kind::Bed.matches(self.world.block(bed.pos))
    }

    pub(in crate::game) fn alert_villagers(&mut self, villagers: &[Slot]) {
        let Some(&first) = villagers.first() else {
            return;
        };
        let mut low = block_at(self.entities.mob(first).pos);
        let mut high = low;
        for &slot in villagers {
            let pos = block_at(self.entities.mob(slot).pos);
            low = BlockPos::new(low.x.min(pos.x), low.y.min(pos.y), low.z.min(pos.z));
            high = BlockPos::new(high.x.max(pos.x), high.y.max(pos.y), high.z.max(pos.z));
        }
        let here = dimension_index(self.world.dimension());
        let mut beds = Vec::new();
        self.visit_places(low, high, 32, Kind::Bed, |pos| beds.push(pos));
        for &slot in villagers {
            let bed = self.hiding_place(slot, here, 32, Some(&beds));
            let mob = self.entities.mob_mut(slot);
            if bed.is_some() {
                mob.reset_navigation();
            }
            mob.villager_mut().unwrap().brain.errand = Errand::Alarm { bed, left: 300 };
        }
    }

    /// Keep walking when interrupted away from shelter. Before the wave
    /// villagers without a meeting point run from place to place.
    fn alert_walk(&mut self, slot: Slot, warning: bool) -> Option<Target> {
        let mob = self.entities.mob(slot);
        // Changing the goal to Visit would discard an existing stroll.
        if mob.strolling() {
            return Some(Target {
                feet: mob.pos,
                eyes: None,
                pursuit: None,
            });
        }
        let destination = match mob.path_target() {
            Some(pos) => Some(pos),
            None if warning && mob.goal_update() => self.stroll_place(slot, [10, 7]),
            None => None,
        };
        destination.map(|pos| visit(pos, if warning { 0.75 } else { WALK }, 0.75))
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
                    bed: self.hiding_place(slot, here, 24, None),
                };
            }
        } else if warning
            && self.rng.below(100) == 0
            && self.world.raids.near(block_at(pos), RANGE).is_none()
        {
            errand = Errand::None;
        }
        let stale = match &mut errand {
            Errand::Alarm { bed, .. } => Some((bed, 32)),
            Errand::Shelter { bed } => Some((bed, 24)),
            _ => None,
        };
        if let Some((bed, range)) = stale
            && bed.is_some_and(|p| !self.usable_bed(p, here))
        {
            self.entities.mob_mut(slot).reset_navigation();
            *bed = self.hiding_place(slot, here, range, None);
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
                        self.mob_event(
                            slot,
                            glowberry_data::game_event::BLOCK_CHANGE,
                            crate::world::vibrations::centre(place.pos),
                        );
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
                bed.map(|at| visit(at.pos, 0.625, 3.))
            }
            Errand::Shelter { bed } => bed.map(|at| visit(at.pos, 0.7, 1.)),
        };
        let goal = goal.or_else(|| self.alert_walk(slot, matches!(errand, Errand::Warn)));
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
