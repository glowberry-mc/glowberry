//! Last values sent to one operator. The client discards them when it
//! forgets a chunk or stops tracking an entity.
use std::collections::{HashMap, VecDeque};

use glowberry_data::property::HONEY_LEVEL;
use glowberry_protocol::packets::{
    block::BlockPos,
    play::{
        BreezeValue, DebugBreeze, DebugHive, DebugRaids, DebugStructure, DebugStructures,
        DebugSubscriptions, HiveValue,
    },
};

use crate::{
    block_entity::{BlockEntityData, LocalPos},
    entity::{
        Entities,
        mob::{AttackGoal, vanilla::breeze::Phase},
    },
    game::Player,
    world::{FastSet, World, chunk::ChunkPos},
};

#[derive(Default)]
pub(super) struct Values {
    listeners: VecDeque<(ChunkPos, LocalPos)>,
    structures: FastSet<ChunkPos>,
    raid_chunks: FastSet<ChunkPos>,
    raids: HashMap<ChunkPos, Vec<BlockPos>>,
    hives: HashMap<BlockPos, HiveValue>,
    breezes: HashMap<i32, BreezeValue>,
}

impl Values {
    pub(super) fn sent_chunk(&mut self, pos: ChunkPos) {
        self.listeners.push_back((pos, LocalPos::from_index(0)));
    }

    pub(super) fn keep(&mut self, request: DebugSubscriptions) {
        if !request.listeners {
            self.listeners = VecDeque::new();
        }
        if !request.raids {
            self.raid_chunks = FastSet::default();
            self.raids = HashMap::new();
        }
        if !request.structures {
            self.structures = FastSet::default();
        }
        if !request.hives {
            self.hives = HashMap::new();
        }
        if !request.breezes {
            self.breezes = HashMap::new();
        }
    }

    pub(super) fn send(
        &mut self,
        request: DebugSubscriptions,
        player: &Player,
        world: &World,
        entities: &Entities,
    ) {
        let mut budget = 512;
        // A listener appears after the chunk packet and before its hive
        // values. Resume large chunks at the first unsent block entity.
        self.listeners
            .retain(|(pos, _)| player.chunks.sent.contains(pos));
        while let Some((pos, next)) = self.listeners.front_mut() {
            if let Some(chunk) = world.loaded(*pos) {
                let entries = chunk.block_entities();
                let start = entries.partition_point(|e| e.pos < *next);
                for entry in &entries[start..] {
                    let at = entry.pos.world_pos(*pos);
                    if let Some(listener) =
                        crate::world::DebugEvents::block_listener(at, world.block(at), &entry.data)
                    {
                        if budget == 0 || !player.out.can_send_bulk() {
                            *next = entry.pos;
                            return;
                        }
                        player.send(&listener);
                        budget -= 1;
                    }
                }
            }
            self.listeners.pop_front();
        }
        if request.breezes {
            self.breezes.retain(|id, _| player.tracking.contains(id));
            for &id in &player.tracking {
                let Some(slot) = entities.by_id(id).filter(|s| s.is_mob()) else {
                    continue;
                };
                let mob = entities.mob(slot);
                if mob.ty.hooks.attack != Some(AttackGoal::Gusts) {
                    continue;
                }
                let value = BreezeValue {
                    target: (mob.goal_target != 0).then_some(mob.goal_target),
                    jump: matches!(mob.breeze_phase(), Phase::Inhaling | Phase::Jumping)
                        .then(|| mob.breeze_destination()),
                };
                if self.breezes.get(&id) != Some(&value) {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    player.send(&DebugBreeze(id, value));
                    self.breezes.insert(id, value);
                    budget -= 1;
                }
            }
        }
        if request.raids {
            self.raid_chunks
                .retain(|pos| player.chunks.sent.contains(pos));
            self.raids.retain(|pos, _| player.chunks.sent.contains(pos));
            for &pos in &player.chunks.sent {
                let centres = world
                    .raids
                    .list
                    .iter()
                    .map(|raid| raid.centre)
                    .filter(|&centre| ChunkPos::of_block(centre) == pos);
                if self.raid_chunks.contains(&pos)
                    && centres
                        .clone()
                        .eq(self.raids.get(&pos).into_iter().flatten().copied())
                {
                    continue;
                }
                if budget == 0 || !player.out.can_send_bulk() {
                    return;
                }
                let centres: Vec<_> = centres.collect();
                player.send(&DebugRaids {
                    x: pos.x,
                    z: pos.z,
                    centres: &centres,
                });
                self.raid_chunks.insert(pos);
                if centres.is_empty() {
                    self.raids.remove(&pos);
                } else {
                    self.raids.insert(pos, centres);
                }
                budget -= 1;
            }
        }
        if request.structures {
            self.structures
                .retain(|pos| player.chunks.sent.contains(pos));
            for &pos in &player.chunks.sent {
                if self.structures.contains(&pos) {
                    continue;
                }
                if budget == 0 || !player.out.can_send_bulk() {
                    return;
                }
                let Some(chunk) = world.loaded(pos) else {
                    continue;
                };
                if let Some(starts) = chunk.structure_starts()
                    && let Some(packet) = structures(pos, starts)
                {
                    player.send(&packet);
                    budget -= 1;
                }
                self.structures.insert(pos);
            }
        }
        if !request.hives {
            return;
        }
        // Forget unloaded chunks silently. Only advance the cache when the
        // packet fits, so the next tick retries any outstanding changes.
        self.hives.retain(|&pos, _| {
            if !player.chunks.sent.contains(&ChunkPos::of_block(pos))
                || world.loaded(ChunkPos::of_block(pos)).is_none()
            {
                return false;
            }
            if world.block(pos).get(HONEY_LEVEL).is_none()
                && budget > 0
                && player.out.can_send_bulk()
            {
                player.send(&DebugHive(pos, None));
                budget -= 1;
                return false;
            }
            true
        });
        for &chunk in &player.chunks.sent {
            let Some(loaded) = world.loaded(chunk) else {
                continue;
            };
            if budget == 0 || !player.out.can_send_bulk() {
                return;
            }
            // Empty hives can consist solely of a block state. Check the
            // palette before visiting individual blocks in a section.
            loaded.find_blocks(
                world.min_y()..=world.max_y(),
                |state| state.get(HONEY_LEVEL).is_some(),
                |x, y, z| {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    let pos = BlockPos::new(chunk.x * 16 + x as i32, y, chunk.z * 16 + z as i32);
                    let state = loaded.block(x, y, z);
                    let occupants = match world.block_entity(pos).map(|be| &be.data) {
                        Some(BlockEntityData::Hive(hive)) => hive.occupants().len(),
                        _ => 0,
                    };
                    let value = HiveValue {
                        block: state.block().0,
                        occupants,
                        honey: state.get(HONEY_LEVEL).expect("selected hive"),
                        smoked: crate::block::hive::smoke_from(pos, |at| world.block(at)),
                    };
                    if self.hives.get(&pos) != Some(&value) {
                        player.send(&DebugHive(pos, Some(value)));
                        self.hives.insert(pos, value);
                        budget -= 1;
                    }
                },
            );
        }
    }
}

