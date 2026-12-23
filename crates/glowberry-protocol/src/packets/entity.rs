//! Entity movement, motion, pickup, animation and pose packets.

use bytes::{BufMut, BytesMut};
use glowberry_data::packets::play::clientbound;

use crate::{
    Clientbound, WriteExt,
    packets::{block::Hand, play::pack_angle},
};

/// Encodes a position delta in vanilla's 1/4096-block fixed-point units,
/// returning `None` if any axis overflows `i16` (roughly 8 blocks).
pub fn encode_position_delta(delta: [f64; 3]) -> Option<[i16; 3]> {
    let mut out = [0i16; 3];
    for (slot, value) in out.iter_mut().zip(delta) {
        let scaled = (value * 4096.0).floor() as i64;
        *slot = i16::try_from(scaled).ok()?;
    }
    Some(out)
}

#[derive(Clone, Copy, Debug)]
pub struct PositionStep<T> {
    pub position: T,
    pub ticks: i32,
}

#[derive(Clone, Copy, Debug)]
pub enum PositionPath<'a> {
    Linear([f64; 3]),
    Stepped {
        first: PositionStep<[f64; 3]>,
        rest: &'a [PositionStep<[f64; 3]>],
        start_immediately: bool,
    },
}

impl PositionPath<'_> {
    pub(super) fn write(self, out: &mut BytesMut) {
        match self {
            Self::Linear(position) => {
                out.put_varint(0);
                for axis in position {
                    out.put_f64(axis);
                }
            }
            Self::Stepped {
                first,
                rest,
                start_immediately,
            } => {
                out.put_varint(1);
                out.put_varint(rest.len() as i32 + 1);
                for step in std::iter::once(&first).chain(rest) {
                    for axis in step.position {
                        out.put_f64(axis);
                    }
                    out.put_varint(step.ticks);
                }
                out.put_bool(start_immediately);
            }
        }
    }
}

/// Relative movement uses 1/4096-block fixed-point deltas.
#[derive(Clone, Copy, Debug)]
pub enum PositionDelta<'a> {
    Linear([i16; 3]),
    Stepped {
        first: PositionStep<[i16; 3]>,
        rest: &'a [PositionStep<[i16; 3]>],
        start_immediately: bool,
    },
}

impl PositionDelta<'_> {
    fn write(self, out: &mut BytesMut, on_ground: bool) {
        let ground = i32::from(on_ground);
        match self {
            Self::Linear(delta) => {
                out.put_varint(ground);
                for axis in delta {
                    out.put_i16(axis);
                }
            }
            Self::Stepped {
                first,
                rest,
                start_immediately,
            } => {
                out.put_varint((rest.len() as i32 + 1) << 1 | ground);
                out.put_bool(start_immediately);
                for step in std::iter::once(&first).chain(rest) {
                    out.put_varint(step.ticks);
                    for axis in step.position {
                        out.put_i16(axis);
                    }
                }
            }
        }
    }
}

/// `move_entity_pos`: relative position update (up to ~8 blocks per axis).
#[derive(Clone, Copy, Debug)]
pub struct MoveEntityPos<'a> {
    pub entity_id: i32,
    pub delta: PositionDelta<'a>,
    pub on_ground: bool,
}

impl Clientbound for MoveEntityPos<'_> {
    const ID: i32 = clientbound::MOVE_ENTITY_POS;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        self.delta.write(out, self.on_ground);
    }
}

/// `move_entity_pos_rot`: relative position update together with rotation.
#[derive(Clone, Copy, Debug)]
pub struct MoveEntityPosRot<'a> {
    pub entity_id: i32,
    pub delta: PositionDelta<'a>,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
}

impl Clientbound for MoveEntityPosRot<'_> {
    const ID: i32 = clientbound::MOVE_ENTITY_POS_ROT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        self.delta.write(out, self.on_ground);
        out.put_u8(pack_angle(self.yaw));
        out.put_u8(pack_angle(self.pitch));
    }
}

/// `move_entity_rot`: rotation-only update for an entity.
#[derive(Clone, Copy, Debug)]
pub struct MoveEntityRot {
    pub entity_id: i32,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
}

impl Clientbound for MoveEntityRot {
    const ID: i32 = clientbound::MOVE_ENTITY_ROT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_bool(self.on_ground);
        out.put_u8(pack_angle(self.yaw));
        out.put_u8(pack_angle(self.pitch));
    }
}

/// `teleport_entity`: teleports an entity with position, velocity, rotation and relative flags.
#[derive(Clone, Copy, Debug)]
pub struct TeleportEntity {
    pub entity_id: i32,
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    /// Bits mark values as relative to the current state (`x=1, y=2, z=4, yaw=8, pitch=16, ...`).
    pub relative_flags: i32,
    pub on_ground: bool,
}

impl Clientbound for TeleportEntity {
    const ID: i32 = clientbound::TELEPORT_ENTITY;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        self.position.iter().for_each(|&v| out.put_f64(v));
        self.velocity.iter().for_each(|&v| out.put_f64(v));
        out.put_f32(self.yaw);
        out.put_f32(self.pitch);
        out.put_i32(self.relative_flags);
        out.put_bool(self.on_ground);
    }
}

/// `set_entity_motion`: sets an entity's velocity in blocks per tick.
#[derive(Clone, Copy, Debug)]
pub struct SetEntityMotion {
    pub entity_id: i32,
    pub velocity: [f64; 3],
}

impl Clientbound for SetEntityMotion {
    const ID: i32 = clientbound::SET_ENTITY_MOTION;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_packed_velocity(self.velocity);
    }
}

