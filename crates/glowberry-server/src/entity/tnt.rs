//! Primed TNT: a block that hops, falls and goes off when its fuse runs out.

use std::sync::Arc;

use glowberry_data::Aabb;
use glowberry_nbt::Compound;

use super::{
    current::Immersion,
    physics::{self, Terrain},
    riding::MotionSync,
};

pub const NAME: &str = "minecraft:tnt";
/// Ticks from lighting to the blast.
pub const FUSE: i16 = 80;
pub const POWER: f32 = 4.0;

#[derive(Clone)]
pub struct PrimedTnt {
    pub portal_cooldown: u16,
    pub fire: i16,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub rotation: [f32; 2],
    pub velocity: [f64; 3],
    pub id: i32,
    pub cause_id: Option<std::num::NonZeroI32>,
    pub fuse: i16,
    pub on_ground: bool,
    pub snare: super::physics::Snare,
    pub fall: f64,
    pub removed: bool,
    pub sync: MotionSync,
    pub extra: Option<Arc<Compound>>,
}

impl PrimedTnt {
    pub fn new(uuid: u128, pos: [f64; 3], fuse: i16) -> Self {
        Self {
            uuid,
            pos,
            rotation: [0.; 2],
            velocity: [0.0; 3],
            portal_cooldown: 0,
            fire: 0,
            id: 0,
            cause_id: None,
            fuse,
            on_ground: false,
            snare: Default::default(),
            fall: 0.,
            removed: false,
            sync: MotionSync {
                base: pos,
                ..MotionSync::default()
            },
            extra: None,
        }
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let width = f64::from(0.98_f32);
        let half = width / 2.0;
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + width, z + half],
        }
    }

    /// One tick of movement. Returns whether the fuse has run out.
    pub fn advance(&mut self, terrain: &dyn Terrain) -> bool {
        if self.fire > 0 {
            self.fire -= 1;
        }
        let extra = self.extra.as_ref();
        if extra.is_none_or(|extra| extra.bool("NoGravity") != Some(true)) {
            self.velocity[1] -= 0.04;
        }
        let wanted = self.snare.take_move(&mut self.velocity);
        let moved = physics::collide_body(terrain, &self.bounds(), wanted, self.fall, false);
        moved.apply_to(&mut self.pos, wanted);
        for axis in 0..3 {
            if moved.collided[axis] {
                self.velocity[axis] = 0.0;
            }
        }
        self.on_ground = moved.landed(wanted[1]);
        self.sync.impulse = moved.collided.contains(&true);
        let bounds = self.bounds();
        if self.on_ground {
            let falls = [0.04, f64::from(0.98_f32)];
            physics::touch_down(
                terrain,
                &bounds,
                moved.delta,
                wanted[1],
                falls,
                &mut self.velocity,
            );
        }
        let contact = physics::BlockContact::apply(
            terrain,
            bounds,
            [moved.delta, wanted],
            self.on_ground,
            &mut self.velocity,
        );
        self.snare = contact.snare.after_fall(self.fall);
        if contact.breaks_fall() {
            self.fall = 0.;
        }
        self.velocity = self.velocity.map(|v| v * f64::from(0.98_f32));
        if self.on_ground {
            let [x, y, z] = self.velocity;
            self.velocity = [x * 0.7, y * -0.5, z * 0.7];
        }
        let landed = self.on_ground.then_some(moved.delta);
        let grip = f64::from(physics::grip(terrain, self.pos, || {
            physics::footing(terrain, &bounds, landed, physics::REACH)
        }));
        self.velocity[0] *= grip;
        self.velocity[2] *= grip;
        let immersion = Immersion::of(terrain, bounds);
        immersion.carry(&mut self.velocity);
        self.fall = physics::fall_after(
            self.fall,
            moved.delta[1],
            self.on_ground || immersion.water().is_some(),
        );
        self.fuse -= 1;
        self.fuse <= 0
    }
}
