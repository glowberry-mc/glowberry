//! A fishing line is transient. All its state, including the independent
//! sequence for water motion, fish and experience, lives in the bobber pool.

pub const UPDATE_INTERVAL: u8 = 5;

use glowberry_data::{Aabb, block};
use glowberry_features::random::CarverRandom;
use glowberry_protocol::packets::block::BlockPos;

use super::{
    current::Immersion,
    mob::block_at,
    physics::{self, Terrain},
    projectile,
};
use crate::rng::Rng;

pub const NAME: &str = "minecraft:fishing_bobber";

#[derive(Clone, Copy)]
enum Phase {
    Flying,
    Attached { id: i32, settled: bool },
    Waiting(i32),
    Approaching { ticks: i32, angle: f32 },
    Biting(i32),
}

pub enum Ripple {
    Splash([f64; 3], i32),
    Wake {
        pos: [f64; 3],
        direction: [f32; 2],
        bubble: bool,
    },
    Bite(f32),
}

pub struct Bobber {
    pub fall: f64,
    pub snare: physics::Snare,
    pub extra: Option<std::sync::Arc<glowberry_nbt::Compound>>,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub facing: [f32; 2],
    pub id: i32,
    pub owner: i32,
    pub luck: f32,
    pub lure: i32,
    pub removed: bool,
    pub open: bool,
    /// A mob threw it back, so it may hook its own angler.
    pub returning: bool,
    pub ticks: u16,
    pub random: CarverRandom,
    phase: Phase,
    grounded: u16,
    submerged: bool,
    dry: u8,
    dive: f32,
}

