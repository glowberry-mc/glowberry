//! End crystals: putting one down, hitting one and what a client sees of it.
//! `game/dragon_fight.rs` aims their beams and hears when one goes.

use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, block, game_event};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, Hand},
        play::{self, EntityData},
    },
};
use smallvec::{SmallVec, smallvec};
use uuid::Uuid;

use super::{
    Game,
    bows::hand_slot,
    explosion::{Explosion, Interaction, Source},
};
use crate::{
    block::{ItemAction, UseResult},
    entity::{
        Slot,
        crystal::{self, Crystal},
        mob::block_at,
    },
    world::{Dimension, chunk::ChunkPos},
};

impl Game {
    pub(super) fn tick_crystal(&mut self, slot: Slot) {
        let crystal = self.entities.crystal(slot);
        if crystal.removed {
            return;
        }
        if self.dimension() == Dimension::End {
            self.light_fire(block_at(crystal.pos));
        }
        self.crystal_contact(slot);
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
        self.release_root(slot);
        self.explode(blast);
        self.crystal_lost(slot, attacker);
        true
    }

    /// Handles a click with a crystal on a block. Returns false if the player
    /// holds something else.
    pub(super) fn place_crystal(&mut self, index: usize, pos: BlockPos, hand: Hand) -> bool {
        let player = &self.players[index];
        let held = player.inventory.slot(hand_slot(player, hand));
        if self.rules.item_action(held.item()) != Some(ItemAction::Crystal) {
            return false;
        }
        let state = self.world.block(pos);
        let cell = pos.offset([0, 1, 0]);
        let [x, y, z] = [cell.x, cell.y, cell.z].map(f64::from);
        let room = Aabb {
            min: [x, y, z],
            max: [x + 1., y + 2., z + 1.],
        };
        if ![block::OBSIDIAN, block::BEDROCK].contains(&state)
            || !self.world.block(cell).data().is_air()
            || !player.can_place(&self.world, pos, held)
            || !self.world.has_entity_chunk(ChunkPos::of_block(cell))
            || self.occupied(&room)
        {
            return true;
        }
        let held = held.clone();
        let at = [x + 0.5, y, z + 0.5];
        let plain = Compound::new().with("ShowBottom", false);
        if self.summon(crystal::NAME, at, plain).is_err() {
            return true;
        }
        let heard = crate::world::vibrations::centre(cell);
        self.world
            .game_event(&self.rules, game_event::ENTITY_PLACE, heard, false, None);
        let player = &mut self.players[index];
        if !player.inventory.creative() {
            player.inventory.consume(hand == Hand::Off, 1);
        }
        player.statistics.used(held.item());
        self.block_criteria(index, pos, state, &held, UseResult::Consumed);
        self.crystal_placed();
        true
    }
}

/// Just where its beam goes.
pub(super) fn beam(crystal: &Crystal) -> Bytes {
    encode(&play::SetEntityData {
        entity_id: crystal.id,
        values: &[(
            play::CRYSTAL_BEAM,
            EntityData::OptionalBlockPos(crystal.beam),
        )],
    })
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
        world::Traced,
    };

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

    /// What a crystal can stand on, what can be above it and what gets in
    /// its way.
    #[test]
    fn crystals_go_where_vanilla_puts_them() {
        let Ok(folder) = std::env::var("GLOWBERRY_FIGHT_TRACE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{folder}/place/place.txt")).unwrap();
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-place-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        let _packets = join_probe(&mut game, [100.5, 100., 3.5]);
        for x in 5..=7 {
            for z in -1..=1 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        let floor = BlockPos::new(100, 100, 0);
        let mut lines = text.lines().peekable();
        let mut checked = 0;
        while let Some(line) = lines.next() {
            let Some(case) = line.strip_prefix("case ") else {
                continue;
            };
            let case: Vec<&str> = case.split(' ').collect();
            let slots: Vec<_> = game.entities.all_slots().collect();
            let gone = game.entities.remove_where(|_, slot| slots.contains(&slot));
            game.untrack_entities(&gone);
            for (up, name) in case[..3].iter().enumerate() {
                // One of the names is no block at all, which left air.
                let state = glowberry_data::BlockId::from_name(&format!("minecraft:{name}"))
                    .map_or(block::AIR, |block| block.default_state());
                game.world.set_block(floor.offset([0, up as i32, 0]), state);
            }
            if let Some((kind, at)) = case[3].split_once('_').filter(|_| !case[3].is_empty()) {
                let (kind, at) = match kind {
                    "experience" => ("experience_orb", at.strip_prefix("orb_").unwrap()),
                    "end" => ("end_crystal", at.strip_prefix("crystal_").unwrap()),
                    kind => (kind, at),
                };
                let at: Vec<f64> = at.split('_').map(|n| n.parse().unwrap()).collect();
                let mut data = Compound::new().with("NoGravity", true).with("NoAI", true);
                if kind == "item" {
                    let stone = Compound::new()
                        .with("id", "minecraft:stone")
                        .with("count", 1);
                    data.insert("Item", stone);
                }
                let kind = format!("minecraft:{kind}");
                game.summon_command(&kind, [at[0], at[1], at[2]], Some(data))
                    .unwrap();
            }
            let before = game.crystals().count();
            let slot = 36 + game.players[0].inventory.selected();
            let item = glowberry_data::ItemId::from_name(crystal::NAME).unwrap();
            let stack = glowberry_protocol::item::ItemStack::new(item, 2, None);
            game.players[0].inventory.set_slot(slot, stack);
            assert!(game.place_crystal(0, floor, Hand::Main));
            let placed = game.crystals().count() > before;
            let left = game.players[0].inventory.slot(slot).count();
            let theirs = lines.next().unwrap();
            assert!(
                theirs.ends_with(&format!(" {placed} {left}")),
                "{line}: {theirs}"
            );
            checked += 1;
        }
        assert!(checked > 50, "{checked}");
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
