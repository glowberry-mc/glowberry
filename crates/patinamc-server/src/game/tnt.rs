//! Primed TNT on the game thread: lighting it, its fuse and its blast.

use bytes::Bytes;
use patinamc_data::EntityTypeId;
use patinamc_protocol::{
    encode,
    packets::{
        block::BlockPos,
        play::{self, EntityData},
    },
};
use uuid::Uuid;

use super::{
    Game, Player,
    explosion::{Explosion, Interaction, Source},
    items::position_sync,
};
use crate::{
    entity::{
        Slot,
        tnt::{self, PrimedTnt},
    },
    world::chunk::ChunkPos,
};

impl Game {
    /// Turns the TNT block that stood at `pos` into primed TNT. One set off
    /// by another blast gets a short, random fuse.
    pub(super) fn prime_tnt(&mut self, pos: BlockPos, by_blast: bool) {
        if !self
            .world
            .game_rules()
            .get_bool("minecraft:tnt_explodes", true)
        {
            return;
        }
        let fuse = if by_blast {
            let fuse = u32::from(tnt::FUSE.unsigned_abs());
            (self.rng.below(fuse / 4) + fuse / 8) as i16
        } else {
            tnt::FUSE
        };
        let position = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        ];
        let mut entity = PrimedTnt::new(Uuid::new_v4().as_u128(), position, fuse);
        // A small hop in a random direction.
        let angle = self.rng.next_f64() * std::f64::consts::TAU;
        entity.velocity = [
            -angle.sin() * 0.02,
            f64::from(0.2_f32),
            -angle.cos() * 0.02,
        ];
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
                cause_id: None,
                silent: false,
            }),
        };
        self.explode(blast);
    }

    pub(super) fn sync_tnt(&self, slot: Slot, has_viewers: bool) {
        let entity = self.entities.tnt(slot);
        // Clients run the same fall and count the fuse down themselves.
        if has_viewers && !entity.removed && entity.fuse % 10 == 0 {
            self.broadcast_entity(
                entity.id,
                position_sync(entity.id, entity.pos, [0.0; 2], entity.on_ground),
            );
            self.broadcast_entity(
                entity.id,
                encode(&play::SetEntityMotion {
                    entity_id: entity.id,
                    velocity: entity.velocity,
                }),
            );
        }
    }
}

pub(super) fn visible(entity: &PrimedTnt, player: &Player, range: f64) -> bool {
    let [x, _, z] = entity.pos;
    let [px, _, pz] = player.position;
    !entity.removed && (x - px).abs() <= range.min(160.0) && (z - pz).abs() <= range.min(160.0)
}

pub(super) fn pairing(entity: &PrimedTnt) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: entity.id,
        uuid: Uuid::from_u128(entity.uuid),
        kind: i32::from(EntityTypeId::from_name(tnt::NAME).unwrap().0),
        position: entity.pos,
        yaw: 0.0,
        pitch: 0.0,
        head_yaw: 0.0,
        velocity: entity.velocity,
        data: 0,
    });
    let metadata = encode(&play::SetEntityData {
        entity_id: entity.id,
        values: &[(
            play::TNT_FUSE,
            EntityData::VarInt(i32::from(entity.fuse)),
        )],
    });
    [add, metadata]
}
