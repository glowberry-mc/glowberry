use bytes::Bytes;
use glowberry_data::{EntityTypeId, block};
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, Hand, LevelEvent, UseItem},
        play::{self, EntityData, GameMode},
    },
};
use uuid::Uuid;

use super::{Game, Player, items::position_sync, ray::Ray};
use crate::{
    block::Effect,
    entity::{
        Slot,
        eye::{self, Eye},
    },
    world::chunk::ChunkPos,
};

const RANGE: f64 = 64.0;
const SYNC_INTERVAL: u8 = 4;

impl Game {
    pub(super) fn use_ender_eye(&mut self, index: usize, packet: UseItem, slot: usize) {
        self.acknowledge(index, packet.sequence);
        let player = &mut self.players[index];
        if player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || player.awaiting_teleport.is_some()
            || !packet.yaw.is_finite()
            || !packet.pitch.is_finite()
        {
            return;
        }
        player.yaw = packet.yaw % 360.0;
        player.pitch = packet.pitch.clamp(-90.0, 90.0);
        if Ray::from_actor(&player.actor())
            .target(&self.world, false)
            .is_some_and(|(at, _)| self.world.block(at).block() == block::END_PORTAL_FRAME.block())
        {
            return;
        }

        let [x, y, z] = player.position.map(|axis| axis.floor() as i32);
        let Some(target) = self.world.nearest_stronghold(BlockPos::new(x, y, z)) else {
            return;
        };
        let mut pos = player.position;
        let body = player.hitbox();
        pos[1] = (body.min[1] + body.max[1]) / 2.0;
        let mut eye = Eye {
            id: self.next_entity_id,
            uuid: crate::host::uuid().as_u128(),
            pos,
            velocity: [0.0; 3],
            rotation: [0.0; 2],
            target: None,
            stack: player.inventory.slot(slot).with_count(1),
            ticks: 0,
            drops: self.rng.below(5) != 0,
            saved: Default::default(),
        };
        eye.aim([target.x, target.y, target.z].map(f64::from));
        self.next_entity_id += 1;
        self.entities.add_eye(eye);
        let pos = player.position;
        player.statistics.used(player.inventory.slot(slot).item());
        player.inventory.consume(packet.hand == Hand::Off, 1);
        let pitch = 0.33 + 0.17 * self.rng.next_f32();
        self.entity_sound("minecraft:entity.ender_eye.launch", pos, 1.0, pitch);
        self.trigger(
            index,
            "minecraft:used_ender_eye",
            super::advancements::Event {
                position: Some([target.x, target.y, target.z].map(f64::from)),
                ..Default::default()
            },
        );
    }

    pub(super) fn tick_eye(&mut self, slot: Slot) {
        let eye = self.entities.eye(slot);
        let before = eye.pos;
        if !self
            .world
            .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            return;
        }
        self.entities.eye_mut(slot).tick(&self.world);
        self.entities.refile(slot, before);
        let eye = self.entities.eye(slot);
        if !eye.expired() {
            return;
        }
        let pos = eye.pos;
        let drop = eye.drops.then(|| eye.stack.clone());
        self.entity_sound("minecraft:entity.ender_eye.death", pos, 1.0, 1.0);
        if let Some(stack) = drop {
            let velocity = [
                (self.rng.next_f64() - 0.5) * 0.2,
                0.2,
                (self.rng.next_f64() - 0.5) * 0.2,
            ];
            self.spawn_item(pos, velocity, stack, 0, None);
        } else {
            let [x, y, z] = pos.map(|axis| axis.floor() as i32);
            self.apply_effects([Effect::Event {
                except: None,
                event: LevelEvent {
                    event: LevelEvent::ENDER_EYE_SHATTER,
                    pos: BlockPos::new(x, y, z),
                    data: 0,
                    global: false,
                },
            }]);
        }
    }

    pub(super) fn sync_eye(&self, slot: Slot, viewers: bool) {
        let eye = self.entities.eye(slot);
        if viewers && !eye.expired() && eye.ticks.is_multiple_of(SYNC_INTERVAL) {
            self.broadcast_entity(eye.id, position_sync(eye.id, eye.pos, eye.rotation, false));
            self.broadcast_entity(
                eye.id,
                encode(&play::SetEntityMotion {
                    entity_id: eye.id,
                    velocity: eye.velocity,
                }),
            );
        }
    }
}

pub(super) fn visible(eye: &Eye, player: &Player, range: f64) -> bool {
    let [x, _, z] = eye.pos;
    let [px, _, pz] = player.position;
    !eye.expired() && (x - px).abs() <= range.min(RANGE) && (z - pz).abs() <= range.min(RANGE)
}

pub(super) fn pairing(eye: &Eye) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: eye.id,
        uuid: Uuid::from_u128(eye.uuid),
        kind: i32::from(EntityTypeId::from_name(eye::NAME).unwrap().0),
        position: eye.pos,
        yaw: eye.rotation[0],
        pitch: eye.rotation[1],
        head_yaw: 0.0,
        data: 0,
        velocity: eye.velocity,
    });
    let item = encode(&play::SetEntityData {
        entity_id: eye.id,
        values: &[(play::EYE_OF_ENDER_ITEM, EntityData::ItemStack(&eye.stack))],
    });
    [add, item]
}
