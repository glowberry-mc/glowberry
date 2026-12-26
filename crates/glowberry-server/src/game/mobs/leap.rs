//! Long jumps, for the mobs that leap out of places they can't walk from.
use super::*;
use crate::{
    entity::mob::{block_at, heading},
    world::World,
};

const GRAVITY: f64 = 0.08;
const ANGLES: [u8; 4] = [65, 70, 75, 80];
const DRAWS: usize = 20;

/// Where a mob means to land and the launch angle in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Leap {
    pub to: BlockPos,
    pub degrees: u8,
}

impl Leap {
    /// The launch that carries a mob into its cell, stopping half a block
    /// short of the centre. There is no drag on the way.
    pub(super) fn launch(self, from: [f64; 3]) -> Option<[f64; 3]> {
        let dx = f64::from(self.to.x) + 0.5 - from[0];
        let dy = f64::from(self.to.y) + 0.5 - from[1];
        let dz = f64::from(self.to.z) + 0.5 - from[2];
        let across = dx.hypot(dz);
        let short = across - 0.5;
        let (sin, cos) = f64::from(self.degrees).to_radians().sin_cos();
        let rise = short * sin / cos - dy;
        if across <= 0.5 || rise <= 0. {
            return None;
        }
        let speed = (GRAVITY * short * short / (2. * cos * cos * rise)).sqrt() * 0.95;
        let flat = speed * cos / across;
        Some([dx * flat, speed * sin, dz * flat])
    }

    /// Whether the arc keeps clear of blocks until it comes down on target.
    fn clears(self, world: &World, mob: &Mob) -> bool {
        let Some(mut velocity) = self.launch(mob.pos) else {
            return false;
        };
        let mut bounds = mob.bbox();
        for _ in 0..64 {
            let moved = physics::collide(world, &bounds, velocity);
            let walled = moved.collided[0] || moved.collided[2];
            let bumped = moved.collided[1] && velocity[1] > 0.;
            for axis in 0..3 {
                bounds.min[axis] += moved.delta[axis];
                bounds.max[axis] += moved.delta[axis];
            }
            let down = bounds.min[1] < f64::from(self.to.y);
            if walled || bumped || moved.collided[1] || down {
                let landed = down || moved.landed(velocity[1]);
                return landed && bounds.min[1] < f64::from(self.to.y) + 1.;
            }
            velocity[1] -= GRAVITY;
        }
        false
    }
}

/// Sends the mob off. Returns whether it had the ground to push off from.
pub(super) fn take_off(mob: &mut Mob, leap: Leap) -> bool {
    let Some(velocity) = leap.launch(mob.pos).filter(|_| mob.on_ground) else {
        return false;
    };
    mob.vel = velocity;
    mob.yaw = heading(velocity[0], velocity[2]);
    mob.head_yaw = mob.yaw;
    mob.sync.mark_urgent();
    true
}

/// The cells within reach, other than its own column, that `fits` accepts.
pub(super) fn cells(
    from: BlockPos,
    [across, up]: [i32; 2],
    mut fits: impl FnMut(BlockPos) -> bool,
) -> SmallVec<[BlockPos; 128]> {
    let mut cells = SmallVec::new();
    for dx in -across..=across {
        for dy in -up..=up {
            for dz in -across..=across {
                let at = BlockPos::new(from.x + dx, from.y + dy, from.z + dz);
                if (dx, dz) != (0, 0) && fits(at) {
                    cells.push(at);
                }
            }
        }
    }
    cells
}

impl Game {
    /// Draws a landing it can't reach on foot, favouring far ones.
    pub(super) fn choose_leap(
        &mut self,
        slot: Slot,
        cells: &[BlockPos],
        reach: u32,
    ) -> Option<Leap> {
        let mob = self.entities.mob(slot);
        let from = block_at(mob.pos);
        let weight = |at: BlockPos| {
            let [x, y, z] = [at.x - from.x, at.y - from.y, at.z - from.z];
            (x * x + y * y + z * z) as u32
        };
        let total = cells.iter().map(|&at| weight(at)).sum::<u32>();
        if total == 0 {
            return None;
        }
        // Far enough to walk to a corner of the area with a little to spare.
        let budget = reach as usize * 15 + 10;
        self.pathfinder.survey(&self.world, mob, reach, budget);
        for _ in 0..DRAWS {
            let mut draw = self.rng.below(total);
            let &to = cells.iter().find(|&&at| {
                let share = weight(at);
                let hit = draw < share;
                draw = draw.wrapping_sub(share);
                hit
            })?;
            if self.pathfinder.strolls_to(from, to) {
                continue;
            }
            let mut angles = ANGLES;
            for i in (1..angles.len()).rev() {
                angles.swap(i, self.rng.below(i as u32 + 1) as usize);
            }
            let mob = self.entities.mob(slot);
            let mut leaps = angles.into_iter().map(|degrees| Leap { to, degrees });
            if let Some(leap) = leaps.find(|leap| leap.clears(&self.world, mob)) {
                return Some(leap);
            }
        }
        None
    }
}