/// One weighted segment of a minecart's path in the movement experiment.
#[derive(Clone, Copy, Debug)]
pub struct CartStep {
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub weight: f32,
}

pub struct MoveMinecart<'a> {
    pub entity_id: i32,
    pub steps: &'a [CartStep],
}

impl Clientbound for MoveMinecart<'_> {
    const ID: i32 = clientbound::MOVE_MINECART_ALONG_TRACK;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_varint(self.steps.len() as i32);
        for step in self.steps {
            for axis in step.position.into_iter().chain(step.velocity) {
                out.put_f64(axis);
            }
            for angle in step.rotation {
                out.put_u8(pack_angle(angle));
            }
            out.put_f32(step.weight);
        }
    }
}

/// Adds an impulse to an entity's existing velocity.
pub struct AddEntityMotion {
    pub entity_id: i32,
    pub impulse: [f64; 3],
}

impl Clientbound for AddEntityMotion {
    const ID: i32 = clientbound::ADD_ENTITY_MOTION;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_packed_velocity(self.impulse);
    }
}

/// `take_item_entity`: animates a dropped item flying into the collecting entity.
#[derive(Clone, Copy, Debug)]
pub struct TakeItemEntity {
    pub item_entity_id: i32,
    pub collector_entity_id: i32,
    pub amount: i32,
}

impl Clientbound for TakeItemEntity {
    const ID: i32 = clientbound::TAKE_ITEM_ENTITY;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.item_entity_id);
        out.put_varint(self.collector_entity_id);
        out.put_varint(self.amount);
    }
}

/// Animation actions for [`Animate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EntityAnimation {
    WakeUp = 0,
    CriticalHit = 1,
    MagicCriticalHit = 2,
}

/// `animate`: triggers a one-shot animation or hit particle on an entity.
#[derive(Clone, Copy, Debug)]
pub struct Animate {
    pub entity_id: i32,
    pub action: EntityAnimation,
}

impl Clientbound for Animate {
    const ID: i32 = clientbound::ANIMATE;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_u8(self.action as u8);
    }
}

/// `swing_animation`.
pub struct HandSwing {
    pub entity_id: i32,
    pub hand: Hand,
    pub animation: i32,
    pub duration: i32,
}

impl HandSwing {
    pub const WHACK: i32 = 1;
    pub const STAB: i32 = 2;

    /// The normal six tick swing.
    pub fn whack(entity_id: i32, hand: Hand) -> Self {
        Self {
            entity_id,
            hand,
            animation: Self::WHACK,
            duration: 6,
        }
    }
}

impl Clientbound for HandSwing {
    const ID: i32 = clientbound::SWING_ANIMATION;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_varint(i32::from(self.hand == Hand::Off));
        out.put_varint(self.animation);
        out.put_varint(self.duration);
    }
}

/// Entity pose values for synced entity data (slot 6, serializer 20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum EntityPose {
    Standing = 0,
    FallFlying = 1,
    Sleeping = 2,
    Swimming = 3,
    SpinAttack = 4,
    Crouching = 5,
    LongJumping = 6,
    Dying = 7,
    Croaking = 8,
    UsingTongue = 9,
    Sitting = 10,
    Roaring = 11,
    Sniffing = 12,
    Emerging = 13,
    Digging = 14,
    Sliding = 15,
    Shooting = 16,
    Inhaling = 17,
}

/// Equipment slots use their wire ordinal, with bit seven marking another stack.
/// Only others are sent it, so the stacks go out in their public form.
pub struct SetEquipment<'a> {
    pub entity_id: i32,
    pub slots: &'a [(u8, crate::item::ItemStack)],
}

impl Clientbound for SetEquipment<'_> {
    const ID: i32 = clientbound::SET_EQUIPMENT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        for (index, (slot, stack)) in self.slots.iter().enumerate() {
            out.put_u8(*slot | if index + 1 < self.slots.len() { 128 } else { 0 });
            stack
                .public()
                .encode_optional(out, crate::item::StackCodec::Trusted);
        }
    }
}

/// Active effect details for the client. Hidden effects are kept by the server.
#[derive(Clone, Copy, Debug)]
pub struct UpdateMobEffect {
    pub entity_id: i32,
    pub effect_id: i32,
    pub amplifier: u8,
    pub duration: i32,
    pub flags: u8,
}

impl Clientbound for UpdateMobEffect {
    const ID: i32 = clientbound::UPDATE_MOB_EFFECT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_varint(self.effect_id);
        out.put_varint(i32::from(self.amplifier));
        out.put_varint(self.duration);
        out.put_u8(self.flags);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RemoveMobEffect {
    pub entity_id: i32,
    pub effect_id: i32,
}

impl Clientbound for RemoveMobEffect {
    const ID: i32 = clientbound::REMOVE_MOB_EFFECT;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_varint(self.effect_id);
    }
}

pub struct UpdateAttributes<'a> {
    pub entity_id: i32,
    pub attributes: &'a [(i32, f64, &'a [AttributeModifier<'a>])],
}

#[derive(Clone, Copy)]
pub struct AttributeModifier<'a> {
    pub id: &'a str,
    pub amount: f64,
    pub operation: i32,
}

impl Clientbound for UpdateAttributes<'_> {
    const ID: i32 = clientbound::UPDATE_ATTRIBUTES;

    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.entity_id);
        out.put_varint(self.attributes.len() as i32);
        for &(id, base, modifiers) in self.attributes {
            out.put_varint(id);
            out.put_f64(base);
            out.put_varint(modifiers.len() as i32);
            for modifier in modifiers {
                out.put_string(modifier.id);
                out.put_f64(modifier.amount);
                out.put_varint(modifier.operation);
            }
        }
    }
}
