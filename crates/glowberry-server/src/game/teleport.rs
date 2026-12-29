//! Moving entities on command, to anywhere in any dimension.
use super::{Dimension, Game, commands::wrap_degrees, encode, play};
use crate::entity::{
    BOATS, CARTS, FANGS, FRAMES, OMINOUS_ITEMS, PEARLS, PROPS, STANDS, Slot, riding::Vehicle,
};
use smallvec::SmallVec;

impl Game {
    /// Puts an entity down at `target`, at rest and with its riders still
    /// aboard. It gets off anything it was riding itself. The game is left
    /// in the entity's dimension, `to` unless it couldn't leave its own.
    ///
    /// The place needn't be loaded. The entity then waits in the pool until
    /// the next unload pass saves it there.
    pub(super) fn move_entity(&mut self, id: i32, to: Dimension, target: [f64; 3]) -> Option<Slot> {
        let from = self
            .entity_sets()
            .find_map(|(dimension, _, pool)| pool.by_id(id).map(|_| dimension))?;
        self.enter(from);
        self.unseat(id);
        // A portal it touched has lost it.
        self.crossings.retain(|trip| trip.id != id);
        let slot = self.entities.by_id(id)?;
        if slot.pool() == FRAMES {
            self.world.maps().remove_frame(self.entities.frame(slot));
        }
        let pearl = slot.pool() == PEARLS;
        self.views_changed |= pearl;
        if from != to {
            if slot.is_mob() {
                self.wake_villager(slot, self.world.game_time());
            }
            self.transfer_tree(id, from, to, target, None);
            self.enter(to);
            self.views_changed |= pearl;
            if self.entities.by_id(id).is_none() {
                self.enter(from);
                return None;
            }
        }
        let slot = self.entities.by_id(id)?;
        self.entities.put(slot, target);
        Some(slot)
    }

    /// Shows an entity where it has been put, facing `rotation` if it was
    /// given one, with its riders on it. They turn by as much as it does.
    pub(super) fn settle_entity(&mut self, slot: Slot, rotation: Option<[f32; 2]>) {
        let turned = rotation.map(|rotation| {
            let before = self.entities.rotation(slot);
            self.entities.turn(slot, rotation);
            [rotation[0] - before[0], rotation[1] - before[1]]
        });
        self.show_put(slot);
        self.seat_riders(self.entities.identity(slot).0, turned);
    }

    /// Turns an entity that has just been put somewhere. Its riders go on
    /// looking the way they were.
    pub(super) fn face_entity(&mut self, slot: Slot, rotation: [f32; 2]) {
        self.entities.turn(slot, rotation);
        if slot.pool() != crate::entity::CLOUDS {
            self.show_put(slot);
        }
    }

    pub(super) fn sync_stationary(&mut self, slot: Slot, has_viewers: bool) {
        let before = if slot.pool() == FANGS {
            self.entities.fangs_mut(slot).sync.update(2)
        } else {
            self.entities.ominous_item_mut(slot).sync.update(3)
        };
        if has_viewers && let Some(from) = before {
            let (id, _, pos) = self.entities.identity(slot);
            let [yaw, pitch] = self.entities.rotation(slot);
            let landed = self.entities.on_ground(slot);
            if let Some(body) = super::items::step_packet(
                id,
                [from.pos, pos],
                [yaw, pitch, 0.],
                from.yaw != yaw || from.pitch != pitch,
                landed,
                from.on_ground != landed,
            ) {
                self.broadcast_entity(id, body);
            }
        }
    }

    /// Interpolated entities show the move on their next tracking update.
    /// The others need an immediate teleport.
    pub(super) fn show_put(&mut self, slot: Slot) {
        if !slot.is_mob()
            && !matches!(slot.pool(), BOATS | CARTS | STANDS | FANGS | OMINOUS_ITEMS)
            && (slot.pool() != PROPS || self.entities.prop(slot).is_knot())
        {
            let id = self.entities.identity(slot).0;
            let packet = self.put_packet(slot);
            self.broadcast_entity(id, packet);
            // Its next step counts from what viewers were just told.
            if self.entities.is_guided(slot) {
                self.entities.fireball_mut(slot).mark_sent();
            }
        }
    }

    fn put_packet(&mut self, slot: Slot) -> bytes::Bytes {
        let (entity_id, _, position) = self.entities.identity(slot);
        let [yaw, pitch] = self.entities.rotation(slot);
        encode(&play::TeleportEntity {
            entity_id,
            position,
            velocity: self.entities.velocity(slot),
            yaw,
            pitch,
            relative_flags: 0,
            on_ground: self.entities.on_ground(slot),
        })
    }

    /// Seats everyone aboard once their mount has been put somewhere. A
    /// player's client moves its own mount, so it has to be told of both.
    pub(super) fn seat_riders(&mut self, id: i32, turned: Option<[f32; 2]>) {
        let Some(slot) = self.entities.by_id(id) else {
            return;
        };
        let Some(vehicle) = Vehicle::of(slot) else {
            return;
        };
        let riders: SmallVec<[_; 2]> = self.entities.links.riders(id).collect();
        for rider in riders {
            if let Some(child) = self.entities.by_id(rider) {
                if let Some(by) = turned {
                    let rotation = turn(self.entities.rotation(child), by);
                    self.entities.turn(child, rotation);
                }
                self.entities.position_rider(vehicle, child, false);
                self.seat_riders(rider, turned);
            } else if let Some(index) = self.players.iter().position(|p| p.entity_id == rider) {
                self.position_player(index, vehicle);
                if self.players[index].controls.vehicle != id {
                    continue;
                }
                let mount = self.put_packet(slot);
                let player = &mut self.players[index];
                let (angles, flags) = match turned {
                    Some(by) => {
                        [player.yaw, player.pitch] = turn([player.yaw, player.pitch], by);
                        ([player.yaw, player.pitch], 0)
                    }
                    None => ([0.; 2], play::PlayerPosition::KEEP_ROTATION),
                };
                player.send_teleport(player.position, angles, flags);
                player.last_tick_position = player.position;
                player.known_movement = [0.; 3];
                if player.tracking.contains(&id) {
                    player.send_bytes(mount);
                }
            }
        }
    }
}

fn turn([yaw, pitch]: [f32; 2], by: [f32; 2]) -> [f32; 2] {
    [wrap_degrees(yaw + by[0]), (pitch + by[1]).clamp(-90., 90.)]
}
