use std::sync::LazyLock;

use glowberry_anvil::{RuleDef, RuleValue, gamerules::find_rule};
use glowberry_data::{
    Aabb, block,
    property::{Direction, LAYERS},
};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};

use super::{Game, Player};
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

        self.for_each_random_tick_chunk(|game, pos| game.random_tick_chunk(pos, speed));
    }

    fn for_each_random_tick_chunk(&mut self, mut tick: impl FnMut(&mut Self, ChunkPos)) {
        let area = self.player_area();
        let radius = i32::from(area.simulation.min(area.view + 1)).min(8);
        let mut nearby = Vec::new();
        for index in 0..self.players.len() {
            let player = &self.players[index];
            if !ticks_chunks(player) {
                continue;
            }
            let centre = player.view.center;
            if self.players[..index].last().is_some_and(|prev| {
                ticks_chunks(prev)
                    && prev.view.center == centre
                    && prev.position[0] == player.position[0]
                    && prev.position[2] == player.position[2]
            }) {
                continue;
            }
            // Only intersecting view squares can share a chunk. Random ticks can
            // lift players but don't move their view centres. Find overlaps lazily
            // so a crowd at spawn usually needs just one earlier player.
            nearby.clear();
            let mut earlier = (0..index).rev();
            for x in centre.x - radius..=centre.x + radius {
                'chunks: for z in centre.z - radius..=centre.z + radius {
                    let pos = ChunkPos { x, z };
                    if !random_ticks_here(&self.players[index], pos, radius)
                        || nearby
                            .iter()
                            .any(|&i| random_ticks_here(&self.players[i], pos, radius))
                    {
                        continue;
                    }
                    for i in earlier.by_ref() {
                        let player = &self.players[i];
                        let prev = player.view.center;
                        if prev.x.abs_diff(centre.x) > (2 * radius) as u32
                            || prev.z.abs_diff(centre.z) > (2 * radius) as u32
                            || !ticks_chunks(player)
                        {
                            continue;
                        }
                        nearby.push(i);
                        if random_ticks_here(player, pos, radius) {
                            continue 'chunks;
                        }
                    }
                    tick(self, pos);
                }
            }
        }
        for index in 0..self.world.forced.chunks().len() {
            let pos = self.world.forced.chunks()[index];
            if !self
                .players
                .iter()
                .any(|player| ticks_chunks(player) && random_ticks_here(player, pos, radius))
            {
                tick(self, pos);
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
        let mut loaded = self.world.loaded(pos);
        let Some(chunk) = loaded else {
            return;
        };
        let min_y = chunk.min_y();
        let mut sections = chunk.random_block_sections();
        while sections != 0 {
            let section = sections.trailing_zeros() as usize;
            let y = min_y + 16 * section as i32;
            sections &= sections - 1;
            for _ in 0..speed {
                // The low twelve bits are already in section storage order.
                let offset = self.rng.next_u64() as i32 & 0xfff;
                let Some(state) = loaded.and_then(|c| c.random_tick_at(section, offset as usize))
                else {
                    continue;
                };
                let at = BlockPos::new(
                    16 * pos.x + (offset & 15),
                    y + (offset >> 8),
                    16 * pos.z + (offset >> 4 & 15),
                );
                if crate::block::portal::is_portal(state) {
                    self.tick_portal_spawn(at);
                } else {
                    let mut level = blocks!(self);
                    (self.rules.behaviour(state).random_tick)(&mut level, at, state, &mut self.rng);
                    let effects = level.effects;
                    self.apply_effects(effects);
                }
                // Either callback can change the very next sampled group.
                loaded = self.world.loaded(pos);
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
        let mut level = blocks!(self);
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

fn ticks_chunks(player: &Player) -> bool {
    player.game_mode != GameMode::Spectator && !player.body_gone()
}

fn random_ticks_here(player: &Player, pos: ChunkPos, radius: i32) -> bool {
    let [x, _, z] = player.position;
    let centre = player.view.center;
    pos.x.abs_diff(centre.x) <= radius as u32
        && pos.z.abs_diff(centre.z) <= radius as u32
        && (x - f64::from(pos.x * 16 + 8)).powi(2) + (z - f64::from(pos.z * 16 + 8)).powi(2)
            < 128.0_f64.powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::entity_chunks::tests::{TestWorld, join_probe, open_game},
        rng::Rng,
    };

    #[test]
    fn vanished_body_stops_random_ticks_without_masking_a_neighbour() {
        let (_dir, mut game, _alice) = crate::game::tests::joined_game();
        game.acknowledge_spawn(0);
        let start = game.players[0].position;
        let chunks = |game: &mut Game| {
            let mut chunks = Vec::new();
            game.for_each_random_tick_chunk(|_, pos| chunks.push(pos));
            chunks
        };
        game.kill(0);
        for _ in 0..19 {
            game.tick_player_effects(0);
        }
        let before = chunks(&mut game);
        assert!(!before.is_empty());
        game.tick_player_effects(0);
        assert!(chunks(&mut game).is_empty());
        let _other = join_probe(&mut game, start);
        game.players[1].view.center = game.players[0].view.center;
        assert_eq!(chunks(&mut game), before);
    }

    #[test]
    fn tick_groups_match_world_reads_through_portal_rolls_and_growth() {
        use glowberry_data::property::AGE;

        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        let chunk = ChunkPos { x: -2, z: 3 };
        let portal = BlockPos::new(-31, -45, 55);
        let cane = BlockPos::new(-18, 70, 50);
        let mut run = |seed, speed, plain: bool| {
            game.world.add_test_chunk(chunk, 0);
            // Air below the portal prevents a spawn. The new cane tip can
            // itself be sampled in a previously empty group on this turn.
            game.world.set_block(portal, block::NETHER_PORTAL);
            game.world.set_block(cane.offset([0, -1, 0]), block::DIRT);
            game.world.set_block(cane.offset([1, -1, 0]), block::WATER);
            game.world
                .set_block(cane, block::SUGAR_CANE.with(AGE, 15).unwrap());
            game.rng = Rng::seeded(seed);
            if plain {
                game.tick_precipitation(chunk, speed);
                for y in [portal.y & !15, cane.y & !15] {
                    let origin = BlockPos::new(chunk.x * 16, y, chunk.z * 16);
                    for _ in 0..speed {
                        let bits = game.rng.next_u64() as i32;
                        let at = origin.offset([bits & 15, bits >> 8 & 15, bits >> 4 & 15]);
                        let state = game.world.block(at);
                        if crate::block::portal::is_portal(state) {
                            game.tick_portal_spawn(at);
                        } else if state.data().takes_random_ticks() {
                            let mut level = blocks!(game);
                            (game.rules.behaviour(state).random_tick)(
                                &mut level,
                                at,
                                state,
                                &mut game.rng,
                            );
                            let effects = level.effects;
                            game.apply_effects(effects);
                        }
                    }
                }
            } else {
                game.random_tick_chunk(chunk, speed);
            }
            let column = [0, 1, 2].map(|dy| game.world.block(cane.offset([0, dy, 0])));
            (column, game.rng.next_u64())
        };
        crate::checks::compare(
            0..4,
            |rng| vec![(rng.next_u64(), 3), (rng.next_u64(), 32_768)],
            |_| Vec::new(),
            |cases| {
                for &(seed, speed) in cases {
                    assert_eq!(run(seed, speed, false), run(seed, speed, true));
                }
                Ok(())
            },
        );
    }

    /// Where a player stands, in chunks and blocks past one, and whether it
    /// only watches.
    type Spot = ([i32; 2], [i32; 2], bool);

    /// The plain rule: each player in turn ticks whatever nobody before it did.
    fn plainly(game: &Game, radius: i32) -> Vec<ChunkPos> {
        let mut chunks = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for player in &game.players {
            let centre = player.view.center;
            for x in centre.x - radius..=centre.x + radius {
                for z in centre.z - radius..=centre.z + radius {
                    let pos = ChunkPos { x, z };
                    if ticks_chunks(player)
                        && random_ticks_here(player, pos, radius)
                        && seen.insert(pos)
                    {
                        chunks.push(pos);
                    }
                }
            }
        }
        for &pos in game.world.forced.chunks() {
            if seen.insert(pos) {
                chunks.push(pos);
            }
        }
        chunks
    }

    #[test]
    fn chunks_tick_in_the_plain_order_wherever_players_stand() {
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        let _probes: Vec<_> = (0..12)
            .map(|_| join_probe(&mut game, [0.5, 64., 0.5]))
            .collect();
        for x in [0, 60] {
            game.world.forced.set(ChunkPos { x, z: 0 }, true);
        }
        let draw = |rng: &mut Rng| -> Vec<Spot> {
            // Crowded at spawn, overlapping or mostly out of each other's sight.
            let spread = [2, 20, 60][rng.below(3) as usize];
            (0..=rng.below(12))
                .map(|_| {
                    (
                        [0; 2].map(|_| rng.below(spread) as i32 - spread as i32 / 2),
                        // Some have stepped out of the chunk their view is centred on.
                        [0; 2].map(|_| rng.below(3) as i32 * 8),
                        rng.below(6) == 0,
                    )
                })
                .collect()
        };
        crate::checks::compare(
            0..150,
            draw,
            |_| Vec::new(),
            |spots| {
                for (index, player) in game.players.iter_mut().enumerate() {
                    player.game_mode = GameMode::Spectator;
                    if let Some(&([x, z], past, watching)) = spots.get(index) {
                        player.view.center = ChunkPos { x, z };
                        player.position[0] = f64::from(x * 16 + past[0]);
                        player.position[2] = f64::from(z * 16 + past[1]);
                        if !watching {
                            player.game_mode = GameMode::Survival;
                        }
                    }
                }
                for radius in [4, 8] {
                    game.shared.config.simulation_distance.set(radius as u8);
                    let mut ours = Vec::new();
                    game.for_each_random_tick_chunk(|_, pos| ours.push(pos));
                    let plain = plainly(&game, radius);
                    if ours != plain {
                        let at = ours.iter().zip(&plain).position(|(a, b)| a != b);
                        return Err(format!("radius {radius}: they part at {at:?}"));
                    }
                }
                Ok(())
            },
        );
    }
}
