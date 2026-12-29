use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FlightUpdates {
    Changes,
    AlwaysMoveAndTurn,
    PositionOnly,
}

/// Tracking belongs to a live slot. Saves and cross-level transfers only
/// carry the body, and a reused slot starts a fresh update cycle.
pub(crate) struct Tracking {
    pub base: [f64; 3],
    pub velocity: [f32; 3],
    pub angles: [u8; 2],
    pub phase: u8,
    pub grounded: bool,
    pub urgent: bool,
    pub powder: bool,
    pub burning: bool,
    pub next_burning: bool,
    pub mode: FlightUpdates,
    pub collided: bool,
    pub updates: u16,
}

impl Tracking {
    pub fn rotation(&self) -> [f32; 2] {
        self.angles.map(|a| f32::from(a as i8) * (360. / 256.))
    }

    pub(super) fn new(
        base: [f64; 3],
        velocity: [f64; 3],
        rotation: [f32; 2],
        grounded: bool,
    ) -> Self {
        Self {
            base,
            velocity: velocity.map(|v| v as f32),
            angles: rotation.map(glowberry_protocol::packets::play::pack_angle),
            grounded,
            phase: 0,
            urgent: false,
            powder: false,
            burning: false,
            next_burning: false,
            mode: FlightUpdates::Changes,
            collided: false,
            updates: 0,
        }
    }
}

pub(super) struct Tracked<T> {
    pub(super) body: T,
    pub(super) tracking: Tracking,
}

impl Entities {
    pub(crate) fn reset_movement_base(&mut self, slot: Slot) {
        if matches!(
            slot.pool(),
            ORBS | ARROWS | FALLING_BLOCKS | FIREBALLS | LARGE_FIREBALLS | ICE_BALLS
                ..=WIND_CHARGES | EYES | BOBBERS
        ) {
            let pos = self.identity(slot).2;
            let rotation = self.rotation(slot);
            let grounded = self.on_ground(slot);
            let tracking = self.tracking_mut(slot);
            tracking.base = pos;
            tracking.angles = rotation.map(glowberry_protocol::packets::play::pack_angle);
            tracking.grounded = grounded;
            tracking.updates = 0;
        }
    }

    pub(crate) fn tracking(&self, slot: Slot) -> &Tracking {
        match slot.pool() {
            ORBS => &self.orbs.get(slot).tracking,
            ARROWS => &self.arrows.get(slot).tracking,
            FALLING_BLOCKS => &self.falling_blocks.get(slot).tracking,
            FIREBALLS => &self.fireballs.get(slot).tracking,
            LARGE_FIREBALLS => &self.large_fireballs.get(slot).tracking,
            pool @ ICE_BALLS..=WIND_CHARGES => &self.thrown[pool - ICE_BALLS].get(slot).tracking,
            EYES => &self.eyes.get(slot).tracking,
            BOBBERS => &self.bobbers.get(slot).tracking,
            _ => unreachable!("untracked pool"),
        }
    }

    pub(crate) fn tracking_mut(&mut self, slot: Slot) -> &mut Tracking {
        match slot.pool() {
            ORBS => &mut self.orbs.get_mut(slot).tracking,
            ARROWS => &mut self.arrows.get_mut(slot).tracking,
            FALLING_BLOCKS => &mut self.falling_blocks.get_mut(slot).tracking,
            FIREBALLS => &mut self.fireballs.get_mut(slot).tracking,
            LARGE_FIREBALLS => &mut self.large_fireballs.get_mut(slot).tracking,
            pool @ ICE_BALLS..=WIND_CHARGES => {
                &mut self.thrown[pool - ICE_BALLS].get_mut(slot).tracking
            }
            EYES => &mut self.eyes.get_mut(slot).tracking,
            BOBBERS => &mut self.bobbers.get_mut(slot).tracking,
            _ => unreachable!("untracked pool"),
        }
    }
}
