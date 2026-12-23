use super::{Game, ItemStack, bows::hand_slot};
use crate::{
    block::{DirectionExt, relative},
    entity::{
        FRAMES, PAINTINGS, Slot, intersects,
        painting::{NAME, Painting, Variant},
        physics,
    },
    world::chunk::ChunkPos,
};
use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, ItemId, property::Direction, tags};
use glowberry_features::random::CarverRandom;
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType, ComponentValue},
    packets::{
        block::{BlockPos, Hand, direction_id},
        play::{self, EntityData},
    },
};
use smallvec::{SmallVec, smallvec};

pub(super) fn pairing(p: &Painting) -> SmallVec<[Bytes; 3]> {
    let a = p.anchor;
    let mut packets = smallvec![encode(&play::AddEntity {
        entity_id: p.id,
        uuid: uuid::Uuid::from_u128(p.uuid),
        kind: i32::from(EntityTypeId::from_name(NAME).unwrap().0),
        position: [a.x, a.y, a.z].map(f64::from),
        yaw: f32::from(p.facing()) * 90.,
        pitch: 0.,
        head_yaw: 0.,
        data: i32::from(direction_id(p.face)),
        velocity: [0.; 3],
    })];
    packets.extend(metadata(p, false));
    packets
}

/// Which way it faces and what it shows, or just what a client wouldn't
/// assume.
pub(super) fn metadata(p: &Painting, all: bool) -> Option<Bytes> {
    let mut values = SmallVec::<[_; 2]>::new();
    if all || p.face != Direction::South {
        values.push((play::FRAME_DIRECTION, EntityData::Direction(p.face)));
    }
    if all || p.variant.id != 0 {
        values.push((
            play::PAINTING_VARIANT,
            EntityData::PaintingVariant(p.variant.id),
        ));
    }
    (!values.is_empty()).then(|| {
        encode(&play::SetEntityData {
            entity_id: p.id,
            values: &values,
        })
    })
}

pub(super) fn support_due(ticks: &mut u8) -> bool {
    *ticks += 1;
    if *ticks < 101 {
        return false;
    }
    *ticks = 0;
    true
}

impl Game {
    fn wall_entity_overlap(&self, bounds: &Aabb, except: Option<Slot>) -> bool {
        let mut overlap = false;
        self.entities.visit_sections(bounds, |slot| {
            if Some(slot) != except
                && matches!(slot.pool(), FRAMES | PAINTINGS)
                && self
                    .entities
                    .bounds(slot)
                    .is_some_and(|b| intersects(&b, bounds))
            {
                overlap = true;
            }
        });
        overlap
    }

    // A canvas can straddle a chunk boundary. Defer the support check while
    // a neighbour is absent, but never place across an unknown cell.
    pub(super) fn wall_entity_fits(
        &self,
        bounds: Aabb,
        face: Direction,
        except: Option<Slot>,
    ) -> Option<bool> {
        let min = bounds.min.map(|n| n.floor() as i32);
        let max = bounds.max.map(|n| n.ceil() as i32);
        for x in min[0]..max[0] {
            for z in min[2]..max[2] {
                let cell = BlockPos::new(x, min[1], z);
                let mut back = relative(cell, face.opposite());
                self.world.loaded(ChunkPos::of_block(cell))?;
                self.world.loaded(ChunkPos::of_block(back))?;
                for _ in min[1]..max[1] {
                    if !crate::block::shape::supports_wall_entity(self.world.block(back)) {
                        return Some(false);
                    }
                    back.y += 1;
                }
            }
        }
        Some(
            physics::block_collisions(&self.world, &bounds)
                .next()
                .is_none()
                && !self.wall_entity_overlap(&bounds, except),
        )
    }

