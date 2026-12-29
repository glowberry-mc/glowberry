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
        if !self.world.patrol_allowed(true)
            || current_shade(&self.world) >= 4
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
        let biome = self.world.biome([x, player.position[1].floor() as i32, z]);
        if !self
            .world
            .patrol_allowed(glowberry_data::BiomeClimate::get(biome).is_some_and(|b| b.patrols))
        {
            return;
        }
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
                crate::game::mobs::illager::enchant_weapon(
                    &mut mob,
                    self.world.spawn_equipment_factor(chunk),
                    &mut self.rng,
                );
                if i == 0 {
                    illager::banner(&mut mob);
                }
                let data = Arc::make_mut(mob.extra.as_mut().unwrap());
                data.insert("Patrolling", true);
                if i == 0 {
                    data.insert(
                        "patrol_target",
                        Tag::int_array([
                            self.rng.below(1000) as i32 - 500,
                            0,
                            self.rng.below(1000) as i32 - 500,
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
        let data = mob.extra.as_ref()?;
        if data.bool("Patrolling") != Some(true) {
            return None;
        }
        let pos = mob.pos;
        let leader = data.bool("PatrolLeader") == Some(true);
        let walk = |p: BlockPos| Target {
            feet: [p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5],
            eyes: None,
            pursuit: Some(Pursuit::Walk {
                speed: if leader { 0.595 } else { 0.7 },
            }),
        };
        if let Some(leg) = mob.path_target() {
            return Some(walk(leg));
        }
        let mut pack = smallvec::SmallVec::<[Slot; 8]>::new();
        self.entities.visit_sections(
            &Aabb {
                min: pos.map(|n| n - 16.),
                max: pos.map(|n| n + 16.),
            },
            |s| {
                if s != slot && s.is_mob() {
                    let other = self.entities.mob(s);
                    if other.health > 0.
                        && glowberry_data::tags::entity_type::RAIDERS.contains(other.type_id.0)
                        && other.pos.iter().zip(pos).all(|(a, b)| (a - b).abs() <= 16.)
                    {
                        pack.push(s);
                    }
                }
            },
        );
        if pack.is_empty() {
            Arc::make_mut(self.entities.mob_mut(slot).extra.as_mut()?).remove("Patrolling");
            return None;
        }
        let &[x, y, z] = data.int_array("patrol_target")? else {
            return None;
        };
        let dy = y as f64 + 0.5 - pos[1];
        let (dx, dz) = (x as f64 + 0.5 - pos[0], z as f64 + 0.5 - pos[2]);
        if leader && dx.hypot(dz).hypot(dy) < 10. {
            let [x, y, z] = pos.map(|n| n.floor() as i32);
            let next = [
                x + self.rng.below(1000) as i32 - 500,
                y,
                z + self.rng.below(1000) as i32 - 500,
            ];
            Arc::make_mut(self.entities.mob_mut(slot).extra.as_mut()?)
                .insert("patrol_target", Tag::int_array(next));
            return None;
        }
        // The recorded legs turn about 17 degrees to the side. The bend
        // uses 40% of the offset rotated by 90 radians, not a quarter turn.
        let (sin, cos) = 90_f64.sin_cos();
        let (dx, dz) = (
            dx - 0.4 * (cos * dx + sin * dz),
            dz + 0.4 * (sin * dx - cos * dz),
        );
        let scale = 10. / dx.hypot(dz).hypot(0.6 * dy).max(1e-6);
        let x = (pos[0] + dx * scale).floor() as i32;
        let z = (pos[2] + dz * scale).floor() as i32;
        let chunk = self
            .world
            .loaded(ChunkPos::of_block(BlockPos::new(x, 0, z)))?;
        let y = chunk.height(3, (x & 15) as usize, (z & 15) as usize);
        if leader {
            for s in pack {
                let data = Arc::make_mut(
                    self.entities
                        .mob_mut(s)
                        .extra
                        .get_or_insert_with(Default::default),
                );
                data.insert("Patrolling", true);
                data.insert("patrol_target", Tag::int_array([x, y, z]));
            }
        }
        Some(walk(BlockPos::new(x, y, z)))
    }
}

pub(super) fn light_allows(block_light: u8) -> bool {
    block_light <= 8
}
