//! Carrot raids share ground navigation with breeding and fleeing. Only the
//! time until the next bite survives a save, alongside the coat and age.
use super::*;
use crate::{
    block::{BlockWorld, flags},
    entity::mob::{approach_angle, block_at, navigation::Step},
    game::effects::Living,
    rng::Rng,
    world::World,
};
use glowberry_data::{block, property::AGE};
use glowberry_protocol::packets::block::LevelEvent;
use vanilla::rabbit::{delay, set_delay};

const RAID: u8 = 1;
const STROLL: u8 = 2;
const CHECK_REACH: u8 = 3;
const FINISHED: u8 = 1 << 7;

fn roll(rng: &mut Rng, bound: u32) -> u32 {
    #[cfg(test)]
    if let Some(value) = tests::aligned_draw(bound) {
        return value;
    }
    rng.below(bound)
}

fn visit(p: BlockPos, speed: f32) -> Target {
    Target {
        feet: [f64::from(p.x) + 0.5, f64::from(p.y), f64::from(p.z) + 0.5],
        eyes: Some(f64::from(p.y)),
        pursuit: Some(Pursuit::Visit { speed, close: 0. }),
    }
}

// Unlike a path endpoint, a stroll sample needs support at the sampled
// height. Farmland fails that check even when bare. A point sampled inside
// the soil can still rise to the surface. Prefer grass over other floors.
fn stroll(world: &World, origin: BlockPos, rng: &mut Rng) -> Option<BlockPos> {
    let mut best = None;
    let candidates = std::array::from_fn::<_, 10, _>(|_| {
        BlockPos::new(
            origin.x + roll(rng, 21) as i32 - 10,
            origin.y + roll(rng, 15) as i32 - 7,
            origin.z + roll(rng, 21) as i32 - 10,
        )
    });
    for mut p in candidates {
        let below = |p: BlockPos| world.block(BlockPos::new(p.x, p.y - 1, p.z));
        let support = below(p);
        if !support.data().is_solid() || support.block() == block::FARMLAND.block() {
            continue;
        }
        while p.y < world.max_y() && world.block(p).data().is_solid() {
            p.y += 1;
        }
        if p.y >= world.max_y() || !world.block(p).data().fluid.is_empty() {
            continue;
        }
        if below(p).block() == block::GRASS_BLOCK.block() {
            return Some(p);
        }
        best.get_or_insert(p);
    }
    best
}

fn on_farmland(world: &World, p: BlockPos) -> bool {
    world.block(BlockPos::new(p.x, p.y - 1, p.z)).block() == block::FARMLAND.block()
}

fn find_crop(world: &World, origin: BlockPos, ripe: BlockState) -> Option<BlockPos> {
    let mut best = None;
    let mut order = None;
    for x in (origin.x - 16) >> 4..=(origin.x + 16) >> 4 {
        for z in (origin.z - 16) >> 4..=(origin.z + 16) >> 4 {
            let Some(chunk) = world.loaded(ChunkPos { x, z }) else {
                continue;
            };
            chunk.find_blocks(
                origin.y - 1..=origin.y + 1,
                |state| state == ripe,
                |dx, y, dz| {
                    let p = BlockPos::new(x * 16 + dx as i32, y, z * 16 + dz as i32);
                    let (a, b) = (p.x - origin.x, p.z - origin.z);
                    // Square rings, centre out along x, positive before negative.
                    let radius = a.abs().max(b.abs());
                    let key = (
                        (y - origin.y).abs(),
                        y < origin.y,
                        radius,
                        a.abs(),
                        a < 0,
                        b.abs(),
                        b < 0,
                    );
                    if radius < 16 && order.is_none_or(|old| key < old) && on_farmland(world, p) {
                        order = Some(key);
                        best = Some(p);
                    }
                },
            );
        }
    }
    best
}

// The recorded turn has a small periodic error relative to atan2. It follows
// the length error of a fast inverse square root on a 1/256 sine grid.
// Even a fraction of a degree can select a different 16-bit hop direction.
fn heading(dx: f64, dz: f64) -> f32 {
    let square = dx * dx + dz * dz;
    if square == 0. {
        return 0.;
    }
    let guess = f64::from_bits(0x5fe6_eb50_c7b5_37a9 - (square.to_bits() >> 1));
    let scale = guess * (1.5 - 0.5 * square * guess * guess);
    let short = dx.abs().min(dz.abs());
    let long = dx.abs().max(dz.abs());
    let pivot = (short * scale * 256.).round() / 256.;
    let length = square.sqrt();
    let bias = (length * scale - 1.) * (short - pivot * length) / long;
    let sign = (dx.abs() < dz.abs()) ^ (dx * dz < 0.);
    let angle = dz.atan2(dx) + if sign { -bias } else { bias };
    angle.to_degrees() as f32 - 90.
}

