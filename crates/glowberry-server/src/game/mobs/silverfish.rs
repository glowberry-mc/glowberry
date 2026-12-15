//! A call visits the closest layers first, alternating either side of the caller.
use super::{Compound, Game, Slot};
use crate::{block::relative, entity::mob::block_at};
use glowberry_data::{BlockState, block::*, property::AXIS};
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};

const HOSTS: [(BlockState, BlockState); 7] = [
    (STONE, INFESTED_STONE),
    (COBBLESTONE, INFESTED_COBBLESTONE),
    (STONE_BRICKS, INFESTED_STONE_BRICKS),
    (MOSSY_STONE_BRICKS, INFESTED_MOSSY_STONE_BRICKS),
    (CRACKED_STONE_BRICKS, INFESTED_CRACKED_STONE_BRICKS),
    (CHISELED_STONE_BRICKS, INFESTED_CHISELED_STONE_BRICKS),
    (DEEPSLATE, INFESTED_DEEPSLATE),
];

fn swap(state: BlockState, hide: bool) -> Option<BlockState> {
    HOSTS.into_iter().find_map(|(plain, occupied)| {
        let (from, to) = if hide {
            (plain, occupied)
        } else {
            (occupied, plain)
        };
        (state.block() == from.block()).then(|| {
            state
                .get(AXIS)
                .map_or(to, |axis| to.with(AXIS, axis).unwrap_or(to))
        })
    })
}

fn offsets(radius: i32) -> impl Iterator<Item = i32> {
    std::iter::once(0).chain((1..=radius).flat_map(|i| [i, -i]))
}

impl Game {
    pub(in crate::game) fn release_silverfish(&mut self, pos: BlockPos, state: BlockState) {
        if swap(state, false).is_some()
            && self
                .world
                .game_rules()
                .get_bool("minecraft:block_drops", true)
        {
            let _ = self.summon(
                "minecraft:silverfish",
                [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5],
                Compound::new(),
            );
        }
    }

    pub(super) fn tick_silverfish(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        let centre = block_at(mob.pos);
        let grief = self
            .world
            .game_rules()
            .get_bool("minecraft:mob_griefing", true);
        if mob.state[0] > 0 {
            mob.state[0] -= 1;
            if mob.state[0] == 0 {
                self.call_silverfish(centre, grief);
            }
        } else if grief && mob.goal_target == 0 && mob.goal_update() && self.rng.below(5) == 0 {
            let pos = relative(centre, DIRECTIONS_3D[self.rng.below(6) as usize]);
            if let Some(occupied) = swap(self.world.block(pos), true) {
                mob.death_ticks = 20;
                self.encounter_block(pos, occupied);
                return true;
            }
        }
        false
    }

    fn call_silverfish(&mut self, centre: BlockPos, grief: bool) {
        for dy in offsets(5) {
            for dx in offsets(10) {
                for dz in offsets(10) {
                    let pos = BlockPos::new(centre.x + dx, centre.y + dy, centre.z + dz);
                    let state = self.world.block(pos);
                    if let Some(host) = swap(state, false) {
                        self.encounter_block(pos, if grief { AIR } else { host });
                        if grief {
                            self.release_silverfish(pos, state);
                        }
                        if self.rng.below(2) == 0 {
                            return;
                        }
                    }
                }
            }
        }
    }
}
