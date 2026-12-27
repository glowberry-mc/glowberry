//! Turtles roam the sea, come home to lay and make for the water when
//! they're stranded. They dig as they cross and recross the nest.

use super::*;
use crate::{
    block::flags,
    entity::mob::{approach_angle, block_at, heading, navigation::Step},
    world::World,
};
use glowberry_data::{BlockState, block, property};
use vanilla::turtle::{self, EGGS, Effort, HOMING, LAYING, RESTLESS, has, set};

/// How close to home it digs, and how close is close enough.
const BEACH: f64 = 9.;
const HOME: f64 = 7.;
/// An adult further off than this now and then heads home.
const FAR: f64 = 16.;
const HOP: f64 = 16.;
/// The odds of setting off on each goal update, and of losing interest
/// before each leg.
const HOMESICK: u32 = 350;
const DISTRACTED: u32 = 25;
const DIG_TICKS: u8 = 201;
const RETRY: u8 = 40;

fn go(at: BlockPos) -> Target {
    let [x, y, z] = [at.x, at.y, at.z].map(f64::from);
    Target {
        feet: [x + 0.5, y, z + 0.5],
        eyes: None,
        pursuit: Some(Pursuit::Visit {
            speed: 1.,
            close: 0.,
        }),
    }
}

/// A cell next to `at` will do.
fn go_beside(at: BlockPos) -> Target {
    Target {
        pursuit: Some(Pursuit::Visit {
            speed: 1.,
            close: 1.,
        }),
        ..go(at)
    }
}

/// The last couple of blocks, since a route may end a cell short. A wide body
/// stands on the corner it shares with the cells beyond.
fn shuffle(mob: &Mob, to: BlockPos) -> Option<Target> {
    let [dx, dz] = gap(mob.pos, to);
    let corner = if mob.dimensions()[0] < 1. { 0.5 } else { 1. };
    let [x, y, z] = [to.x, to.y, to.z].map(f64::from);
    (dx.hypot(dz) < 2.).then_some(Target {
        feet: [x + corner, y, z + corner],
        eyes: None,
        pursuit: Some(Pursuit::Swim {
            speed: turtle::crawl(mob.speed()) / mob.speed(),
        }),
    })
}

fn gap(from: [f64; 3], to: BlockPos) -> [f64; 2] {
    [
        f64::from(to.x) + 0.5 - from[0],
        f64::from(to.z) + 0.5 - from[2],
    ]
}

fn is_sand(state: BlockState) -> bool {
    tags::block::SAND.contains(state.block().0)
}

fn is_open_water(state: BlockState) -> bool {
    let data = state.data();
    data.fluid.is_water() && data.collision.boxes().is_empty()
}

fn above(at: BlockPos) -> BlockPos {
    BlockPos::new(at.x, at.y + 1, at.z)
}

fn is_nest(world: &World, at: BlockPos) -> bool {
    world.block(at).data().is_air() && is_sand(world.block(BlockPos::new(at.x, at.y - 1, at.z)))
}

/// Water to swim in or a floor to stand on.
fn passable(world: &World, at: BlockPos) -> bool {
    let state = world.block(at);
    is_open_water(state)
        || (state.data().collision.boxes().is_empty()
            && state.data().fluid.is_empty()
            && !world
                .block(BlockPos::new(at.x, at.y - 1, at.z))
                .data()
                .collision
                .boxes()
                .is_empty())
}

