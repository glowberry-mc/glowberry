use std::sync::LazyLock;

use glowberry_anvil::{RuleDef, RuleValue, gamerules::find_rule};
use glowberry_data::{
    Aabb, block,
    property::{Direction, LAYERS},
};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};

use super::{Game, Player, redstone::Present};
use crate::{
    block::{BlockWorld, Effect, HORIZONTAL, Precipitation, flags, relative, snow_rests_on},
    world::chunk::ChunkPos,
};

impl Game {
    pub(super) fn run_random_ticks(&mut self) {
        static SPEED: LazyLock<&RuleDef> =
            LazyLock::new(|| find_rule("minecraft:random_tick_speed").expect("vanilla gamerule"));
        let RuleValue::Int(speed) = self.world.game_rules().get(*SPEED) else {
            unreachable!("integer gamerule");
        };
        if speed <= 0 && !self.world.storm_active() {
            return;
        }

        let radius = i32::from(self.shared.config.simulation_distance.get()).min(8);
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
        for index in 0..self.world.forced.chunks().len() {
            let pos = self.world.forced.chunks()[index];
            if !self.players.iter().any(|player| {
                player.game_mode != GameMode::Spectator && random_ticks_here(player, pos, radius)
            }) {
                self.random_tick_chunk(pos, speed);
            }
        }
    }

    pub(super) fn random_tick_chunk(&mut self, pos: ChunkPos, speed: i32) {
        if self.world.has_weather() && self.world.loaded(pos).is_some() {
            if self.world.storm_active() {
                self.tick_storm(pos);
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
                if crate::block::portal::is_portal(state) {
                    self.tick_portal_spawn(at);
                } else if state.data().takes_random_ticks() {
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
            if self.rng.below(48) == 0 {
                let offset = self.rng.below(256);
                self.precipitate_column(chunk, (offset & 15) as usize, (offset >> 4) as usize);
            }
        }
    }

    /// The exposed fluid or solid block and the space above it can change
    /// independently. Shore ice forms even in clear weather.
    pub(super) fn precipitate_column(&mut self, chunk: ChunkPos, x: usize, z: usize) {
        let y = self.world.loaded(chunk).unwrap().height(2, x, z);
        if y <= self.world.min_y() {
            return;
        }
        let top = BlockPos::new(chunk.x * 16 + x as i32, y, chunk.z * 16 + z as i32);
        let below = relative(top, Direction::Down);
        let state = self.world.block(below);
        let rain = self.world.rain_falling();
        let freeze = state == block::WATER
            && self.world.block_light(below) < 10
            && self.world.precipitation_at_surface(below) == Some(Precipitation::Snow)
            && HORIZONTAL.iter().any(|&face| {
                !self
                    .world
                    .block(relative(below, face))
                    .data()
                    .fluid
                    .is_water()
            });
        if !rain && !freeze {
            return;
        }
        let view = Present {
            entities: &self.entities,
            players: &self.players,
        };
        let mut level =
            BlockWorld::new(&mut self.world, &self.rules, &mut self.changes).with_entities(&view);
        if freeze {
            level.set_block(below, block::ICE, flags::DEFAULT);
        }
        if rain {
            let ground = level.block(below);
            if snow_rests_on(ground) && y < level.max_y() {
                accumulate_snow(&mut level, top);
            }
            if let Some(precipitate) = self.rules.behaviour(ground).precipitation
                && let Some(kind) = level.world().unwrap().precipitation_at_surface(below)
            {
                precipitate(&mut level, below, ground, kind, &mut self.rng);
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }
}

fn accumulate_snow(level: &mut BlockWorld<'_>, top: BlockPos) {
    let state = level.block(top);
    let layers = if state.data().is_air() {
        0
    } else if state.block() == block::SNOW.block() {
        state.get(LAYERS).unwrap()
    } else {
        return;
    };
    let world = level.world().unwrap();
    if layers >= 8
        || i32::from(layers)
            >= world
                .game_rules()
                .get_int("minecraft:max_snow_accumulation_height", 1)
        || world.block_light(top) >= 10
        || world.precipitation_at(top) != Some(Precipitation::Snow)
    {
        return;
    }
    let snow = block::SNOW.with(LAYERS, layers + 1).unwrap();
    if level.set_block(top, snow, flags::DEFAULT) && layers > 0 {
        // The collision surface is one layer lower than the visible snow.
        let [x, y, z] = [top.x, top.y, top.z].map(f64::from);
        let height = y + f64::from(layers) / 8.0;
        level.effects.push(Effect::LiftEntities {
            area: Aabb {
                min: [x, height - 0.125, z],
                max: [x + 1.0, height, z + 1.0],
            },
        });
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
