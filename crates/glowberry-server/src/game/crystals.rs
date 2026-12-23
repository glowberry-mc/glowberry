//! Spike crystals and player hits. The fight will drive beam changes later.

use bytes::Bytes;
use glowberry_data::EntityTypeId;
use glowberry_protocol::{
    encode,
    packets::play::{self, EntityData},
};
use smallvec::{SmallVec, smallvec};
use uuid::Uuid;

use super::{
    Game,
    explosion::{Explosion, Interaction, Source},
};
use crate::{
    entity::{
        Slot,
        crystal::{self, Crystal},
        mob::block_at,
    },
    world::Dimension,
};

impl Game {
    pub(super) fn tick_crystal(&mut self, slot: Slot) {
        let crystal = self.entities.crystal(slot);
        if !crystal.removed && self.dimension() == Dimension::End {
            self.light_fire(block_at(crystal.pos));
        }
    }

    pub(super) fn hit_crystal(
        &mut self,
        slot: Slot,
        attacker: Option<i32>,
        creative: bool,
    ) -> bool {
        let crystal = self.entities.crystal_mut(slot);
        if !crystal.destroy(creative) {
            return false;
        }
        let blast = Explosion {
            centre: crystal.pos,
            power: 6.0,
            fire: false,
            interaction: Interaction::Crystal,
            source: Some(Source {
                entity_id: crystal.id,
                cause_id: attacker,
                silent: false,
            }),
        };
        self.explode(blast);
        true
    }
}

pub(super) fn pairing(crystal: &Crystal) -> SmallVec<[Bytes; 3]> {
    let add = encode(&play::AddEntity {
        entity_id: crystal.id,
        uuid: Uuid::from_u128(crystal.uuid),
        kind: i32::from(EntityTypeId::from_name(crystal::NAME).unwrap().0),
        position: crystal.pos,
        yaw: crystal.rotation[0],
        pitch: crystal.rotation[1],
        head_yaw: 0.0,
        data: 0,
        velocity: crystal.velocity,
    });
    let mut packets = smallvec![add];
    packets.extend(metadata(crystal, false));
    packets
}

