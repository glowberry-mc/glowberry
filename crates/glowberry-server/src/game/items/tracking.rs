use super::*;
use crate::entity::FlightUpdates;

impl Game {
    pub(super) fn sync_fixed(&mut self, slot: Slot, viewers: bool) {
        let (id, speed, sent, first) = if slot.pool() == CRYSTALS {
            let crystal = self.entities.crystal_mut(slot);
            if crystal.removed {
                return;
            }
            let Some(initial) = crystal.sent_velocity.take() else {
                return;
            };
            (crystal.id, crystal.velocity, initial, true)
        } else {
            let cloud = self.entities.cloud_mut(slot);
            if cloud.removed
                || !cloud.first_update
                    && cloud.age != cloud.wait
                    && (cloud.waiting() || cloud.shrink == 0.)
            {
                return;
            }
            let first = std::mem::take(&mut cloud.first_update);
            let speed = cloud.saved.motion();
            let sent = cloud.sent_velocity;
            if velocity_changed(sent.map(f64::from), speed) {
                cloud.sent_velocity = speed.map(|v| v as f32);
            }
            (cloud.id, speed, sent, first)
        };
        if !viewers {
            return;
        }
        if velocity_changed(sent.map(f64::from), speed) {
            self.broadcast_projectile_motion(slot, id, speed);
        }
        if first {
            self.broadcast_entity(
                id,
                encode(&play::MoveEntityPos {
                    entity_id: id,
                    delta: play::PositionDelta::Linear([0; 3]),
                    on_ground: self.entities.on_ground(slot),
                }),
            );
        }
    }

    /// The first tracking pass is due even if the body has yet to move.
    /// Data changes can bring a send forward without shifting the next one.
    pub(in crate::game) fn sync_flight(
        &mut self,
        slot: Slot,
        viewers: bool,
        interval: u8,
        dirty: bool,
    ) {
        let track = self.entities.tracking_mut(slot);
        let phase = track.phase;
        track.phase = (phase + 1) % 60;
        let powder = std::mem::take(&mut track.powder);
        let urgent = std::mem::take(&mut track.urgent);
        if !urgent && !dirty && !powder && !phase.is_multiple_of(interval) {
            return;
        }
        if self.entities.removed(slot) {
            return;
        }
        let (id, _, pos) = self.entities.identity(slot);
        let rotation = self.entities.rotation(slot);
        let grounded = self.entities.on_ground(slot);
        let speed = match slot.pool() {
            EYES => self.entities.eye(slot).velocity,
            _ => self.entities.velocity(slot),
        };
        let track = self.entities.tracking_mut(slot);
        let force_pose = track.mode == FlightUpdates::AlwaysMoveAndTurn;
        let angles = rotation.map(play::pack_angle);
        let turned = force_pose || track.angles != angles;
        let moved = force_pose || phase == 0 || moved(track.base, pos);
        track.updates += 1;
        let absolute = track.collided || track.grounded != grounded || track.updates > 400;
        let motion = track.mode != FlightUpdates::PositionOnly
            && velocity_changed(track.velocity.map(f64::from), speed);
        if motion {
            track.velocity = speed.map(|v| v as f32);
        }
        let from = track.base;
        if moved || absolute {
            track.base = pos;
        }
        track.angles = angles;
        if absolute || moved && relative_move(from, pos).is_none() {
            track.grounded = grounded;
            track.updates = 0;
        }
        if !viewers {
            return;
        }
        let [yaw, pitch] = rotation;
        let movement = step_packet_with_refresh(
            force_pose || phase == 0,
            id,
            [from, pos],
            [yaw, pitch, yaw],
            turned,
            grounded,
            absolute,
        );
        if motion {
            self.broadcast_projectile_motion(slot, id, speed);
        }
        if let Some(body) = movement {
            self.broadcast_entity(id, body);
        }
    }
}
