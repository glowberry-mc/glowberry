//! What sulphur springs do to those over them: water shooting up lifts them
//! and the gas from one at rest makes them queasy.
//!
//! Written against the `springs` scripts of `tools/mob-probe`.

use glowberry_data::{Aabb, property::SulfurVentPhase as Phase};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};
use smallvec::SmallVec;

use super::{Game, effects::Living, ray::Ray};
use crate::{
    block::spring::{is_active, phase},
    effects::{Effect, EffectId},
    entity::{self, Slot, intersects, mob::block_at},
    world::{chunk::ChunkPos, springs},
};

/// How far each block of water sends an eruption up.
const PLUME: i32 = 6;
/// How far the gas reaches from where it comes out, to somebody's eyes.
const REACH: f64 = 3.0;
const QUEASY: i32 = 80;

fn gush(up: &mut f64, fall: &mut f64) {
    if *up > -0.5 && *fall > 1.0 {
        *fall = 1.0;
    }
    if *up <= f64::from(0.4_f32) {
        *up += f64::from(0.2_f32);
    }
}

impl Game {
    /// Springs work in the block entity phase, after everything has moved.
    pub(super) fn tick_springs(&mut self) {
        for pos in self.world.due_springs() {
            let still = self.world.forced.still(ChunkPos::of_block(pos));
            let depth = self.world.spring_depth(pos).filter(|_| !still);
            if let (Some(depth), Some(phase)) = (depth, phase(self.world.block(pos))) {
                if is_active(phase) {
                    self.erupt(pos, depth);
                } else if phase != Phase::Dry && depth > 0 {
                    self.fume(pos, depth);
                }
            }
            let mut level = blocks!(self);
            springs::take_turn(&mut level, pos, depth);
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    /// Lifts everything in the spring's own column, up to whatever stops the
    /// water.
    fn erupt(&mut self, pos: BlockPos, depth: u8) {
        let depth = i32::from(depth);
        let clear = pos.y + 1 + depth;
        let top = (clear..clear + (PLUME - 1) * depth)
            .find(|&y| {
                let state = self.world.block(BlockPos::new(pos.x, y, pos.z));
                !state.data().collision.boxes().is_empty()
            })
            .unwrap_or(pos.y + 1 + PLUME * depth);
        let plume = Aabb {
            min: [pos.x, pos.y, pos.z].map(f64::from),
            max: [pos.x + 1, top, pos.z + 1].map(f64::from),
        };
        for slot in self.within(&plume) {
            // Riders go where their mount takes them.
            if self.entities.parent(slot).is_none() {
                self.entities.lift(slot, gush);
            }
        }
        for player in &mut self.players {
            if player.game_mode != GameMode::Spectator
                && player.controls.vehicle == 0
                && intersects(&plume, &player.hitbox())
            {
                let mut up = player.motion.velocity()[1];
                gush(&mut up, &mut player.vitals.fall_distance);
                player.motion.set_rise(up);
            }
        }
    }

    /// The gas lies in the first block above the water. It gets to those with
    /// their eyes in the open just over water, nothing solid between.
    fn fume(&mut self, pos: BlockPos, depth: u8) {
        let middle = [pos.x, pos.y + 1 + i32::from(depth), pos.z].map(|c| f64::from(c) + 0.5);
        let [x, y, z] = middle;
        let layer = Aabb {
            min: [x - REACH, y - 0.5, z - REACH],
            max: [x + REACH, y + 0.5, z + REACH],
        };
        let mut near: SmallVec<[(Living, [f64; 3]); 4]> = SmallVec::new();
        for slot in self.within(&layer) {
            let living = match slot.pool() {
                entity::STANDS => Living::Stand(slot),
                _ if slot.is_mob() => Living::Mob(slot),
                _ => continue,
            };
            let [ex, ey, ez] = self.entities.identity(slot).2;
            let tall = match living {
                Living::Mob(slot) => self.entities.mob(slot).dimensions()[2],
                _ => self.entities.eye_height(slot),
            };
            near.push((living, [ex, ey + tall, ez]));
        }
        for (index, player) in self.players.iter().enumerate() {
            if player.game_mode != GameMode::Spectator && intersects(&layer, &player.hitbox()) {
                near.push((Living::Player(index), player.actor().eye_position()));
            }
        }
        for (living, eyes) in near {
            if self.smells(middle, eyes) {
                let nausea = EffectId::named("minecraft:nausea").expect("vanilla effect");
                self.add_effect(living, Effect::area(nausea, QUEASY, 0));
            }
        }
    }

    fn smells(&self, gas: [f64; 3], eyes: [f64; 3]) -> bool {
        let apart: f64 = (0..3).map(|i| (eyes[i] - gas[i]).powi(2)).sum();
        let below = |[x, y, z]: [f64; 3]| [x, y - 1.0, z];
        let surface = self.world.block(block_at(below(eyes))).data().fluid;
        let open = &self.world.block(block_at(eyes)).data().collision;
        apart < REACH * REACH
            && surface.is_water()
            && surface.is_source()
            && open.boxes().is_empty()
            && !Ray::between(below(gas), below(eyes)).hits_collision(&self.world)
    }

    fn within(&self, area: &Aabb) -> SmallVec<[Slot; 8]> {
        let mut found = SmallVec::new();
        self.entities.visit_sections(area, |slot| {
            let bounds = if slot.pool() == entity::EYES {
                Some(self.entities.eye(slot).bounds())
            } else {
                self.entities.bounds(slot)
            };
            if bounds.is_some_and(|bounds| intersects(area, &bounds)) {
                found.push(slot);
            }
        });
        found
    }
}
