//! Fire started by lightning. A strike can set several blocks alight, with
//! each later flash trying the centre again.

use glowberry_anvil::Difficulty;
use glowberry_data::EntityTypeId;
use glowberry_protocol::{
    encode,
    packets::{block::BlockPos, play},
};
use glowberry_terrain::random::{Legacy, Rng};

use super::{Game, redstone::Present};
use crate::{
    block::{BlockWorld, burning_at, flags},
    world::chunk::ChunkPos,
};

pub(super) const NAME: &str = "minecraft:lightning_bolt";

pub(super) struct Bolt {
    id: i32,
    pos: BlockPos,
    flashes: i32,
    wait: i32,
    pub(super) random: Legacy,
}

impl Game {
    pub(super) fn strike(&mut self, pos: BlockPos) {
        let mut random = Legacy::new(self.rng.next_u64() as i64);
        let flashes = 1 + random.next_int_below(3);
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        self.bolts.push(Bolt {
            id,
            pos,
            flashes,
            wait: 2,
            random,
        });
        let packet = encode(&play::AddEntity {
            entity_id: id,
            uuid: crate::host::uuid(),
            kind: i32::from(EntityTypeId::from_name(NAME).unwrap().0),
            position: [
                f64::from(pos.x) + 0.5,
                f64::from(pos.y),
                f64::from(pos.z) + 0.5,
            ],
            pitch: 0.0,
            yaw: 0.0,
            head_yaw: 0.0,
            data: 0,
            velocity: [0.0; 3],
        });
        let chunk = ChunkPos::of_block(pos);
        for player in &self.players {
            if player.chunks.sent.contains(&chunk) {
                player.send_bytes(packet.clone());
            }
        }
    }

    pub(super) fn tick_lightning(&mut self) {
        let mut bolts = std::mem::take(&mut self.bolts);
        bolts.retain_mut(|bolt| {
            if bolt.wait == 2
                && matches!(
                    self.world.difficulty(),
                    Difficulty::Normal | Difficulty::Hard
                )
            {
                self.flash(bolt.pos, Some(&mut bolt.random));
            }
            bolt.wait -= 1;
            if bolt.wait < 0 {
                if bolt.flashes == 0 {
                    self.broadcast_in(self.dimension(), &play::RemoveEntities(&[bolt.id]));
                    return false;
                }
                if -bolt.wait > bolt.random.next_int_below(10) {
                    bolt.wait = 1;
                    bolt.flashes -= 1;
                    self.flash(bolt.pos, None);
                }
            }
            true
        });
        self.bolts = bolts;
    }

    fn flash(&mut self, pos: BlockPos, scatter: Option<&mut Legacy>) {
        let view = Present {
            entities: &self.entities,
            players: &self.players,
        };
        let mut level =
            BlockWorld::new(&mut self.world, &self.rules, &mut self.changes).with_entities(&view);
        if !level.can_spread_fire(pos) {
            return;
        }
        let mut light = |at| {
            let target = level.block(at);
            if target != glowberry_data::block::VOID_AIR
                && target.data().is_air()
                && let Some(state) = burning_at(&level, at)
            {
                level.set_block(at, state, flags::DEFAULT);
            }
        };
        light(pos);
        if let Some(random) = scatter {
            for _ in 0..4 {
                let mut offset = || random.next_int_below(3) - 1;
                light(BlockPos::new(
                    pos.x + offset(),
                    pos.y + offset(),
                    pos.z + offset(),
                ));
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }
}
