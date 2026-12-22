//! The breeze: it leaps to a spot behind its target, shoots a wind charge on
//! landing and slides about when there is no room to jump.

use glowberry_anvil::Difficulty;
use glowberry_data::SoundEventId;
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, Sound},
        play::SoundSource,
    },
};

use super::{Game, Mob, Player, Pursuit, Slot, Target, distance_squared};
use crate::{
    entity::{
        fireball::Fireball,
        mob::{
            block_at, heading,
            vanilla::breeze::{Phase, SLIDE_SPEED},
        },
        physics,
        projectile::{self, Thrown},
    },
    game::effects::Living,
    world::World,
};

/// Ticks between landing and drawing breath, from there to the shot and to
/// the end of it, and from there to the next breath.
const LANDED: u16 = 2;
const SHOT: u16 = 16;
const RECOVERED: u16 = 21;
const SHOT_REST: u16 = 11;
const SHOT_RANGE: f64 = 16.;
const SHOT_SPEED: f32 = 0.7;

const INHALED: u16 = 11;
/// Ticks on the ground before another jump, when it hasn't shot.
const JUMP_REST: u16 = 10;
/// It jumps from no closer than this, with this much air above its feet.
const JUMP_RANGE: f64 = 4.;
const HEADROOM: i32 = 4;
const JUMP_ANGLES: [f64; 5] = [40., 55., 60., 75., 80.];
const MAX_JUMP: f64 = 1.222;
const GRAVITY: f64 = 0.08;
/// How far below its target it will look for somewhere to land.
const DEEPEST: i32 = 5;

/// How far a stroll goes: the shortest, and what each of two rolls adds.
const STROLL: f64 = 2.5;
const STROLL_SPREAD: f64 = 4.5;
/// Anywhere closer than this it has as good as reached, and it takes a moment
/// to think again.
const NEARBY: f64 = 1.;
const FARTHEST: f64 = 16.;
const IDLE: std::ops::RangeInclusive<u16> = 20..=100;

pub(crate) fn notices(mob: &Mob, player: &Player) -> bool {
    mob.breeze_notices(player.entity_id)
}

impl Game {
    pub(super) fn gust_goal(&mut self, slot: Slot, victim: Option<Living>) -> Option<Target> {
        let ticks = self.entities.mob_mut(slot).tick_breeze();
        let mob = self.entities.mob(slot);
        let still = Some(Target {
            feet: mob.pos,
            eyes: None,
            pursuit: Some(Pursuit::Hold),
        });
        match (mob.breeze_phase(), victim) {
            (Phase::Jumping, _) => {
                if mob.on_ground || physics::in_water(&self.world, mob.pos) {
                    self.breeze_sound(slot, "minecraft:entity.breeze.land", 1.);
                    self.entities.mob_mut(slot).set_breeze_phase(Phase::Landed);
                }
            }
            (Phase::Inhaling, _) => {
                if ticks == INHALED {
                    self.leap(slot);
                }
            }
            (Phase::Shooting, Some(victim)) => {
                self.face(slot, victim.position(self));
                if ticks == SHOT {
                    self.shoot_gust(slot, victim);
                } else if ticks == RECOVERED {
                    let mob = self.entities.mob_mut(slot);
                    mob.set_breeze_phase(Phase::Standing);
                    mob.set_breeze_wait(SHOT_REST);
                }
            }
            // It finishes a stroll even with somebody to fight.
            (Phase::Sliding, Some(_)) | (Phase::Strolling, _) => {
                let feet = centre(mob.breeze_destination());
                if victim.is_none() {
                    self.idle(slot);
                }
                return Some(Target {
                    feet,
                    eyes: None,
                    pursuit: Some(Pursuit::Visit {
                        speed: SLIDE_SPEED,
                        close: 0.5,
                    }),
                });
            }
            (Phase::Shooting | Phase::Sliding, None) => {
                self.entities
                    .mob_mut(slot)
                    .set_breeze_phase(Phase::Standing);
            }
            (Phase::Standing | Phase::Landed | Phase::Slid, None) => self.idle(slot),
            (Phase::Standing | Phase::Landed | Phase::Slid, Some(victim)) => {
                self.choose_move(slot, victim, ticks);
            }
        }
        still
    }

    /// Half the time it wanders off, otherwise it waits a while. The next wait
    /// starts while it is still walking.
    fn idle(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.breeze_wait() > 0 || !mob.on_ground {
            return;
        }
        if mob.breeze_phase() == Phase::Strolling || self.rng.below(2) == 0 {
            let wait =
                IDLE.start() + self.rng.below(u32::from(IDLE.end() - IDLE.start()) + 1) as u16;
            self.entities.mob_mut(slot).set_breeze_wait(wait);
        } else {
            let [x, y, z] = mob.pos;
            let distance =
                STROLL + self.rng.next_f64() * STROLL_SPREAD + self.rng.next_f64() * STROLL_SPREAD;
            let (sin, cos) = (self.rng.next_f64() * std::f64::consts::TAU).sin_cos();
            let cell = block_at([x + sin * distance, y, z + cos * distance]);
            if let Some(cell) = footing(&self.world, cell) {
                self.slide(slot, Phase::Strolling, cell);
            }
        }
    }

