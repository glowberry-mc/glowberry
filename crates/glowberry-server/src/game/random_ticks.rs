use std::sync::LazyLock;

use glowberry_anvil::{RuleDef, RuleValue, gamerules::find_rule};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};

use super::{Game, Player, redstone::Present};
use crate::{block::BlockWorld, world::chunk::ChunkPos};

impl Game {
    pub(super) fn run_random_ticks(&mut self) {
        static SPEED: LazyLock<&RuleDef> =
            LazyLock::new(|| find_rule("minecraft:random_tick_speed").expect("vanilla gamerule"));
        let RuleValue::Int(speed) = self.world.game_rules().get(*SPEED) else {
            unreachable!("integer gamerule");
        };
        if speed <= 0 && !self.world.is_thundering() {
            return;
        }

        let radius = i32::from(self.shared.config.simulation_distance).min(8);
        for index in 0..self.players.len() {
            if self.players[index].game_mode == GameMode::Spectator {
                continue;
            }
            let centre = self.players[index].view.center;
            for x in centre.x - radius..=centre.x + radius {
                for z in centre.z - radius..=centre.z + radius {
                    let pos = ChunkPos { x, z };
                    if random_ticks_here(&self.players[index], pos, radius)
                        && !self.players[..index]
                            .iter()
                            .any(|player| random_ticks_here(player, pos, radius))
                    {
                        self.random_tick_chunk(pos, speed);
                    }
                }
            }
        }
    }

    pub(super) fn random_tick_chunk(&mut self, pos: ChunkPos, speed: i32) {
        if self.world.is_raining()
            && let Some(chunk) = self.world.loaded(pos)
        {
            if self.world.is_thundering() && self.rng.below(100_000) == 0 {
                let (x, z) = (self.rng.below(16), self.rng.below(16));
                let y = chunk.height(2, x as usize, z as usize);
                let at = BlockPos::new(pos.x * 16 + x as i32, y, pos.z * 16 + z as i32);
                if self.world.precipitation_at_surface(at)
                    == Some(crate::block::Precipitation::Rain)
                {
                    self.strike(at);
                }
            }
            self.tick_precipitation(pos, speed);
        }
        if speed <= 0 {
            return;
        }
        let Some(chunk) = self.world.loaded(pos) else {
            return;
        };
        let min_y = chunk.min_y();
        let mut sections = chunk.random_block_sections();
        while sections != 0 {
            let y = min_y + 16 * sections.trailing_zeros() as i32;
            sections &= sections - 1;
            for _ in 0..speed {
                let offset = self.rng.next_u64() as i32;
                let at = BlockPos::new(
                    16 * pos.x + (offset & 15),
                    y + (offset >> 8 & 15),
                    16 * pos.z + (offset >> 4 & 15),
                );
                let state = self.world.block(at);
                if state.data().takes_random_ticks() {
                    let view = Present {
                        players: &self.players,
                        entities: &self.entities,
                    };
                    let mut level =
                        BlockWorld::new(&mut self.world, &self.rules, &mut self.changes)
                            .with_entities(&view);
                    (self.rules.behaviour(state).random_tick)(&mut level, at, state, &mut self.rng);
                    let effects = level.effects;
                    self.apply_effects(effects);
                }
            }
        }
    }

    fn tick_precipitation(&mut self, chunk: ChunkPos, speed: i32) {
        for _ in 0..speed {
            if self.rng.below(48) != 0 {
                continue;
            }
            let offset = self.rng.below(256);
            let (x, z) = ((offset & 15) as usize, (offset >> 4) as usize);
            let y = self.world.loaded(chunk).unwrap().height(2, x, z) - 1;
            let pos = BlockPos::new(chunk.x * 16 + x as i32, y, chunk.z * 16 + z as i32);
            let state = self.world.block(pos);
            if let Some(precipitate) = self.rules.behaviour(state).precipitation
                && let Some(precipitation) = self.world.precipitation_at_surface(pos)
            {
                let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                precipitate(&mut level, pos, state, precipitation, &mut self.rng);
                let effects = level.effects;
                self.apply_effects(effects);
            }
        }
    }
}

fn random_ticks_here(player: &Player, pos: ChunkPos, radius: i32) -> bool {
    let [x, _, z] = player.position;
    let centre = player.view.center;
    player.game_mode != GameMode::Spectator
        && pos.x.abs_diff(centre.x) <= radius as u32
        && pos.z.abs_diff(centre.z) <= radius as u32
        && (x - f64::from(pos.x * 16 + 8)).powi(2) + (z - f64::from(pos.z * 16 + 8)).powi(2)
            < 128.0_f64.powi(2)
}
