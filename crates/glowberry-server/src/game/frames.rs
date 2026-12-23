use super::{Game, GameMode, ItemStack, bows::hand_slot};
use crate::{
    block::relative,
    entity::{FRAMES, Slot, frame::Frame},
};
use bytes::Bytes;
use glowberry_data::{EntityTypeId, ItemId, property::Direction};
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, Hand, direction_id},
        play::{self, EntityData},
    },
};
use smallvec::{SmallVec, smallvec};

fn metadata(frame: &Frame) -> Bytes {
    encode(&play::SetEntityData {
        entity_id: frame.id,
        values: &[
            (
                play::ENTITY_SHARED_FLAGS,
                EntityData::Byte(if frame.invisible { 32 } else { 0 }),
            ),
            (play::FRAME_DIRECTION, EntityData::Direction(frame.face)),
            (play::FRAME_ITEM, EntityData::ItemStack(&frame.item)),
            (
                play::FRAME_ROTATION,
                EntityData::VarInt(i32::from(frame.turn)),
            ),
        ],
    })
}

pub(super) fn pairing(frame: &Frame) -> SmallVec<[Bytes; 3]> {
    let [yaw, pitch] = frame.rotation();
    smallvec![
        encode(&play::AddEntity {
            entity_id: frame.id,
            uuid: uuid::Uuid::from_u128(frame.uuid),
            kind: i32::from(EntityTypeId::from_name(frame.name()).unwrap().0),
            position: frame.position(),
            yaw,
            pitch,
            head_yaw: yaw,
            data: i32::from(direction_id(frame.face)),
            velocity: [0.; 3],
        }),
        metadata(frame)
    ]
}

impl Game {
    fn frame_sound(&mut self, glow: bool, action: &str, pos: [f64; 3]) {
        let kind = if glow {
            "glow_item_frame"
        } else {
            "item_frame"
        };
        self.entity_sound_from(&format!("minecraft:entity.{kind}.{action}"), pos, 1., 1., 6);
    }

    pub(super) fn place_wall_entity(
        &mut self,
        index: usize,
        support: BlockPos,
        face: Direction,
        hand: Hand,
    ) -> bool {
        let player = &self.players[index];
        let held = player.inventory.slot(hand_slot(player, hand));
        let glow = match held.item().name() {
            crate::entity::painting::NAME => {
                self.place_painting(index, support, face, hand, || {
                    crate::rng::new().next_u64() as i64
                });
                return true;
            }
            "minecraft:item_frame" => false,
            "minecraft:glow_item_frame" => true,
            _ => return false,
        };
        let anchor = relative(support, face);
        if !player.can_place(&self.world, support, held)
            || !(self.world.min_y()..=self.world.max_y()).contains(&anchor.y)
            || !self.world.block(anchor).data().is_replaceable()
        {
            return true;
        }
        let frame = Frame {
            id: self.next_entity_id,
            uuid: crate::host::uuid().as_u128(),
            anchor,
            face,
            glow,
            item: ItemStack::EMPTY,
            turn: 0,
            support_ticks: 0,
            chance: 1.,
            fixed: false,
            invisible: false,
            removed: false,
            saved: Default::default(),
        };
        if self.wall_entity_fits(frame.bounds(), face, None) != Some(true) {
            return true;
        }
        self.next_entity_id += 1;
        let pos = frame.position();
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_PLACE,
            pos,
            false,
            None,
        );
        self.entities.add_frame(frame);
        if !player.inventory.creative() {
            self.players[index].inventory.consume(hand == Hand::Off, 1)
        }
        self.frame_sound(glow, "place", pos);
        true
    }

    pub(super) fn use_frame(&mut self, index: usize, id: i32, hand: Hand) -> bool {
        let Some(slot) = self.entities.by_id(id).filter(|s| s.pool() == FRAMES) else {
            return false;
        };
        let player = &mut self.players[index];
        let frame = self.entities.frame_mut(slot);
        if !player.tracking.contains(&id)
            || frame.fixed
            || frame.removed
            || player.game_mode == GameMode::Spectator
            || !player.reaches(frame.bounds())
        {
            return true;
        }
        let action = if frame.item.is_empty() {
            let stack = player.inventory.slot(hand_slot(player, hand));
            if stack.is_empty() {
                return true;
            }
            frame.item = stack.with_count(1);
            if !player.inventory.creative() {
                player.inventory.consume(hand == Hand::Off, 1)
            }
            "add_item"
        } else {
            frame.turn = (frame.turn + 1) & 7;
            "rotate_item"
        };
        let (glow, pos) = (frame.glow, frame.position());
        let packet = metadata(frame);
        self.broadcast_entity(id, packet);
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::BLOCK_CHANGE,
            pos,
            false,
            None,
        );
        self.frame_sound(glow, action, pos);
        true
    }

    /// Returns whether the hit did anything.
    pub(super) fn hit_wall_entity(&mut self, slot: Slot, creative: bool, break_all: bool) -> bool {
        if slot.pool() == crate::entity::PAINTINGS {
            let breaks = creative || !self.entities.painting(slot).saved.invulnerable();
            if breaks {
                self.break_painting(slot, creative);
            }
            return breaks;
        }
        let frame = self.entities.frame_mut(slot);
        if frame.removed || (!creative && frame.protected()) {
            return false;
        }
        let pos = frame.position();
        let id = frame.id;
        let name = frame.name();
        let glow = frame.glow;
        self.world.maps().remove_frame(frame);
        let item = std::mem::take(&mut frame.item);
        let chance = frame.chance;
        let broken = break_all || item.is_empty();
        if broken {
            frame.removed = true;
        } else {
            let packet = metadata(frame);
            self.broadcast_entity(id, packet);
        }
        self.frame_sound(glow, if broken { "break" } else { "remove_item" }, pos);
        if !creative
            && self
                .world
                .game_rules()
                .get_bool("minecraft:entity_drops", true)
        {
            if broken {
                self.mob_drop(
                    pos,
                    ItemStack::new(ItemId::from_name(name).unwrap(), 1, None),
                );
            }
            if !item.is_empty() && self.rng.next_f32() < chance {
                self.mob_drop(pos, item);
            }
        }
        true
    }

    pub(super) fn tick_frame(&mut self, slot: Slot) {
        let frame = self.entities.frame_mut(slot);
        if frame.removed {
            return;
        }
        if !frame.fixed && super::paintings::support_due(&mut frame.support_ticks) {
            let (bounds, face) = (frame.bounds(), frame.face);
            if self.wall_entity_fits(bounds, face, Some(slot)) == Some(false) {
                self.hit_wall_entity(slot, false, true);
                return;
            }
        }
        let frame = self.entities.frame(slot);
        let viewers = self
            .players
            .iter()
            .filter(|p| p.tracking.contains(&frame.id))
            .map(|p| p.entity_id);
        self.world.maps().display(frame, viewers);
    }
}