    fn slide(&mut self, slot: Slot, phase: Phase, to: BlockPos) {
        let mob = self.entities.mob_mut(slot);
        mob.set_breeze_phase(phase);
        mob.set_breeze_destination(to);
        self.breeze_sound(slot, "minecraft:entity.breeze.slide", 1.);
    }

    /// Shooting comes before jumping, and jumping before sliding.
    fn choose_move(&mut self, slot: Slot, victim: Living, ticks: u16) {
        let mob = self.entities.mob_mut(slot);
        // Anything longer is left over from idling.
        if mob.breeze_wait() > SHOT_REST {
            mob.set_breeze_wait(0);
        }
        let (pos, on_ground, wait) = (mob.pos, mob.on_ground, mob.breeze_wait());
        let landed = mob.breeze_phase() == Phase::Landed;
        if landed && ticks < LANDED {
            return;
        }
        let armed = mob.breeze_phase() != Phase::Standing;
        let distance = distance_squared(pos, victim.position(self)).sqrt();
        if armed && distance <= SHOT_RANGE {
            if wait == 0 {
                self.entities
                    .mob_mut(slot)
                    .set_breeze_phase(Phase::Shooting);
                self.breeze_sound(slot, "minecraft:entity.breeze.inhale", 1.);
                self.face(slot, victim.position(self));
            }
            return;
        }
        if !on_ground {
            return;
        }
        if distance >= JUMP_RANGE
            && (!landed || ticks >= JUMP_REST)
            && headroom(&self.world, block_at(pos))
            && let Some(cell) = self.behind(victim)
            && JUMP_ANGLES
                .iter()
                .any(|&angle| jump(pos, centre(cell), angle).is_some())
        {
            let mob = self.entities.mob_mut(slot);
            mob.set_breeze_phase(Phase::Inhaling);
            mob.set_breeze_destination(cell);
            self.face(slot, centre(cell));
            if !self.entities.mob(slot).flags.silent() {
                let hostile = SoundSource::Hostile as i32;
                self.attached_sound(slot, "minecraft:entity.breeze.charge", hostile, 1., None);
            }
        } else if ticks >= 2
            && let Some(cell) = if self.rng.below(2) == 0 {
                self.behind(victim)
            } else {
                self.between(pos, victim)
            }
            && cell != block_at(pos)
        {
            let to = centre(cell);
            let length = distance_squared(pos, to).sqrt();
            if length < NEARBY {
                let mob = self.entities.mob_mut(slot);
                mob.set_breeze_phase(mob.breeze_phase());
            } else {
                // It runs out of time before the end of a longer way.
                let share = (FARTHEST / length).min(1.);
                let cell = block_at(std::array::from_fn(|i| pos[i] + (to[i] - pos[i]) * share));
                self.slide(
                    slot,
                    Phase::Sliding,
                    footing(&self.world, cell).unwrap_or(cell),
                );
            }
        }
    }

    /// A cell four to eight blocks behind the target, about where it faces away.
    fn behind(&mut self, victim: Living) -> Option<BlockPos> {
        let yaw = match victim {
            Living::Player(index) => self.players[index].yaw,
            Living::Mob(slot) => self.entities.mob(slot).head_yaw,
            Living::Stand(slot) => self.entities.stand(slot).yaw,
        };
        let spread = (-2. * (1. - self.rng.next_f64()).ln()).sqrt()
            * (std::f64::consts::TAU * self.rng.next_f64()).cos();
        let (sin, cos) = (f64::from(yaw) + 180. + spread * 45.)
            .to_radians()
            .sin_cos();
        self.near(victim, [-sin, cos])
    }

    fn between(&mut self, from: [f64; 3], victim: Living) -> Option<BlockPos> {
        let to = victim.position(self);
        let [x, z] = [from[0] - to[0], from[2] - to[2]];
        let length = x.hypot(z).max(1.0e-7);
        self.near(victim, [x / length, z / length])
    }

    fn near(&mut self, victim: Living, [x, z]: [f64; 2]) -> Option<BlockPos> {
        let feet = victim.position(self);
        let distance = 4. + self.rng.next_f64() * 4.;
        let cell = block_at([feet[0] + x * distance, feet[1], feet[2] + z * distance]);
        footing(&self.world, cell)
    }

