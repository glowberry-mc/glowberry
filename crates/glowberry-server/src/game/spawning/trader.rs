use super::*;
use crate::entity::{mob::vanilla::mounts, saved::uuid_words};
use glowberry_nbt::Compound;

impl Game {
    pub(super) fn try_trader(&mut self) {
        if self.world.dimension() != crate::world::Dimension::Overworld
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_wandering_traders", true)
        {
            return;
        }
        let Some(chance) = self.world.trader_clock().advance() else {
            return;
        };
        if self.rng.below(100) as i32 > chance {
            return;
        }
        let Some(player) = self
            .players
            .get(self.rng.below(self.players.len() as u32) as usize)
        else {
            return;
        };
        if player.game_mode == GameMode::Spectator
            || player.credits_pending
            || self.rng.below(10) != 0
        {
            return;
        }
        let centre = self.caravan_centre(crate::entity::mob::block_at(player.position));
        let Some(at) = self.caravan_site(centre, 48) else {
            return;
        };
        let nbt = Compound::new()
            .with("DespawnDelay", 48000)
            .with("wander_target", vec![centre.x, centre.y, centre.z])
            .with("home_pos", vec![centre.x, centre.y, centre.z])
            .with("home_radius", 16);
        let Ok(trader) = self.summon(mounts::WANDERER, at, nbt) else {
            return;
        };
        let holder = self.entities.mob(trader).uuid.as_u128();
        self.world.trader_clock().chance = 25;
        for _ in 0..2 {
            let Some(pos) = self.caravan_site(crate::entity::mob::block_at(at), 4) else {
                continue;
            };
            let tag = Compound::new()
                .with("DespawnDelay", 47999)
                .with("leash", Compound::new().with("UUID", uuid_words(holder)));
            if let Ok(s) = self.summon("minecraft:trader_llama", pos, tag) {
                mounts::generate(
                    self.entities.mob_mut(s),
                    &mut None,
                    &mut FeatureRandom::new(self.rng.next_u64() as i64),
                );
            }
        }
    }

    fn caravan_site(&mut self, centre: BlockPos, radius: i32) -> Option<[f64; 3]> {
        for _ in 0..10 {
            let mut offset = || self.rng.below((2 * radius) as u32) as i32 - radius;
            let x = centre.x + offset();
            let z = centre.z + offset();
            let chunk = ChunkPos::of_block(BlockPos::new(x, 0, z));
            let Some(column) = self.world.loaded(chunk) else {
                continue;
            };
            let y = column.height(3, (x & 15) as usize, (z & 15) as usize);
            if self.world.has_entity_chunk(chunk)
                && self
                    .world
                    .block(BlockPos::new(x, y - 1, z))
                    .is_spawn_ground()
                && (0..2).all(|dy| {
                    self.world
                        .block(BlockPos::new(x, y + dy, z))
                        .allows_spawn_inside()
                })
            {
                let area = Aabb {
                    min: [x, y, z].map(f64::from),
                    max: [x + 2, y + 3, z + 2].map(f64::from),
                };
                if tags::worldgen_biome::WITHOUT_WANDERING_TRADER_SPAWNS
                    .contains(self.world.biome([x, y, z]))
                    || crate::entity::physics::block_collisions(&self.world, &area)
                        .next()
                        .is_some()
                {
                    return None;
                }
                return Some([f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5]);
            }
        }
        None
    }
}

#[cfg(test)]
#[test]
fn replay_trader_site() {
    let Ok(file) = std::env::var("GLOWBERRY_TRADER_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    assert!(trace.lines().any(|l| l == "site minecraft:short_grass"));
    use crate::game::entity_chunks::tests::{TestWorld, open_game};
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    crate::game::entity_chunks::tests::load(&mut game, ChunkPos { x: 0, z: 0 });
    for x in 0..16 {
        for z in 0..16 {
            game.world
                .set_block(BlockPos::new(x, -60, z), block::SHORT_GRASS);
        }
    }
    let at = game.caravan_site(BlockPos::new(8, -60, 8), 4).unwrap();
    assert_eq!(
        game.world.block(crate::entity::mob::block_at(at)),
        block::SHORT_GRASS
    );
}