impl Game {
    pub(crate) fn turtle_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        turtle::note_age(mob);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            return None;
        }
        let at = block_at(mob.pos);
        let home = turtle::home(mob).unwrap_or_else(|| {
            turtle::set_home(mob, at);
            at
        });
        let wet = mob.travel_fluid(&self.world).is_some();
        let eggs = has(mob, EGGS);
        set(mob, RESTLESS, wet || eggs);
        if mob.panicking() {
            return None;
        }
        let [dx, dz] = gap(mob.pos, home);
        let dy = f64::from(home.y) - mob.pos[1];
        let away = (dx * dx + dy * dy + dz * dz).sqrt();
        if eggs && away < BEACH {
            set(mob, HOMING, false);
            // It never strolls with eggs to lay. When it isn't heading for
            // its nest, it keeps setting off for home, even from on top of it.
            return self
                .dig_nest(slot)
                .or_else(|| self.hop_home(slot, home, away));
        }
        if !eggs && target.is_some_and(|t| t.pursuit.is_some()) {
            return target;
        }
        let homesick = mob.age >= 0
            && (eggs || (away > FAR && mob.goal_update() && self.rng.below(HOMESICK) == 0));
        if homesick && !has(mob, HOMING) {
            mob.reset_navigation();
            turtle::set_bound(mob, None);
            set(mob, HOMING, true);
        }
        if has(mob, HOMING) {
            // One with eggs to lay sets straight off again.
            let strays = mob.path_target().is_none() && !eggs && self.rng.below(DISTRACTED) == 0;
            if away >= HOME && !strays {
                return self.hop_home(slot, home, away);
            }
            set(mob, HOMING, false);
        }
        if wet {
            turtle::set_bound(mob, None);
            return target;
        }
        if eggs {
            target
        } else {
            self.seek_water(slot).or(target)
        }
    }

    /// One leg of the way home. The bearing is often loose far from home,
    /// and now and then close to it. Due east stands in for no bearing.
    fn hop_home(&mut self, slot: Slot, home: BlockPos, away: f64) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if let Some(leg) = mob.path_target() {
            return Some(go(leg));
        }
        let (pos, [dx, dz]) = (mob.pos, gap(mob.pos, home));
        let bearing = dz.atan2(dx);
        for _ in 0..10 {
            let loose = self.rng.below(if away > HOP { 2 } else { 4 }) == 0;
            let spread: f64 = if loose { 90. } else { 18. };
            let turn = bearing + self.rng.between_f64(-spread, spread).to_radians();
            // The probe finds short hops even far offshore. Sample the area
            // of the sector, leaving half a block for the destination cell.
            let reach = (HOP - 0.5) * self.rng.next_f64().sqrt();
            let [x, z] = [pos[0] + turn.cos() * reach, pos[2] + turn.sin() * reach];
            let y = pos[1] + self.rng.between(-3, 3) as f64;
            let aim = block_at([x, y, z]);
            let leg = [0, 1, -1, 2, -2, 3, -3]
                .map(|rise| BlockPos::new(aim.x, aim.y + rise, aim.z))
                .into_iter()
                .find(|&cell| passable(&self.world, cell));
            if let Some(leg) = leg {
                return Some(go(leg));
            }
        }
        None
    }

    fn dig_nest(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let nest = turtle::bound(mob).filter(|&at| is_nest(&self.world, at));
        let nest = match nest {
            Some(nest) => nest,
            None => {
                if turtle::bound(mob).is_some() {
                    turtle::forget_nest(mob, false);
                }
                if !turtle::rested(mob) || !turtle::due(mob, RETRY) {
                    return None;
                }
                let at = block_at(mob.pos);
                let world = &self.world;
                let nest = nearest(world, at, [16, 2], is_sand, |sand| {
                    let cell = above(sand);
                    let [x, y, z] = [cell.x - at.x, cell.y - at.y, cell.z - at.z];
                    is_nest(world, cell).then_some(x * x + y * y + z * z)
                })
                .map(above);
                turtle::set_bound(mob, nest);
                nest?
            }
        };
        let [dx, dz] = gap(mob.pos, nest);
        let dy = f64::from(nest.y) + 0.5 - mob.pos[1];
        let there = dx * dx + dy * dy + dz * dz < 1.;
        match turtle::strive(mob, there) {
            Effort::GiveUp => {
                turtle::forget_nest(mob, true);
                return None;
            }
            Effort::SetOff => {
                mob.reset_navigation();
                let at = block_at(mob.pos);
                let beside = (at.x - nest.x).abs() + (at.z - nest.z).abs() <= 1;
                return (!beside).then(|| go_beside(nest));
            }
            // Between tries it crosses the nest and leaves it again, even
            // once it has begun to dig.
            Effort::Wait if !there => {
                let walking = mob.path_target() == Some(nest);
                return walking.then(|| go_beside(nest));
            }
            Effort::Wait => {}
        }
        set(mob, LAYING, true);
        let dug = turtle::dig(mob);
        if dug < DIG_TICKS {
            let pos = mob.pos;
            if dug.is_multiple_of(5) {
                self.mob_event(slot, glowberry_data::game_event::ENTITY_ACTION, pos);
            }
            return None;
        }
        turtle::finish_laying(mob);
        mob.reset_navigation();
        let clutch = block::TURTLE_EGG.with(property::EGGS, 1 + self.rng.below(4) as u8);
        let pitch = 0.9 + self.rng.next_f32() * 0.2;
        let mut level = blocks!(self);
        let eggs = clutch.expect("a clutch of eggs");
        if level.set_block(nest, eggs, flags::DEFAULT) {
            level.emit_game_event(nest, glowberry_data::game_event::BLOCK_PLACE, eggs);
        }
        level.play_sound(None, nest, "minecraft:entity.turtle.lay_egg", 0.3, pitch);
        let effects = level.effects;
        self.apply_effects(effects);
        None
    }

    /// Heads straight for the nearest water when it's out on land.
    fn seek_water(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if turtle::due(mob, RETRY) {
            let at = block_at(mob.pos);
            let water = nearest(&self.world, at, [23, 4], is_open_water, |cell| {
                let [x, y, z] = [cell.x - at.x, cell.y - at.y, cell.z - at.z];
                Some(x * x + y * y + z * z)
            });
            turtle::set_bound(mob, water);
        }
        let water = turtle::bound(mob)?;
        shuffle(mob, water).or(Some(go(water)))
    }

    pub(crate) fn turtle_step(&mut self, slot: Slot, step: Option<Step>) -> Option<Step> {
        let mob = self.entities.mob_mut(slot);
        if let Some(step) = step
            && mob.travel_fluid(&self.world).is_none()
        {
            let [x, _, z] = mob.pos;
            // A sharp turn takes two ticks. The first swings it off its line.
            let ahead = heading(step.point[0] - x, step.point[2] - z);
            mob.yaw = approach_angle(mob.yaw, ahead, 90.);
        }
        step
    }
}

#[cfg(test)]
mod tests;
