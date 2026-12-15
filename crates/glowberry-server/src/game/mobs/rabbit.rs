//! Carrot raids share ground navigation with breeding and fleeing. Only the
//! time until the next bite survives a save, alongside the coat and age.
use super::*;
use crate::game::effects::Living;
use crate::{
    block::{BlockWorld, flags},
    entity::mob::{block_at, heading, navigation::Step},
};
use glowberry_data::{block, property::AGE};
use glowberry_protocol::packets::block::LevelEvent;

impl Game {
    pub(super) fn rabbit_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            return None;
        }
        if mob.state[0] > 0 {
            mob.state[0] = mob.state[0].saturating_sub(self.rng.below(3) as u8);
        }
        if mob.panicking()
            || target.is_some_and(|t| matches!(t.pursuit, Some(Pursuit::Breed | Pursuit::Tempt)))
        {
            return target;
        }
        let pos = mob.pos;
        if mob.variant == 99 {
            mob.state[4] = mob.state[4].saturating_sub(1);
            let reach = mob.follow_range();
            let victim = self
                .players
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    hostile::attackable(p) && distance_squared(pos, p.position) < reach * reach
                })
                .min_by(|(_, a), (_, b)| {
                    distance_squared(pos, a.position).total_cmp(&distance_squared(pos, b.position))
                })
                .map(|(i, _)| Living::Player(i))
                .or_else(|| {
                    self.nearby_companion(pos, reach, |other| {
                        other.type_id.name() == vanilla::companions::WOLF
                    })
                    .map(Living::Mob)
                });
            if let Some(victim) = victim {
                let (mut chase, _, bounds) = self.melee_target(victim);
                chase.pursuit = Some(Pursuit::Visit {
                    speed: 1.4,
                    close: 0.5,
                });
                let mob = self.entities.mob_mut(slot);
                if mob.state[4] == 0 && hostile::melee_reach(mob.bbox(), bounds, 0.8) {
                    mob.state[4] = 20;
                    let silent = mob.flags.silent();
                    if self.strike_living(slot, victim, 8.) && !silent {
                        self.entity_sound("minecraft:entity.rabbit.attack", pos, 1., 1.);
                    }
                }
                return Some(chase);
            }
            return target;
        } else {
            if let Some(player) = self
                .players
                .iter()
                .find(|p| hostile::attackable(p) && distance_squared(p.position, pos) < 64.)
            {
                return Some(companions::flee(pos, player.position, 2.2));
            }
            if let Some(threat) = self.nearby_companion(pos, 10., |other| {
                matches!(
                    other.type_id.name(),
                    vanilla::companions::WOLF | "minecraft:fox"
                ) || (other.ty.hostile.is_some() && distance_squared(pos, other.pos) < 16.)
            }) {
                return Some(companions::flee(pos, self.entities.mob(threat).pos, 2.2));
            }
        }
        let mob = self.entities.mob_mut(slot);
        if mob.state[0] != 0
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return target;
        }
        let origin = block_at(pos);
        let ripe = block::CARROTS.with(AGE, 7).unwrap();
        let farmland = |p: BlockPos| {
            self.world.block(BlockPos::new(p.x, p.y - 1, p.z)).block() == block::FARMLAND.block()
        };
        // Search loaded palettes only. Between searches the last two bytes
        // identify a nearby column, even across a chunk boundary.
        let crop = match mob.state[2] {
            0 => {
                let mut best = None;
                let mut distance = i32::MAX;
                for x in (origin.x - 16) >> 4..=(origin.x + 16) >> 4 {
                    for z in (origin.z - 16) >> 4..=(origin.z + 16) >> 4 {
                        let Some(chunk) = self.world.loaded(ChunkPos { x, z }) else {
                            continue;
                        };
                        chunk.find_blocks(
                            origin.y - 1..=origin.y + 1,
                            |state| state == ripe,
                            |dx, y, dz| {
                                let p = BlockPos::new(x * 16 + dx as i32, y, z * 16 + dz as i32);
                                let (a, b) = (p.x - origin.x, p.z - origin.z);
                                let d = a * a + b * b;
                                if a.abs().max(b.abs()) <= 16 && d < distance && farmland(p) {
                                    distance = d;
                                    best = Some(p);
                                }
                            },
                        );
                    }
                }
                best
            }
            255 => {
                let near = |n: i32, low: u8| n + i32::from(low.wrapping_sub(n as u8) as i8);
                let x = near(origin.x, mob.state[3]);
                let z = near(origin.z, mob.state[4]);
                [0, -1, 1]
                    .into_iter()
                    .map(|dy| BlockPos::new(x, origin.y + dy, z))
                    .find(|&p| self.world.block(p) == ripe && farmland(p))
            }
            _ => {
                mob.state[2] -= 1;
                return target;
            }
        };
        let Some(crop) = crop else {
            mob.state[2] = 200 + self.rng.below(50) as u8;
            return target;
        };
        let feet = [
            f64::from(crop.x) + 0.5,
            f64::from(crop.y),
            f64::from(crop.z) + 0.5,
        ];
        if distance_squared(pos, feet) >= 1. {
            mob.state[2..].copy_from_slice(&[255, crop.x as u8, crop.z as u8]);
            return Some(Target {
                feet,
                eyes: Some(feet[1]),
                pursuit: Some(Pursuit::Visit {
                    speed: 0.7,
                    close: 0.,
                }),
            });
        }
        mob.reset_navigation();
        mob.state[0] = 40 - self.rng.below(3) as u8;
        mob.state[2] = 10;
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        level.set_block(crop, ripe.with(AGE, 6).unwrap(), flags::DEFAULT);
        level.level_event(None, LevelEvent::DESTROY_BLOCK, crop, i32::from(ripe.id()));
        let effects = level.effects;
        self.apply_effects(effects);
        target
    }

    pub(super) fn rabbit_jump(&mut self, slot: Slot, step: Option<Step>) -> Option<Step> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai
            || mob.health <= 0.
            || mob.vehicle != 0
            || mob.travel_fluid(&self.world).is_some()
        {
            return step;
        }
        if !mob.on_ground {
            mob.state[1] = if step.is_some_and(|s| s.speed > 0.6) {
                1
            } else {
                11
            };
            return step;
        }
        mob.state[1] = mob.state[1].saturating_sub(1);
        let step = step?;
        let dx = step.point[0] - mob.pos[0];
        let dz = step.point[2] - mob.pos[2];
        mob.yaw = heading(dx, dz);
        if mob.state[1] > 0 || mob.ticks == 0 {
            return None;
        }
        let high = step.point[1] > mob.pos[1] + 0.5;
        let lift = if high {
            0.5
        } else if step.speed > 0.2 {
            0.3
        } else {
            0.2
        };
        mob.vel[1] = lift + 0.1 * f64::from(mob.effects.level("minecraft:jump_boost"));
        // From rest the recorded launch adds a 0.1 impulse at a 2:3 slope.
        if mob.vel[0].hypot(mob.vel[2]) < 0.01 {
            let impulse = 0.1 / 13_f64.sqrt();
            let scale = 2. * impulse / dx.hypot(dz).max(0.001);
            mob.vel[0] += dx * scale;
            mob.vel[1] += 3. * impulse;
            mob.vel[2] += dz * scale;
        }
        let (id, pos, silent, baby) = (mob.id, mob.pos, mob.flags.silent(), mob.age < 0);
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 1,
            }),
        );
        if !silent {
            let pitch =
                (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + if baby { 1.5 } else { 1. };
            self.entity_sound("minecraft:entity.rabbit.jump", pos, 0.4, pitch);
        }
        Some(step)
    }
}

#[cfg(test)]
mod tests;