// Starts belong to their origin chunk. Neighbouring references do not
// produce more boxes, and an empty chunk has no structure packet.
fn structures(pos: ChunkPos, starts: &glowberry_nbt::Compound) -> Option<DebugStructures> {
    let corners = |bounds: glowberry_structures::Bounds| {
        [bounds.min, bounds.max].map(|[x, y, z]| BlockPos::new(x, y, z))
    };
    let starts: Vec<_> = starts
        .iter()
        .filter_map(|(id, tag)| {
            let start = glowberry_structures::Start::from_nbt(id, tag.as_compound()?)?;
            Some(DebugStructure {
                bounds: corners(start.bounds()),
                pieces: start
                    .pieces
                    .iter()
                    .map(|piece| corners(piece.bounds))
                    .collect(),
            })
        })
        .collect();
    (!starts.is_empty()).then_some(DebugStructures {
        x: pos.x,
        z: pos.z,
        starts,
    })
}

#[cfg(test)]
#[test]
fn nether_structure_matches_vanilla() {
    use glowberry_anvil::{ChunkData, RegionFile};
    use glowberry_protocol::Clientbound;
    let Some(root) = std::env::var_os("GLOWBERRY_OVERLAY_TRACE") else {
        return;
    };
    let root = std::path::Path::new(&root);
    let region = RegionFile::open(
        &root.join("world/dimensions/minecraft/the_nether/region/r.0.0.mca"),
        false,
    )
    .unwrap()
    .unwrap();
    let data = ChunkData::from_bytes(&region.read(0, 0).unwrap().unwrap()).unwrap();
    let starts = data
        .extra
        .compound("structures")
        .unwrap()
        .compound("starts")
        .unwrap();
    let packet = structures(ChunkPos { x: 0, z: 0 }, starts).unwrap();
    let mut body = bytes::BytesMut::new();
    packet.write(&mut body);
    let rows = std::fs::read_to_string(root.join("values.tsv")).unwrap();
    use std::fmt::Write;
    let mut hex = String::new();
    for byte in body {
        write!(hex, "{byte:02x}").unwrap();
    }
    assert!(
        rows.lines()
            .any(|row| row.strip_prefix("dimension\tdebug/chunk_value\t") == Some(hex.as_str()))
    );
}
