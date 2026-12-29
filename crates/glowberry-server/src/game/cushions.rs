//! Cushions: laying one, sitting on it and its turn in the entity list.
use super::{Game, GameMode, ItemStack, advancements::Event, bows::hand_slot, fixtures, ray::Ray};
use super::{fixtures::Blow, fixtures::Force, paintings::support_due};
use crate::{
    block::{ItemAction, UseResult, shape},
    enchantments,
    entity::{
        CUSHIONS, Slot,
        cushion::{self, Cushion},
        mob::block_at,
        physics,
        saved::{self, StoredEntity},
    },
    world::chunk::ChunkPos,
};
use bytes::Bytes;
use glowberry_data::{EntityTypeId, game_event, property::Direction, tags};
use glowberry_nbt::Tag;
use glowberry_protocol::{
    encode,
    item::{Component, ComponentValue, dye_id, dye_name},
    packets::{
        block::{BlockHit, BlockPos, Hand},
        play::{self, EntityData},
    },
};
use smallvec::{SmallVec, smallvec};

const BLOCKS: i32 = 4;
const NEUTRAL: i32 = 6;
/// How far below itself a cushion feels for something to lie on, and how far
/// into something it can sink.
const SKIN: f64 = 1. / 64.;

pub(super) fn pairing(cushion: &Cushion) -> SmallVec<[Bytes; 3]> {
    let [yaw, pitch] = cushion.rotation;
    let mut packets = smallvec![encode(&play::AddEntity {
        entity_id: cushion.id,
        uuid: uuid::Uuid::from_u128(cushion.uuid),
        kind: i32::from(EntityTypeId::from_name(cushion::NAME).unwrap().0),
        position: cushion.pos,
        yaw,
        pitch,
        head_yaw: 0.,
        data: 0,
        velocity: cushion.velocity,
    })];
    packets.extend(metadata(cushion, false));
    packets
}

/// Its colour, or nothing if it's the white a client assumes.
pub(super) fn metadata(cushion: &Cushion, all: bool) -> Option<Bytes> {
    (all || cushion.colour != 0).then(|| {
        encode(&play::SetEntityData {
            entity_id: cushion.id,
            values: &[(play::CUSHION_COLOUR, EntityData::Dye(cushion.colour))],
        })
    })
}

fn item_colour(stack: &ItemStack) -> &'static str {
    const COLOUR: &str = "minecraft:cushion/color";
    match enchantments::component(stack, COLOUR) {
        Some(Some(Component::Other(ComponentValue::VarInt(id)))) => {
            u8::try_from(*id).ok().and_then(dye_name)
        }
        Some(_) => None,
        None => {
            let colour = stack.item().default_component(COLOUR);
            colour
                .and_then(|name| dye_id(name.as_str()?))
                .and_then(|id| dye_name(id as u8))
        }
    }
    .unwrap_or("white")
}

impl Game {
    /// Handles a click with a cushion on a block. Returns false if the player
    /// holds something else.
    pub(super) fn place_cushion(&mut self, index: usize, hit: BlockHit, hand: Hand) -> bool {
        let player = &self.players[index];
        let held = player.inventory.slot(hand_slot(player, hand));
        if self.rules.item_action(held.item()) != Some(ItemAction::Cushion) {
            return false;
        }
        let corner = [hit.pos.x, hit.pos.y, hit.pos.z].map(f64::from);
        let aim: [f64; 3] = std::array::from_fn(|i| corner[i] + f64::from(hit.cursor[i]));
        let clicked = self.world.block(hit.pos);
        // A player points at a cauldron as if it were solid. What the cushion
        // lies on is the rim or the floor that is really in the way.
        let (height, face) = if tags::block::CUSHION_USES_COLLISION_SHAPE
            .contains(clicked.block().0)
            && let Some((point, face)) = Ray::between(player.actor().eye_position(), aim)
                .meets(hit.pos, clicked.data().collision.boxes())
        {
            (point[1], face)
        } else {
            (aim[1], hit.face)
        };
        let at = [corner[0] + 0.5, height, corner[2] + 0.5];
        if hit.face != Direction::Up
            || face != Direction::Up
            || !player.can_place(&self.world, hit.pos, held)
            || !self.world.has_entity_chunk(ChunkPos::of_block(hit.pos))
            || self.cushion_held(at) != Some(true)
            || self.cushion_smothered(at)
            || self.overlaps_fixture(&cushion::bounds(at), None, &[CUSHIONS])
        {
            return true;
        }
        let held = held.clone();
        let mut data = fixtures::item_data(&held, cushion::NAME);
        if !data.contains("color") {
            data.insert("color", item_colour(&held));
        }
        let yaw = (player.yaw / 90. + 0.5).floor().rem_euclid(4.) * 90.;
        data.insert("Rotation", vec![Tag::Float(yaw), Tag::Float(0.)]);
        let Some(entry @ StoredEntity::Cushion(_)) = saved::summoned(
            cushion::NAME,
            at,
            crate::host::uuid().as_u128(),
            &mut data,
            self.world.mob_registry(),
        ) else {
            return true;
        };
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        self.install_entity(entry, id);
        // Fire takes it at once, item spent and all.
        if tags::block::FIRE.contains(self.world.block(block_at(at)).block().0)
            && let Some(slot) = self.entities.by_id(id)
        {
            self.knock(slot, Blow::of(Force::Hit));
        }
        self.world
            .game_event(&self.rules, game_event::ENTITY_PLACE, at, false, None);
        self.entity_sound_from("minecraft:entity.cushion.place", at, 0.75, 0.8, BLOCKS);
        let player = &mut self.players[index];
        if !player.inventory.creative() {
            player.inventory.consume(hand == Hand::Off, 1);
        }
        player.statistics.used(held.item());
        self.block_criteria(index, hit.pos, clicked, &held, UseResult::Consumed);
        true
    }

