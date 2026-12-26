//! Primed TNT on the game thread: lighting it, its fuse and its blast.

use bytes::Bytes;
use glowberry_data::EntityTypeId;
use glowberry_protocol::{
    encode,
    packets::{
        block::BlockPos,
        play::{self, EntityData},
    },
};
use uuid::Uuid;

use super::{
    Game,
    explosion::{Explosion, Interaction, Source},
    items::MIN_MOVE_SQ,
    mobs::distance_squared,
    riding::PositionUpdate,
};
use crate::{
    entity::{
        Slot,
        tnt::{self, PrimedTnt},
    },
    world::chunk::ChunkPos,
};

impl Game {
    /// A chain reaction gives the next block a short fuse.
    pub(super) fn chain_tnt(&mut self, pos: BlockPos, cause_id: Option<i32>) {
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:tnt_explodes", true)
        {
            return;
        }
        let full = u32::from(tnt::FUSE.unsigned_abs());
        let fuse = (self.rng.below(full / 4) + full / 8) as i16;
        let angle = self.rng.next_f64() * std::f64::consts::TAU;
        self.prime_tnt(pos, fuse, angle, cause_id);
    }

    pub(super) fn prime_tnt(
        &mut self,
        pos: BlockPos,
        fuse: i16,
        angle: f64,
        cause_id: Option<i32>,
    ) {
        let position = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        ];
        let mut entity = PrimedTnt::new(crate::host::uuid().as_u128(), position, fuse);
        // A small hop in a random direction.
        entity.velocity = [-angle.sin() * 0.02, f64::from(0.2_f32), -angle.cos() * 0.02];
        entity.cause_id = cause_id.and_then(std::num::NonZeroI32::new);
        entity.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_tnt(entity);
    }

    pub(super) fn tick_tnt(&mut self, slot: Slot) {
        let entity = self.entities.tnt(slot);
        let before = entity.pos;
        if entity.removed
            || !self
                .world
                .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            return;
        }
        let spent = self.entities.tnt_mut(slot).advance(&self.world);
        self.entities.refile(slot, before);
        if !spent {
            return;
        }
        let entity = self.entities.tnt_mut(slot);
        entity.removed = true;
        let [x, y, z] = entity.pos;
        let height = f64::from(0.98_f32);
        let blast = Explosion {
            centre: [x, y + height * 0.0625, z],
            power: tnt::POWER,
            fire: false,
            interaction: Interaction::Tnt,
            source: Some(Source {
                entity_id: entity.id,
                cause_id: entity.cause_id.map(std::num::NonZeroI32::get),
                silent: false,
            }),
        };
        // Release riders in place before the blast. A later turn in this
        // pass must move them with the impulse, not put them back on top.
        let id = entity.id;
        let riders: smallvec::SmallVec<[_; 2]> = self.entities.links.riders(id).collect();
        for rider in riders {
            self.unseat(rider);
            if let Some(player) = self.players.iter_mut().find(|p| p.entity_id == rider) {
                player.send_teleport(player.position, [0.; 2], super::riding::KEEP_ALL);
            }
        }
        self.explode(blast);
    }

    /// Viewers hear where it is every tick, and all of it once it lands.
    /// Their clients only count the fuse down.
    pub(super) fn sync_tnt(&mut self, slot: Slot, has_viewers: bool) {
        let entity = self.entities.tnt_mut(slot);
        if entity.removed {
            return;
        }
        if !has_viewers {
            // Whoever turns up next is told where it is by then.
            entity.sync.base = entity.pos;
            entity.sync.velocity = entity.velocity;
            return;
        }
        let update = if entity.on_ground {
            PositionUpdate::Absolute
        } else if distance_squared(entity.pos, entity.sync.base) >= MIN_MOVE_SQ {
            PositionUpdate::Relative
        } else {
            PositionUpdate::Skip
        };
        let id = entity.id;
        let packets = entity.sync.movement(
            id,
            entity.pos,
            entity.velocity,
            entity.rotation,
            entity.on_ground,
            update,
        );
        for packet in packets {
            self.broadcast_entity(id, packet);
        }
    }
}

pub(super) fn pairing(entity: &PrimedTnt) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: entity.id,
        uuid: Uuid::from_u128(entity.uuid),
        kind: i32::from(EntityTypeId::from_name(tnt::NAME).unwrap().0),
        position: entity.sync.base,
        yaw: entity.rotation[0],
        pitch: entity.rotation[1],
        head_yaw: 0.0,
        velocity: entity.velocity,
        data: 0,
    });
    let metadata = encode(&play::SetEntityData {
        entity_id: entity.id,
        values: &[(play::TNT_FUSE, EntityData::VarInt(i32::from(entity.fuse)))],
    });
    [add, metadata]
}