impl Bobber {
    pub fn cast(id: i32, owner: i32, eye: [f64; 3], yaw: f32, pitch: f32, rng: &mut Rng) -> Self {
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        let slope = -f64::from(pitch).to_radians().tan().clamp(-5.0, 5.0);
        let scale = 0.5 + 0.6 / slope.hypot(1.0);
        Self {
            fall: 0.,
            facing: [yaw, -pitch],
            snare: Default::default(),
            uuid: crate::host::uuid().as_u128(),
            pos: [eye[0] - sin * 0.3, eye[1], eye[2] + cos * 0.3],
            velocity: [-sin, slope, cos]
                .map(|v| v * (scale + (rng.next_f64() - rng.next_f64()) * 0.0103365)),
            id,
            owner,
            extra: None,
            luck: 0.0,
            lure: 0,
            removed: false,
            open: true,
            returning: false,
            ticks: 0,
            random: CarverRandom::new(rng.next_u64() as i64),
            phase: Phase::Flying,
            grounded: 0,
            submerged: false,
            dry: 0,
            dive: CarverRandom::new(0).next_f32(),
        }
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - 0.125, y, z - 0.125],
            max: [x + 0.125, y + 0.25, z + 0.125],
        }
    }

    pub(super) fn set_grounded(&mut self, on: bool) {
        if on != self.grounded() {
            self.grounded = u16::from(on);
        }
    }

    pub(super) fn rotation(&self) -> [f32; 2] {
        if let Some([yaw, pitch]) = self.extra.as_ref().and_then(|nbt| nbt.list("Rotation"))
            && let (Some(yaw), Some(pitch)) = (yaw.as_float(), pitch.as_float())
        {
            return [yaw, pitch];
        }
        self.facing
    }

    pub fn grounded(&self) -> bool {
        self.grounded != 0
    }

    pub fn expired(&self) -> bool {
        self.grounded >= 1200
    }

    pub fn flying(&self) -> bool {
        matches!(self.phase, Phase::Flying)
    }

    pub fn biting(&self) -> bool {
        matches!(self.phase, Phase::Biting(_))
    }

    pub fn target(&self) -> Option<i32> {
        match self.phase {
            Phase::Attached { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn in_range(&self, player: [f64; 3]) -> bool {
        projectile::length_squared(std::array::from_fn(|i| player[i] - self.pos[i])) <= 32.0 * 32.0
    }

    /// Turns back from a mob it can't hook.
    pub fn bounce(&mut self) {
        self.velocity = self.velocity.map(|axis| axis * -0.5);
        self.returning = true;
    }

    pub fn follow(&mut self, point: Option<[f64; 3]>) {
        let Phase::Attached { id, settled } = self.phase else {
            return;
        };
        self.snare = Default::default();
        self.velocity = [0.0; 3];
        let Some(point) = point else {
            self.phase = Phase::Flying;
            return;
        };
        // Stop for one tick after contact before following the target.
        if settled {
            self.pos = point;
        }
        self.phase = Phase::Attached { id, settled: true };
    }

    pub fn step(
        &mut self,
        terrain: &dyn Terrain,
        target: Option<i32>,
        rain: bool,
        sky: bool,
    ) -> (Option<Ripple>, physics::BubbleSurfaces) {
        self.ticks = self.ticks.wrapping_add(1);
        Immersion::of(terrain, self.bounds()).carry(&mut self.velocity);
        let at = block_at(self.pos);
        let water = terrain.block(at).data().fluid;
        let wet = water.is_water();
        let above = BlockPos::new(at.x, at.y + 1, at.z);
        let height = if wet {
            f64::from(physics::fluid_level(
                water,
                terrain.block(above).data().fluid,
            ))
        } else {
            0.0
        };
        let surface = f64::from(at.y) + height;
        let submerged = wet && self.pos[1] + 0.001 < surface;
        if submerged && !self.submerged && self.ticks > 1 {
            // Water entry consumes the sound pitch and six pairs of bubble
            // and splash positions before the next buoyancy roll.
            self.random.next_f32();
            self.random.next_f32();
            for _ in 0..30 {
                self.random.next_f64();
            }
        }
        self.submerged = submerged;
        let mut ripple = None;
        if self.flying() {
            if wet {
                self.phase = Phase::Waiting(0);
                self.velocity[0] *= 0.3;
                self.velocity[1] *= 0.2;
                self.velocity[2] *= 0.3;
                return (None, Default::default());
            }
            if let Some(id) = target {
                self.phase = Phase::Attached { id, settled: false };
            } else if !self.grounded() {
                self.velocity[1] -= f64::from(0.03_f32);
            }
        } else {
            let mut error = self.pos[1] + self.velocity[1] - surface;
            if error.abs() < 0.01 {
                error += error.signum() * 0.1;
            }
            self.velocity[0] *= 0.9;
            self.velocity[2] *= 0.9;
            self.velocity[1] -= error * f64::from(self.random.next_f32()) * 0.2;

            if matches!(self.phase, Phase::Waiting(_)) {
                self.open = true;
            } else {
                self.open = self.open && self.dry < 10 && open_water(terrain, at);
            }
            if wet {
                self.dry = self.dry.saturating_sub(1);
                if self.biting() {
                    // The client can predict the tug from the UUID and level clock.
                    let mut sync = CarverRandom::new(self.uuid as i64 ^ terrain.game_time());
                    self.velocity[1] -= f64::from(sync.next_f32() * sync.next_f32() * 0.1);
                    self.dive = sync.next_f32();
                }
                ripple = self.fish(terrain, rain, sky);
            } else {
                self.dry = (self.dry + 1).min(10);
                self.velocity[1] -= f64::from(0.03_f32);
            }
        }

        let wanted = self.snare.take_move(&mut self.velocity);
        let movement = physics::collide_body(terrain, &self.bounds(), wanted, self.fall, false);
        self.grounded = if movement.landed(wanted[1]) {
            self.grounded + 1
        } else {
            0
        };
        movement.apply_to(&mut self.pos, wanted);
        let mut contact = physics::BlockContact::apply(
            terrain,
            self.bounds(),
            [movement.delta, wanted],
            self.grounded(),
            &mut self.velocity,
        );
        contact.snare = contact.snare.after_fall(self.fall);
        self.snare = contact.snare;
        self.fall = if self.grounded() || wet || !contact.surfaces.is_empty() {
            0.
        } else {
            contact.after_flight(self.fall, movement.delta[1])
        };
        for i in 0..3 {
            self.velocity[i] = if movement.collided[i] {
                0.0
            } else {
                self.velocity[i] * 0.92
            };
        }
        if self.flying() && (self.grounded() || movement.collided[0] || movement.collided[2]) {
            self.velocity = [0.0; 3];
        }
        projectile::turn_towards(&mut self.facing, self.velocity);
        (ripple, contact.surfaces)
    }

    fn fish(&mut self, terrain: &dyn Terrain, rain: bool, sky: bool) -> Option<Ripple> {
        let rng = &mut self.random;
        let pace =
            1 + i32::from(rng.next_f32() < 0.25 && rain) - i32::from(rng.next_f32() < 0.5 && !sky);
        let [x, y, z] = self.pos;
        let point = |angle: f32, radius: f32| {
            let (sin, cos) = angle.to_radians().sin_cos();
            let pos = [
                x + f64::from(sin * radius),
                y.floor() + 1.0,
                z + f64::from(cos * radius),
            ];
            (pos, [sin, cos])
        };
        // Flowing water supports ripples and their random draws, even though
        // it rules out open water for treasure.
        let over_water = |[x, y, z]: [f64; 3]| {
            terrain
                .block(block_at([x, y - 1.0, z]))
                .data()
                .fluid
                .is_water()
        };
        let mut effect = None;
        self.phase = match self.phase {
            Phase::Waiting(0) => Phase::Waiting((rng.between(100, 600) - self.lure).max(0)),
            Phase::Waiting(left) => {
                let ticks = left - pace;
                let chance = 0.15
                    + match ticks {
                        ..20 => (20 - ticks) as f32 * 0.05,
                        20..40 => (40 - ticks) as f32 * 0.02,
                        40..60 => (60 - ticks) as f32 * 0.01,
                        _ => 0.0,
                    };
                if rng.next_f32() < chance {
                    let (pos, _) = point(rng.next_f32() * 360.0, 2.5 + rng.next_f32() * 3.5);
                    if over_water(pos) {
                        effect = Some(Ripple::Splash(pos, 2 + rng.below(2)));
                    }
                }
                if ticks > 0 {
                    Phase::Waiting(ticks)
                } else {
                    Phase::Approaching {
                        angle: rng.next_f32() * 360.0,
                        ticks: rng.between(20, 80),
                    }
                }
            }
            Phase::Approaching { ticks, angle } if ticks > pace => {
                let ticks = ticks - pace;
                let angle = angle + ((rng.next_f64() - rng.next_f64()) * 9.188) as f32;
                let (pos, direction) = point(angle, ticks as f32 * 0.1);
                if over_water(pos) {
                    effect = Some(Ripple::Wake {
                        pos,
                        direction,
                        bubble: rng.next_f32() < 0.15,
                    });
                }
                Phase::Approaching { ticks, angle }
            }
            Phase::Approaching { .. } => {
                let pitch = 1.0 + (rng.next_f32() - rng.next_f32()) * 0.4;
                effect = Some(Ripple::Bite(pitch));
                self.velocity[1] = f64::from(-0.4 * (0.6 + self.dive * 0.4));
                Phase::Biting(rng.between(20, 40))
            }
            Phase::Biting(1) => Phase::Waiting(0),
            Phase::Biting(ticks) => Phase::Biting(ticks - 1),
            _ => unreachable!("only floating hooks attract fish"),
        };
        effect
    }
}

/// Each of four 5 by 5 layers must be uniform. Source water with no
/// collision can give way to air and lily pads, but never the reverse.
fn open_water(terrain: &dyn Terrain, at: BlockPos) -> bool {
    let mut above = false;
    for y in at.y - 1..=at.y + 2 {
        let mut layer = None;
        for x in at.x - 2..=at.x + 2 {
            for z in at.z - 2..=at.z + 2 {
                let state = terrain.block(BlockPos::new(x, y, z));
                let data = state.data();
                let air = data.is_air() || state == block::LILY_PAD;
                if !air
                    && !(data.fluid.is_water()
                        && data.fluid.is_source()
                        && data.collision.boxes().is_empty())
                {
                    return false;
                }
                if layer.replace(air).is_some_and(|previous| previous != air) {
                    return false;
                }
            }
        }
        let air = layer == Some(true);
        if air && y == at.y - 1 || !air && above {
            return false;
        }
        above = air;
    }
    true
}