    fn leap(&mut self, slot: Slot) {
        let mut angles = JUMP_ANGLES;
        for end in (1..JUMP_ANGLES.len()).rev() {
            let other = self.rng.below(end as u32 + 1) as usize;
            angles.swap(end, other);
        }
        let mob = self.entities.mob_mut(slot);
        let to = centre(mob.breeze_destination());
        let launch = angles.iter().find_map(|&angle| jump(mob.pos, to, angle));
        let Some(velocity) = launch else {
            mob.set_breeze_phase(Phase::Standing);
            return;
        };
        mob.vel = velocity;
        mob.sync.mark_urgent();
        mob.set_breeze_phase(Phase::Jumping);
        self.breeze_sound(slot, "minecraft:entity.breeze.jump", 1.);
    }

    fn face(&mut self, slot: Slot, to: [f64; 3]) {
        let mob = self.entities.mob_mut(slot);
        mob.yaw = heading(to[0] - mob.pos[0], to[2] - mob.pos[2]);
        mob.head_yaw = mob.yaw;
        mob.pitch = 0.;
    }

    fn shoot_gust(&mut self, slot: Slot, victim: Living) {
        let [x, y, z] = victim.position(self);
        let height = victim.bounds(self).max[1] - y;
        let mob = self.entities.mob(slot);
        let owner = (mob.id, mob.uuid.as_u128());
        let from = [
            mob.pos[0],
            mob.pos[1] + mob.dimensions()[1] * 0.5 + 0.3,
            mob.pos[2],
        ];
        let spread = match self.world.difficulty() {
            Difficulty::Peaceful => 5.,
            Difficulty::Easy => 1.,
            Difficulty::Normal => 3.,
            Difficulty::Hard => 7.,
        };
        let aim = [x - from[0], y + height * 0.3 - from[1], z - from[2]];
        let mut charge = Fireball::new(crate::host::uuid().as_u128(), from, aim);
        charge.thrown = Some(Thrown::Gust);
        charge.power = 0.;
        charge.velocity = projectile::launch(aim, SHOT_SPEED, spread, &mut self.rng);
        charge.rotation = projectile::angles(charge.velocity);
        self.release(owner, charge);
        self.breeze_sound(slot, "minecraft:entity.breeze.shoot", 1.5);
    }

    fn breeze_sound(&mut self, slot: Slot, name: &str, volume: f32) {
        let mob = self.entities.mob(slot);
        let position = mob.pos;
        if mob.flags.silent() {
            return;
        }
        let sound = SoundEventId::from_name(name).unwrap();
        self.broadcast_entity_sound(position, f64::from(16. * volume), None, |seed| {
            encode(&Sound {
                sound,
                source: SoundSource::Hostile as i32,
                position,
                volume,
                pitch: 1.,
                seed,
            })
        });
    }
}

fn centre(cell: BlockPos) -> [f64; 3] {
    [
        f64::from(cell.x) + 0.5,
        f64::from(cell.y),
        f64::from(cell.z) + 0.5,
    ]
}

fn solid(world: &World, x: i32, y: i32, z: i32) -> bool {
    !world
        .block(BlockPos::new(x, y, z))
        .data()
        .collision
        .boxes()
        .is_empty()
}

fn headroom(world: &World, feet: BlockPos) -> bool {
    (1..=HEADROOM).all(|up| !solid(world, feet.x, feet.y + up, feet.z))
}

/// Where a jump to this column aims: level with the target over solid ground
/// or inside it, otherwise a block above the floor below.
fn footing(world: &World, cell: BlockPos) -> Option<BlockPos> {
    let solid = |down: i32| solid(world, cell.x, cell.y - down, cell.z);
    if solid(0) || solid(1) {
        return Some(cell);
    }
    (1..=DEEPEST)
        .find(|&drop| solid(drop + 1))
        .map(|drop| BlockPos::new(cell.x, cell.y - drop + 1, cell.z))
}

/// The launch that reaches half a block short of `to` at this angle, or
/// nothing if that takes too much speed.
fn jump(from: [f64; 3], to: [f64; 3], angle: f64) -> Option<[f64; 3]> {
    let [x, z] = [to[0] - from[0], to[2] - from[2]];
    let length = x.hypot(z);
    let reach = length - 0.5;
    let (sin, cos) = angle.to_radians().sin_cos();
    let rise = reach * sin / cos - (to[1] - from[1]);
    if reach <= 0. || rise <= 0. {
        return None;
    }
    let speed = 0.95 * (GRAVITY * reach * reach / (2. * cos * cos * rise)).sqrt();
    (speed <= MAX_JUMP).then(|| {
        [
            x / length * speed * cos,
            speed * sin,
            z / length * speed * cos,
        ]
    })
}

#[cfg(test)]
pub(in crate::game) mod tests;