    fn choose_painting(&self, p: &mut Painting, seed: impl FnOnce() -> i64) -> Option<Variant> {
        let mut choices = SmallVec::<[Variant; 16]>::new();
        let mut largest = 0;
        let mut checked = SmallVec::<[([u8; 2], bool); 16]>::new();
        for &id in tags::painting_variant::PLACEABLE.ids() {
            let Some(variant) = Variant::get(id) else {
                continue;
            };
            p.variant = variant;
            let size = variant.size;
            let area = u16::from(size[0]) * u16::from(size[1]);
            if area < largest {
                continue;
            }
            let fits = match checked.iter().find(|(dims, _)| *dims == size) {
                Some((_, fits)) => *fits,
                None => {
                    let fits = self.wall_entity_fits(p.bounds(), p.face, None) == Some(true);
                    checked.push((size, fits));
                    fits
                }
            };
            if fits {
                if area > largest {
                    largest = area;
                    choices.clear();
                }
                choices.push(variant);
            }
        }
        (!choices.is_empty())
            .then(|| choices[CarverRandom::new(seed()).below(choices.len() as i32) as usize])
    }

    pub(super) fn place_painting(
        &mut self,
        index: usize,
        support: BlockPos,
        face: Direction,
        hand: Hand,
        seed: impl FnOnce() -> i64,
    ) {
        let player = &self.players[index];
        let held = player.inventory.slot(hand_slot(player, hand));
        if !face.is_horizontal() || !player.can_place(&self.world, support, held) {
            return;
        }
        let Some(variant) = Variant::get(0) else {
            return;
        };
        let mut p = Painting {
            id: self.next_entity_id,
            uuid: crate::host::uuid().as_u128(),
            anchor: relative(support, face),
            face,
            variant,
            support_ticks: 0,
            removed: false,
            saved: Default::default(),
        };
        const VARIANT: &str = "minecraft:painting/variant";
        let patch = held.patch();
        // Leave unsupported inline or unknown variants intact in the hand.
        if patch.is_some_and(|patch| patch.kept().contains(VARIANT)) {
            return;
        }
        if let Some(component) = patch
            .and_then(|patch| patch.get(ComponentType::from_name(VARIANT)?))
            .flatten()
        {
            let Component::Other(ComponentValue::VarInt(id)) = component else {
                return;
            };
            let Ok(variant) = u16::try_from(id - 1) else {
                return;
            };
            let Some(variant) = Variant::get(variant) else {
                return;
            };
            p.variant = variant;
            if self.wall_entity_fits(p.bounds(), face, None) != Some(true) {
                return;
            }
        } else {
            let Some(variant) = self.choose_painting(&mut p, seed) else {
                return;
            };
            p.variant = variant;
        }
        let pos = p.position();
        self.next_entity_id += 1;
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_PLACE,
            pos,
            false,
            None,
        );
        self.entities.add_painting(p);
        self.players[index].inventory.consume(hand == Hand::Off, 1);
        self.entity_sound_from("minecraft:entity.painting.place", pos, 1., 1., 6);
    }

    pub(super) fn tick_painting(&mut self, slot: Slot) {
        let p = self.entities.painting_mut(slot);
        if p.removed || !support_due(&mut p.support_ticks) {
            return;
        }
        let (bounds, face) = (p.bounds(), p.face);
        if self.wall_entity_fits(bounds, face, Some(slot)) == Some(false) {
            self.break_painting(slot, false);
        }
    }

    pub(super) fn break_painting(&mut self, slot: Slot, creative: bool) {
        let p = self.entities.painting_mut(slot);
        if p.removed {
            return;
        }
        p.removed = true;
        let pos = p.position();
        let normal = p.face.step();
        self.entity_sound_from("minecraft:entity.painting.break", pos, 1., 1., 6);
        if !creative
            && self
                .world
                .game_rules()
                .get_bool("minecraft:entity_drops", true)
        {
            let drop_pos =
                std::array::from_fn(|i| pos[i] + f64::from(normal[i]) * f64::from(0.15_f32));
            self.mob_drop(
                drop_pos,
                ItemStack::new(ItemId::from_name(NAME).unwrap(), 1, None),
            );
        }
    }
}
