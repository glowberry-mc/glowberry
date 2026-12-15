use super::*;
use crate::entity::{
    Slot,
    mob::{Pursuit, Target, vanilla::illager},
};
use glowberry_data::EntityTypeId;
use glowberry_nbt::Tag;
use std::sync::Arc;

impl Game {
    pub(super) fn try_patrol(&mut self) {
        if self.world.dimension() != crate::world::Dimension::Overworld
            || self.world.difficulty() == Difficulty::Peaceful
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_monsters", true)
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_patrols", true)
        {
            return;
        }
        self.spawning.patrol_delay = self.spawning.patrol_delay.saturating_sub(1);
        if self.spawning.patrol_delay != 0 {
            return;
        }
        self.spawning.patrol_delay = 12000 + self.rng.below(1200) as u16;
        if self.world.day_time() < 5 * 24000
            || current_shade(&self.world) > 4
            || self.rng.below(5) != 0
        {
            return;
        }
        let Some(player) = self
            .players
            .get(self.rng.below(self.players.len() as u32) as usize)
        else {
            return;
        };
        if player.game_mode == GameMode::Spectator || player.credits_pending {
            return;
        }
        let [x, _, z] = player.position;
        if self.entities.mob_slots().any(|s| {
            self.entities
                .mob(s)
                .villager()
                .and_then(|v| v.memories.home)
                .is_some_and(|h| {
                    h.dimension == 0 && (f64::from(h.pos.x) - x).hypot(f64::from(h.pos.z) - z) < 48.
                })
        }) {
            return;
        }
        let mut offset =
            || (24 + self.rng.below(24) as i32) * if self.rng.below(2) == 0 { -1 } else { 1 };
        let mut x = x.floor() as i32 + offset();
        let mut z = z.floor() as i32 + offset();
        let Some(ty) = self
            .world
            .mob_registry()
            .get(EntityTypeId::from_name(illager::PILLAGER).unwrap())
        else {
            return;
        };
        let count = self
            .world
            .regional_difficulty(ChunkPos::of_block(BlockPos::new(x, 0, z)))
            .ceil() as u32
            + 1;
        for i in 0..count {
            let chunk = ChunkPos::of_block(BlockPos::new(x, 0, z));
            let Some(column) = self.world.loaded(chunk) else {
                break;
            };
            let y = column.height(3, (x & 15) as usize, (z & 15) as usize);
            let pos = BlockPos::new(x, y, z);
            if self.world.has_entity_chunk(chunk)
                && light_allows(self.world.block_light(pos))
                && ty.has_spawn_ground(self.world.block(BlockPos::new(x, y - 1, z)))
                && self.world.block(pos).allows_spawn_inside()
                && self
                    .world
                    .block(BlockPos::new(x, y + 1, z))
                    .allows_spawn_inside()
            {
                let mut mob = Mob::new(
                    ty,
                    crate::host::uuid().as_u128(),
                    [x as f64, y as f64, z as f64],
                );
                illager::equip(&mut mob);
                if i == 0 {
                    illager::banner(&mut mob);
                }
                let data = Arc::make_mut(mob.extra.as_mut().unwrap());
                data.insert("Patrolling", true);
                if i == 0 {
                    data.insert(
                        "patrol_target",
                        Tag::int_array([
                            x + self.rng.below(1000) as i32 - 500,
                            0,
                            z + self.rng.below(1000) as i32 - 500,
                        ]),
                    );
                }
                mob.id = self.next_entity_id;
                self.next_entity_id += 1;
                self.entities.add_mob(mob, self.world.mob_registry());
            } else if i == 0 {
                break;
            }
            x += self.rng.below(5) as i32 - self.rng.below(5) as i32;
            z += self.rng.below(5) as i32 - self.rng.below(5) as i32;
        }
    }

    pub(in crate::game) fn patrol_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if !mob.extra.as_ref()?.bool("Patrolling")? {
            return None;
        }
        let pos = mob.pos;
        let mut goal = mob.extra.as_ref()?.int_array("patrol_target");
        if goal.is_none() {
            let bounds = Aabb {
                min: pos.map(|x| x - 16.),
                max: pos.map(|x| x + 16.),
            };
            let mut leader = None;
            self.entities.visit_sections(&bounds, |s| {
                if s.is_mob()
                    && self.entities.mob(s).extra.as_ref().is_some_and(|n| {
                        n.bool("PatrolLeader") == Some(true) && n.contains("patrol_target")
                    })
                {
                    leader = Some(s);
                }
            });
            goal = self
                .entities
                .mob(leader?)
                .extra
                .as_ref()?
                .int_array("patrol_target");
        }
        let &[x, _, z] = goal? else { return None };
        let dx = x as f64 - pos[0];
        let dz = z as f64 - pos[2];
        let scale = (10. / dx.hypot(dz)).min(1.);
        let x = (pos[0] + dx * scale).floor() as i32;
        let z = (pos[2] + dz * scale).floor() as i32;
        let chunk = self
            .world
            .loaded(ChunkPos::of_block(BlockPos::new(x, 0, z)))?;
        let y = chunk.height(3, (x & 15) as usize, (z & 15) as usize);
        Some(Target {
            feet: [x as f64 + 0.5, y as f64, z as f64 + 0.5],
            eyes: None,
            pursuit: Some(Pursuit::Walk { speed: 0.7 }),
        })
    }
}

pub(super) fn light_allows(block_light: u8) -> bool {
    block_light <= 8
}