impl Game {
    pub(crate) fn rabbit_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            return None;
        }
        let active = self.players.iter().any(|p| {
            p.game_mode != GameMode::Spectator && distance_squared(p.position, mob.pos) < 32. * 32.
        });
        let can_stroll = vanilla::rabbit::tick_idle(mob, active);
        let goal = self.rabbit_target(slot, target, can_stroll);
        let mob = self.entities.mob_mut(slot);
        if delay(mob) > 0 {
            set_delay(mob, (delay(mob) - roll(&mut self.rng, 3) as i32).max(0));
        }
        goal
    }

    fn rabbit_target(
        &mut self,
        slot: Slot,
        target: Option<Target>,
        can_stroll: bool,
    ) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.panicking()
            || target.is_some_and(|t| matches!(t.pursuit, Some(Pursuit::Breed | Pursuit::Tempt)))
        {
            mob.state[2] = 0;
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
                mob.state[2] = 0;
                if mob.state[4] == 0 && hostile::melee_reach(mob.bbox(), bounds, 0.8) {
                    mob.state[4] = 20;
                    let silent = mob.flags.silent();
                    if self.strike_living(slot, victim, 8.) && !silent {
                        self.entity_sound("minecraft:entity.rabbit.attack", pos, 1., 1.);
                    }
                }
                return Some(chase);
            }
        } else {
            let player = self
                .players
                .iter()
                .filter(|p| hostile::attackable(p) && distance_squared(p.position, pos) < 64.)
                .map(|p| p.position)
                .min_by(|a, b| distance_squared(*a, pos).total_cmp(&distance_squared(*b, pos)));
            let threat = self
                .nearby_companion(pos, 10., |other| {
                    matches!(
                        other.type_id.name(),
                        vanilla::companions::WOLF | "minecraft:fox"
                    ) || (other.ty.hostile.is_some() && distance_squared(pos, other.pos) < 16.)
                })
                .map(|slot| self.entities.mob(slot).pos);
            if let Some(nearest) = player
                .into_iter()
                .chain(threat)
                .min_by(|a, b| distance_squared(*a, pos).total_cmp(&distance_squared(*b, pos)))
            {
                self.entities.mob_mut(slot).state[2] = 0;
                return Some(companions::flee(pos, nearest, 2.2));
            }
        }
        let mob = self.entities.mob_mut(slot);
        let origin = block_at(pos);
        let update = mob.goal_update();
        let search = update && mob.state[0] == 0;
        let hold = Target {
            feet: pos,
            eyes: None,
            pursuit: Some(Pursuit::Hold),
        };
        let ripe = block::CARROTS.with(AGE, 7).unwrap();
        let griefing = self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true);
        // Even a search while still full starts a fresh wait. A bite replaces
        // that wait with ten goal updates, independently of MoreCarrotTicks.
        if search {
            mob.state[0] = (200 + roll(&mut self.rng, 200)).div_ceil(2) as u8;
        } else if update {
            mob.state[0] -= 1;
        }
        // The raid can bite until the next goal update. Keep its crop even
        // when the search starts in mid-air or the path is already complete.
        let valid_crop =
            |crop| griefing && self.world.block(crop) == ripe && on_farmland(&self.world, crop);
        let crop = if mob.state[2] == CHECK_REACH {
            mob.state[2] = RAID;
            (!update)
                .then(|| mob.visit_target())
                .filter(|&p| valid_crop(p))
        } else if search && griefing && delay(mob) <= 0 {
            find_crop(&self.world, origin, ripe)
        } else {
            None
        };
        if let Some(crop) = crop {
            if search {
                mob.start_visit(crop);
                mob.state[2] = CHECK_REACH;
            }
            let raid = visit(crop, 0.7);
            let [x, y, z] = raid.feet;
            if distance_squared(pos, [x, y + 0.5, z]) < 1. {
                set_delay(mob, 40);
                mob.state[2] = RAID;
                mob.state[0] = 10;
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                level.set_block(crop, ripe.with(AGE, 6).unwrap(), flags::DEFAULT);
                level.level_event(None, LevelEvent::DESTROY_BLOCK, crop, i32::from(ripe.id()));
                let effects = level.effects;
                self.apply_effects(effects);
            }
            // A diagonal neighbour can be in reach and still need a hop.
            return Some(raid);
        }

        let path = mob.path_target();
        if mob.state[2] == STROLL
            && let Some(p) = path
        {
            return Some(visit(p, 0.6));
        }
        // The path outlives the raid goal. A successful stroll selection
        // replaces it, even in mid-air when no new route can be started.
        if update
            && can_stroll
            && roll(&mut self.rng, 60) == 0
            && let Some(p) = stroll(&self.world, origin, &mut self.rng)
        {
            mob.start_visit(p);
            mob.state[2] = STROLL;
            return Some(visit(p, 0.6));
        }
        if mob.state[2] == RAID
            && let Some(crop) = path
            && (delay(mob) > 0 || valid_crop(crop))
        {
            return Some(visit(crop, 0.7));
        }
        mob.state[2] = 0;
        // Keep a nearby player's look target without starting a second
        // stroll through the generic navigation fallback.
        let mut idle = target.unwrap_or(hold);
        idle.pursuit.get_or_insert(Pursuit::Hold);
        Some(idle)
    }

    pub(crate) fn rabbit_jump(&mut self, slot: Slot, step: Option<Step>) -> Option<Step> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai
            || mob.health <= 0.
            || mob.vehicle != 0
            || mob.travel_fluid(&self.world).is_some()
        {
            return step;
        }
        // The last waypoint still steers a rabbit as it slides to a stop.
        // Before the first route the recorded heading is towards the origin.
        let [x, _, z] = mob.pos;
        if let Some(step) = step {
            let point = block_at(step.point);
            let waypoint = 1 + ((point.x & 7) * 8 + (point.z & 7)) as u8;
            // A route that finished during the wait for a hop stays finished
            // when a later search requests the same waypoint from rest.
            let reached = mob.on_ground && mob.at_waypoint(step.point);
            if reached && mob.state[3] == waypoint | FINISHED {
                return None;
            }
            mob.state[3] = if reached && mob.state[1] > 1 {
                waypoint | FINISHED
            } else {
                waypoint
            };
            let facing = heading(step.point[0] - x, step.point[2] - z);
            mob.yaw = approach_angle(mob.yaw, facing, 90.);
        } else if mob.on_ground && (mob.ticks == 0 || mob.state[1] != 0) {
            let [dx, dz] = if let Some(last) = (mob.state[3] & !FINISHED).checked_sub(1) {
                let offset = |axis: f64, bits: u8| {
                    let cell = axis.floor() as i32;
                    let delta = (i32::from(bits) - cell + 4).rem_euclid(8) - 4;
                    f64::from(cell + delta) + 0.5 - axis
                };
                [offset(x, last >> 3), offset(z, last & 7)]
            } else {
                [-x, -z]
            };
            mob.yaw = approach_angle(mob.yaw, heading(dx, dz), 90.);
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
        if mob.state[1] > 0 || mob.ticks == 0 {
            return None;
        }
        // A hop can reverse direction in one tick. The impulse and the
        // following acceleration use the same 16-bit heading.
        mob.yaw = heading(dx, dz);
        mob.clear_small_motion();
        let high = step.point[1] > mob.pos[1] + 0.5;
        let lift: f32 = if high {
            0.5
        } else if step.speed > 0.2 {
            0.3
        } else {
            0.2
        };
        mob.vel[1] = f64::from(lift) + 0.1 * f64::from(mob.effects.level("minecraft:jump_boost"));
        // From rest the recorded launch adds a 0.1 impulse at a 2:3 slope.
        if mob.vel[0].hypot(mob.vel[2]) < 0.01 {
            let impulse = f64::from(0.1_f32) / 13_f64.sqrt();
            let [x, z] = physics::hop_heading(mob.yaw).map(f64::from);
            mob.vel[0] += x * 2. * impulse;
            mob.vel[1] += 3. * impulse;
            mob.vel[2] += z * 2. * impulse;
        }
        let (id, pos, silent, baby) = (mob.id, mob.pos, mob.flags.silent(), mob.age < 0);
        if !silent {
            let pitch =
                (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + if baby { 1.5 } else { 1. };
            self.entity_sound("minecraft:entity.rabbit.jump", pos, 0.4, pitch);
        }
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 1,
            }),
        );
        Some(step)
    }
}

#[cfg(test)]
mod tests;
