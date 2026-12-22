//! Turtles roam the sea, come home to lay and make for the water when
//! they're stranded. They dig while they fidget around the nest.

use super::*;
use crate::{
    block::{BlockWorld, flags},
    entity::mob::{block_at, heading, navigation::Step},
    world::World,
};
use glowberry_data::{BlockState, block, property};
use vanilla::turtle::{self, EGGS, HOMING, LAYING, RESTLESS, has, set};

/// How close to home it digs, and how close is close enough.
const BEACH: f64 = 9.;
const HOME: f64 = 7.;
/// An adult further off than this now and then heads home.
const FAR: f64 = 16.;
const HOP: f64 = 16.;
const DIG_TICKS: u8 = 200;
const DIG_REACH: f64 = 0.87;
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
            return self.dig_nest(slot);
        }
        if !eggs && target.is_some_and(|t| t.pursuit.is_some()) {
            return target;
        }
        let homesick =
            mob.age >= 0 && away > FAR && (eggs || (mob.goal_update() && self.rng.below(700) == 0));
        if homesick && !has(mob, HOMING) {
            mob.reset_navigation();
            turtle::set_bound(mob, None);
            set(mob, HOMING, true);
        }
        if has(mob, HOMING) {
            if away >= HOME {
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

    /// One leg of the way home. The bearing is loose until it gets close.
    fn hop_home(&mut self, slot: Slot, home: BlockPos, away: f64) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if let Some(leg) = mob.path_target() {
            return Some(go(leg));
        }
        let (pos, [dx, dz]) = (mob.pos, gap(mob.pos, home));
        let bearing = dz.atan2(dx);
        for _ in 0..10 {
            let loose = away > HOP && self.rng.below(2) == 0;
            let spread: f64 = if loose { 90. } else { 18. };
            let turn = bearing + self.rng.between_f64(-spread, spread).to_radians();
            let [x, z] = [pos[0] + turn.cos() * HOP, pos[2] + turn.sin() * HOP];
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
        let near = |mob: &Mob, nest| {
            let [dx, dz] = gap(mob.pos, nest);
            dx.hypot(dz) < DIG_REACH && mob.on_ground
        };
        let there = nest.is_some_and(|nest| near(mob, nest));
        let due = turtle::due(mob, RETRY);
        if due && !turtle::persists(mob, there) {
            // It picks a fresh spot once it has had a wander.
            turtle::set_bound(mob, None);
            return None;
        }
        let nest = match nest {
            Some(nest) => nest,
            None if due => {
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
            None => return None,
        };
        if !near(mob, nest) {
            // Between tries it fidgets, so it may wander off the nest.
            let walking = mob.path_target() == Some(nest);
            // A route may end in the next cell, which can leave it just out of
            // reach. After a few tries, or once it has begun to dig, it shuffles
            // straight over.
            if (has(mob, LAYING) || turtle::tries(mob) > 3)
                && let Some(last) = shuffle(mob, nest)
            {
                return Some(last);
            }
            return (due || walking).then(|| go_beside(nest));
        }
        set(mob, LAYING, true);
        if turtle::dig(mob) < DIG_TICKS {
            return None;
        }
        turtle::finish_laying(mob);
        mob.reset_navigation();
        let clutch = block::TURTLE_EGG.with(property::EGGS, 1 + self.rng.below(4) as u8);
        let pitch = 0.9 + self.rng.next_f32() * 0.2;
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        level.set_block(nest, clutch.expect("a clutch of eggs"), flags::DEFAULT);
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
            mob.yaw = heading(step.point[0] - x, step.point[2] - z);
        }
        step
    }
}

#[cfg(test)]
mod tests;
