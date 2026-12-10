//! Survival status and combat packets: health, experience, damage and death.

use bytes::{BufMut, BytesMut};
use glowberry_data::packets::play::clientbound;

use crate::{Clientbound, Text, WriteExt};

/// `set_health`: updates the player's health, hunger and saturation.
#[derive(Clone, Copy, Debug)]
pub struct SetHealth {
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
}

impl Clientbound for SetHealth {
    const ID: i32 = clientbound::SET_HEALTH;

    fn write(&self, out: &mut BytesMut) {
        out.put_f32(self.health);
        out.put_varint(self.food);
        out.put_f32(self.saturation);
    }
}

/// `set_experience`: updates the player's experience bar, level and total points.
#[derive(Clone, Copy, Debug)]
pub struct SetExperience {
    /// Progress toward the next level, in `0.0..=1.0`.
    pub progress: f32,
    pub level: i32,
    pub total_experience: i32,
}

impl Clientbound for SetExperience {
    const ID: i32 = clientbound::SET_EXPERIENCE;

    fn write(&self, out: &mut BytesMut) {
        out.put_f32(self.progress);
        out.put_varint(self.level);
        out.put_varint(self.total_experience);
    }
}

/// `damage_event`: plays damage effects and sound for an entity taking damage.
#[derive(Clone, Copy, Debug)]
pub struct DamageEvent {
    pub entity_id: i32,
    /// Network id in the `minecraft:damage_type` synced registry.
    pub source_type: i32,
    /// Entity responsible for the damage (for example the shooter), if any.
    pub source_cause_id: Option<i32>,
    /// Direct entity dealing the damage (for example the arrow), if any.
    pub source_direct_id: Option<i32>,
    /// World coordinates of the damage source, if any.
    pub source_position: Option<[f64; 3]>,
}

impl Clientbound for DamageEvent {
    const ID: i32 = clientbound::DAMAGE_EVENT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_varint(self.source_type);
        // Optional entity ids are encoded as 0 for none or id + 1.
        out.put_varint(self.source_cause_id.map_or(0, |id| id + 1));
        out.put_varint(self.source_direct_id.map_or(0, |id| id + 1));
        out.put_bool(self.source_position.is_some());
        if let Some(pos) = self.source_position {
            pos.iter().for_each(|&v| out.put_f64(v));
        }
    }
}

/// `hurt_animation`: tilts the camera or plays the hurt bob on an entity.
#[derive(Clone, Copy, Debug)]
pub struct HurtAnimation {
    pub entity_id: i32,
    pub yaw: f32,
}

impl Clientbound for HurtAnimation {
    const ID: i32 = clientbound::HURT_ANIMATION;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_f32(self.yaw);
    }
}

/// `player_combat_kill`: tells the client that the player died and opens the death screen.
pub struct PlayerCombatKill<'a> {
    pub player_id: i32,
    pub message: &'a Text,
}

impl Clientbound for PlayerCombatKill<'_> {
    const ID: i32 = clientbound::PLAYER_COMBAT_KILL;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.player_id);
        self.message.to_nbt().write_network(out);
    }
}
