//! Last values sent to one operator. The client discards them when it
//! forgets a chunk or stops tracking an entity.
use std::collections::HashMap;

use glowberry_protocol::packets::{
    block::BlockPos,
    play::{BreezeValue, DebugBreeze, DebugHive, DebugSubscriptions, HiveValue},
};

use crate::{
    block_entity::BlockEntityData,
    entity::{
        Entities,
        mob::{AttackGoal, vanilla::breeze::Phase},
    },
    game::Player,
    world::{World, chunk::ChunkPos},
};

#[derive(Default)]
pub(super) struct Values {
    hives: HashMap<BlockPos, HiveValue>,
    breezes: HashMap<i32, BreezeValue>,
}

impl Values {
    pub(super) fn keep(&mut self, request: DebugSubscriptions) {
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
        if !request.hives {
            return;
        }
        // Forget unloaded chunks silently. Only advance the cache when the
        // packet fits, so the next tick retries any outstanding changes.
        self.hives.retain(|&pos, _| {
            if !player.chunks.sent.contains(&ChunkPos::of_block(pos)) {
                return false;
            }
            if !matches!(
                world.block_entity(pos).map(|be| &be.data),
                Some(BlockEntityData::Hive(_))
            ) && budget > 0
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
            for entry in loaded.block_entities() {
                let BlockEntityData::Hive(hive) = &entry.data else {
                    continue;
                };
                let pos = entry.pos.world_pos(chunk);
                let state = world.block(pos);
                let Some(honey) = state.get(glowberry_data::property::HONEY_LEVEL) else {
                    continue;
                };
                let value = HiveValue {
                    block: state.block().0,
                    occupants: hive.occupants().len(),
                    honey,
                    smoked: crate::block::hive::smoke_from(pos, |at| world.block(at)),
                };
                if self.hives.get(&pos) != Some(&value) {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    player.send(&DebugHive(pos, Some(value)));
                    self.hives.insert(pos, value);
                    budget -= 1;
                }
            }
        }
    }
}