    /// Whether what a player would point at reaches the underside of a
    /// cushion. Nothing if some of that isn't loaded.
    pub(super) fn cushion_held(&self, pos: [f64; 3]) -> Option<bool> {
        let bounds = cushion::bounds(pos);
        let below = pos[1] - SKIN;
        // A lectern stands an eighth taller than its cell.
        let lowest = (below - 0.125).floor() as i32;
        let mut held = false;
        for x in bounds.min[0].floor() as i32..bounds.max[0].ceil() as i32 {
            for z in bounds.min[2].floor() as i32..bounds.max[2].ceil() as i32 {
                self.world
                    .loaded(ChunkPos::of_block(BlockPos::new(x, 0, z)))?;
                for y in lowest..pos[1].ceil() as i32 {
                    let cell = BlockPos::new(x, y, z);
                    let state = self.world.block(cell);
                    let corner = state
                        .data()
                        .shifted_outline_origin([x, y, z])
                        .unwrap_or_else(|| [x, y, z].map(f64::from));
                    held |= state.outline().boxes().iter().any(|part| {
                        let reach = |axis: usize, min: f64, max: f64| {
                            part.min[axis] + corner[axis] < max
                                && part.max[axis] + corner[axis] > min
                        };
                        reach(0, bounds.min[0], bounds.max[0])
                            && reach(1, below, pos[1])
                            && reach(2, bounds.min[2], bounds.max[2])
                    });
                }
            }
        }
        Some(held)
    }

    /// Whether it would lie inside something that fills the whole cell.
    fn cushion_smothered(&self, pos: [f64; 3]) -> bool {
        let cell = block_at(pos);
        let low = pos[1] - f64::from(cell.y);
        let parts: SmallVec<[_; 4]> = self
            .world
            .block(cell)
            .data()
            .collision
            .boxes()
            .iter()
            .filter(|part| part.min[1] <= low && part.max[1] >= low + SKIN)
            .map(|part| [part.min[0], part.min[2], part.max[0], part.max[2]])
            .collect();
        shape::covers(&parts, &[[0., 0., 1., 1.]])
    }

    /// Whether a block has been put where it lies. It still fits on top of one
    /// that it nearly clears.
    fn cushion_buried(&self, pos: [f64; 3]) -> bool {
        pos[1] - pos[1].floor() <= 0.75 && self.world.block(block_at(pos)).can_suffocate()
    }

    pub(super) fn tick_cushion(&mut self, slot: Slot) {
        let cushion = self.entities.cushion_mut(slot);
        if cushion.removed {
            return;
        }
        let pos = cushion.pos;
        let looks = support_due(&mut cushion.support_ticks);
        if pos[1] < f64::from(self.world.min_y() - 64) {
            self.clear_seat(slot);
            return;
        }
        if !looks {
            return;
        }
        let state = self.world.block(block_at(pos));
        let lava = physics::is_lava(state);
        if lava || tags::block::FIRE.contains(state.block().0) {
            if self.knock(slot, Blow::of(Force::Hit)) && lava {
                self.lava_sound(pos, NEUTRAL);
            }
            return;
        }
        if let Some(held) = self.cushion_held(pos)
            && (!held || self.cushion_buried(pos))
        {
            self.knock(slot, Blow::of(Force::Drop));
        }
    }

    /// Has everyone off a cushion that is going away.
    pub(crate) fn clear_seat(&mut self, slot: Slot) {
        let cushion = self.entities.cushion_mut(slot);
        cushion.removed = true;
        let id = cushion.id;
        self.unseat(id);
        self.eject_vehicle(id);
    }

    /// Sits a player down. Returns whether they clicked a cushion.
    pub(super) fn use_cushion(&mut self, index: usize, id: i32, hand: Hand) -> bool {
        let Some(slot) = self.entities.by_id(id).filter(|s| s.pool() == CUSHIONS) else {
            return false;
        };
        let player = &self.players[index];
        let cushion = self.entities.cushion(slot);
        if !player.tracking.contains(&id)
            || cushion.removed
            || player.sneaking
            || player.sleep.bed.is_some()
            || player.game_mode == GameMode::Spectator
            || !player.reaches(cushion.bounds())
            || self.entities.links.riders(id).next().is_some()
        {
            return true;
        }
        let held = player.inventory.slot(hand_slot(player, hand)).clone();
        let rider = player.entity_id;
        self.unseat(rider);
        self.board_player(index, id);
        self.boarded(index, id);
        let player = &mut self.players[index];
        player.last_tick_position = player.position;
        player.known_movement = [0.; 3];
        player.vitals.fall_distance = 0.;
        self.fixture_sound(slot, "sit");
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
}