/// Its beam and base, or just what a client wouldn't assume.
pub(super) fn metadata(crystal: &Crystal, all: bool) -> Option<Bytes> {
    let mut values = SmallVec::<[_; 2]>::new();
    if all || crystal.beam.is_some() {
        values.push((
            play::CRYSTAL_BEAM,
            EntityData::OptionalBlockPos(crystal.beam),
        ));
    }
    if all || !crystal.base {
        values.push((play::CRYSTAL_BASE, EntityData::Bool(crystal.base)));
    }
    (!values.is_empty()).then(|| {
        encode(&play::SetEntityData {
            entity_id: crystal.id,
            values: &values,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        entity::{CRYSTALS, saved::StoredEntity},
        game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        world::{Traced, chunk::ChunkPos},
    };
    use glowberry_data::block;
    use glowberry_protocol::packets::block::BlockPos;

    #[test]
    fn spike_crystal_survives_a_restart_until_hit() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-spike-{}", Uuid::new_v4())));
        let spike = ChunkPos { x: 2, z: 0 };
        let mut game = open_game(&dir.0);
        game.enter(Dimension::End);
        load(&mut game, spike);
        let slot = game.entities.at(0);
        assert_eq!(slot.pool(), CRYSTALS);
        let crystal = game.entities.crystal(slot);
        let uuid = crystal.uuid;
        let pos = [42.5, 101.0, 0.5];
        assert_eq!(crystal.pos, pos);
        assert!(crystal.base && crystal.beam.is_none());
        game.shutdown();

        let mut game = open_game(&dir.0);
        let player = [45.5, 101.0, 0.5];
        let _packets = join_probe(&mut game, player);
        game.change_dimension(0, Dimension::End, player, [0.0; 2], false);
        game.players[0].awaiting_teleport = None;
        game.set_game_mode(0, play::GameMode::Creative);
        load(&mut game, spike);
        let slot = game.entities.at(0);
        let crystal = game.entities.crystal(slot);
        assert_eq!((crystal.uuid, crystal.pos), (uuid, pos));
        let id = crystal.id;
        game.players[0].chunks.sent.insert(spike);
        game.sync_entities();
        assert!(game.players[0].tracking.contains(&id));
        let at = BlockPos::new(42, 101, 0);
        game.world.set_block(at, block::AIR);
        game.tick_crystal(slot);
        assert_eq!(game.world.block(at), block::FIRE);
        game.world.trace = Some(Vec::new());
        game.attack(0, id);
        assert!(game.entities.removed(slot));
        assert!(
            game.world
                .trace
                .as_ref()
                .unwrap()
                .iter()
                .any(|event| { matches!(event, Traced::Explosion(centre, 6.0) if *centre == pos) })
        );
        game.shutdown();

        let mut game = open_game(&dir.0);
        game.enter(Dimension::End);
        load(&mut game, spike);
        assert!(
            !game
                .entities
                .all_slots()
                .any(|slot| slot.pool() == CRYSTALS)
        );
        game.shutdown();
    }

    #[test]
    fn crystal_matches_vanilla() {
        let Ok(path) = std::env::var("GLOWBERRY_END_PROBE") else {
            return;
        };
        let path = std::path::Path::new(&path);
        let nbt = glowberry_nbt::read_gzip_file(
            path.join("crystal.dat"),
            glowberry_nbt::Limits::level_data(),
        )
        .unwrap()
        .1
        .into_compound()
        .unwrap();
        let mobs = crate::entity::mob::MobRegistry::vanilla();
        let entry =
            StoredEntity::read_counting(nbt.clone(), &mobs, &mut Default::default()).unwrap();
        let StoredEntity::Crystal(mut crystal) = entry else {
            panic!("crystal stayed dormant")
        };
        crystal.id = std::fs::read_to_string(path.join("entity-id.txt"))
            .unwrap()
            .parse()
            .unwrap();
        let packets = pairing(&crystal);
        use glowberry_protocol::{Clientbound, Reader};
        for (packet, (id, file)) in packets.iter().zip([
            (play::AddEntity::ID, "spawn.bin"),
            (play::SetEntityData::ID, "metadata.bin"),
        ]) {
            let mut reader = Reader::new(packet);
            assert_eq!(reader.varint().unwrap(), id);
            assert_eq!(
                reader.bytes(reader.remaining()).unwrap(),
                std::fs::read(path.join(file)).unwrap(),
                "{file}"
            );
        }
        assert_eq!(packets.len(), 2);
        assert_eq!(
            StoredEntity::Crystal(crystal.clone()).into_nbt().unwrap(),
            nbt
        );

        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-blast-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.enter(Dimension::End);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let at = block_at(crystal.pos);
        game.world
            .set_block(BlockPos::new(8, 95, 8), block::BEDROCK);
        let first = game.entities.add_crystal(crystal.clone());
        crystal.id += 1;
        crystal.uuid = Uuid::new_v4().as_u128();
        crystal.pos[0] += 1.0;
        let second = game.entities.add_crystal(crystal);
        game.tick_crystal(first);
        let fire = game.world.block(at) == block::FIRE;
        game.world.trace = Some(Vec::new());
        game.hit_crystal(first, None, false);
        let mut actual = format!(
            "{} {} {}\n",
            fire,
            game.entities.removed(first),
            game.entities.removed(second)
        );
        for event in game.world.trace.take().unwrap() {
            if let Traced::Explosion([x, y, z], power) = event {
                actual.push_str(&format!("({x:?}, {y:?}, {z:?}) {power:?}\n"));
            }
        }
        assert_eq!(
            actual,
            std::fs::read_to_string(path.join("hit.txt")).unwrap()
        );
        game.shutdown();
    }
}
