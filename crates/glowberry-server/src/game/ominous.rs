//! Ominous item spawners: a warning sound, then the item drops, or flies
//! down if a dispenser would shoot it.

use bytes::Bytes;
use glowberry_data::{EntityTypeId, property::Direction};
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, LevelEvent},
        play::{self, EntityData, SoundSource},
    },
};
use uuid::Uuid;

use super::{Game, Player};
use crate::{
    block::{
        Effect,
        dispenser::{self, Launch},
    },
    entity::{
        Slot,
        arrow::Pickup,
        ominous::{self, OminousItem},
        projectile,
    },
    world::chunk::ChunkPos,
};

const WARNING: i64 = 36;
const RELEASED: i32 = 3021;
const RANGE: f64 = 128.;
const TRIDENT: Launch = Launch {
    offset: [0.; 3],
    scale: 0.,
    power: 1.1,
    uncertainty: 6.,
};

impl Game {
    pub(super) fn spawn_ominous_item(&mut self, mut entity: OminousItem) {
        entity.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_ominous_item(entity);
    }

    pub(super) fn tick_ominous_item(&mut self, slot: Slot) {
        let entity = self.entities.ominous_item(slot);
        let pos = entity.pos;
        if !self
            .world
            .has_entity_chunk(ChunkPos::containing(pos[0], pos[2]))
        {
            return;
        }
        let entity = self.entities.ominous_item_mut(slot);
        entity.age += 1;
        let (age, delay) = (entity.age, entity.delay);
        if age == delay - WARNING {
            self.entity_sound_from(
                "minecraft:block.trial_spawner.about_to_spawn_item",
                pos,
                1.,
                1.,
                SoundSource::Neutral as i32,
            );
        }
        if age < delay {
            return;
        }
        let entity = self.entities.ominous_item_mut(slot);
        entity.removed = true;
        let (owner, stack) = ((entity.id, entity.uuid), entity.stack.clone());
        if stack.is_empty() {
            return;
        }
        // A dispenser drops a trident, but this throws it.
        let launch = dispenser::launch(&stack)
            .or_else(|| (stack.item().name() == projectile::TRIDENT.name).then_some(TRIDENT));
        if let Some(launch) = launch {
            let down = Direction::Down;
            self.shoot_ammunition(owner, pos, down, launch, Pickup::Disallowed, &stack);
        } else {
            let velocity = [
                (self.rng.next_f64() - 0.5) * 0.2,
                0.2,
                (self.rng.next_f64() - 0.5) * 0.2,
            ];
            self.spawn_item(pos, velocity, stack, 0, None);
        }
        let [x, y, z] = pos.map(|axis| axis.floor() as i32);
        self.apply_effects([Effect::Event {
            except: None,
            event: LevelEvent {
                event: RELEASED,
                pos: BlockPos::new(x, y, z),
                data: 1,
                global: false,
            },
        }]);
    }
}

pub(super) fn visible(entity: &OminousItem, player: &Player, range: f64) -> bool {
    let [x, _, z] = entity.pos;
    let [px, _, pz] = player.position;
    let range = range.min(RANGE);
    !entity.removed && (x - px).abs() <= range && (z - pz).abs() <= range
}

pub(super) fn pairing(entity: &OminousItem) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: entity.id,
        uuid: Uuid::from_u128(entity.uuid),
        kind: i32::from(EntityTypeId::from_name(ominous::NAME).unwrap().0),
        position: entity.pos,
        yaw: 0.,
        pitch: 0.,
        head_yaw: 0.,
        data: 0,
        velocity: [0.; 3],
    });
    let item = encode(&play::SetEntityData {
        entity_id: entity.id,
        values: &[(
            play::OMINOUS_SPAWNER_ITEM,
            EntityData::ItemStack(&entity.stack),
        )],
    });
    [add, item]
}

#[cfg(test)]
mod tests;
