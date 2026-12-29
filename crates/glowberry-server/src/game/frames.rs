use super::{
    Game, GameMode,
    advancements::Event,
    bows::hand_slot,
    fixtures::{Blow, Force, item_data},
};
use crate::{
    block::{ItemAction, redstone, relative},
    entity::{
        FRAMES, Slot,
        frame::Frame,
        saved::{self, StoredEntity},
    },
};
use bytes::Bytes;
use glowberry_data::{EntityTypeId, game_event, property::Direction};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, Hand, direction_id},
        play::{self, EntityData},
    },
};
use smallvec::{SmallVec, smallvec};

pub(super) fn metadata(frame: &Frame) -> Bytes {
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
    let [yaw, pitch] = frame.rotation;
    let BlockPos { x, y, z } = frame.anchor;
    smallvec![
        encode(&play::AddEntity {
            entity_id: frame.id,
            uuid: uuid::Uuid::from_u128(frame.uuid),
            kind: i32::from(EntityTypeId::from_name(frame.name()).unwrap().0),
            position: [x, y, z].map(f64::from),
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
    /// The item is read before the frame turns to its saved face.
    pub(super) fn frame_loaded(&mut self, slot: Slot) {
        let frame = self.entities.frame(slot);
        if !frame.item.is_empty() {
            let BlockPos { x, y, z } = frame.anchor;
            self.fixture_sound_at(
                slot,
                "add_item",
                [
                    f64::from(x) + 0.5,
                    f64::from(y) + 0.5,
                    f64::from(z) + 0.03125,
                ],
            );
        }
    }

    /// A full frame sounds as if it had just been filled whenever a command
    /// writes to it, whatever changed.
    pub(super) fn frame_told(&mut self, slot: Slot) {
        if !self.entities.frame(slot).item.is_empty() {
            self.fixture_sound(slot, "add_item");
        }
    }

    /// Tells the comparators around a frame's cell that it holds something else
    /// or shows it another way up. Edits to its data tell nobody.
    pub(crate) fn frame_changed(&mut self, slot: Slot) {
        let cell = self.entities.frame(slot).anchor;
        self.edit_blocks(|level| redstone::notify_comparators(level, cell));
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
        if self.rules.item_action(held.item()) != Some(ItemAction::Hang) {
            return false;
        }
        let kind = held.item().name();
        if kind == crate::entity::painting::NAME {
            self.place_painting(index, support, face, hand, || {
                crate::rng::new().next_u64() as i64
            });
            return true;
        }
        let anchor = relative(support, face);
        if !player.can_place(&self.world, support, held)
            || !(self.world.min_y()..=self.world.max_y()).contains(&anchor.y)
            || !self.world.block(anchor).data().is_replaceable()
        {
            return true;
        }
        let held = held.clone();
        let mut data = item_data(&held, kind);
        if !data.contains("Facing") {
            data.insert("Facing", direction_id(face) as i8);
        }
        let Some(StoredEntity::Frame(mut frame)) = self.hang(kind, anchor, data) else {
            return true;
        };
        self.players[index].statistics.used(held.item());
        if self.wall_entity_fits(frame.bounds(), frame.face, None) != Some(true) {
            return true;
        }
        frame.id = self.next_entity_id;
        self.next_entity_id += 1;
        let pos = frame.position();
        let slot = self.entities.add_frame(frame);
        self.frame_told(slot);
        self.world
            .game_event(&self.rules, game_event::ENTITY_PLACE, pos, false, None);
        if !self.players[index].inventory.creative() {
            self.players[index].inventory.consume(hand == Hand::Off, 1)
        }
        self.fixture_sound(slot, "place");
        true
    }

    /// Reads what an item describes as something that hangs in a cell.
    pub(super) fn hang(
        &self,
        kind: &str,
        anchor: BlockPos,
        mut data: Compound,
    ) -> Option<StoredEntity> {
        let BlockPos { x, y, z } = anchor;
        saved::summoned(
            kind,
            [x, y, z].map(|n| f64::from(n) + 0.5),
            crate::host::uuid().as_u128(),
            &mut data,
            self.world.mob_registry(),
        )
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
        let held = player.inventory.slot(hand_slot(player, hand)).clone();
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
            frame.turn = (frame.turn + 1) % 8;
            "rotate_item"
        };
        let pos = frame.position();
        let packet = metadata(frame);
        self.broadcast_entity(id, packet);
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::BLOCK_CHANGE,
            pos,
            false,
            None,
        );
        self.fixture_sound(slot, action);
        self.frame_changed(slot);
        self.trigger(
            index,
            "minecraft:player_interacted_with_entity",
            Event {
                item: Some(&held),
                mob: Some(slot),
                ..Default::default()
            },
        );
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
                self.knock(slot, Blow::of(Force::Drop));
                return;
            }
        }
        let frame = self.entities.frame(slot);
        let viewers = self
            .players
            .iter()
            .filter(|p| p.tracking.contains(&frame.id))
            .map(|p| p.entity_id);
        let time = self.world.game_time();
        self.world.maps().display(frame, viewers, time);
    }
}
