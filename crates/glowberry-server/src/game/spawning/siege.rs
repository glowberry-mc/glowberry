//! A midnight roll belongs to the overworld. It can wait for a player
//! to enter a village, but an attack already under way stays where it began.
use super::*;
use crate::{entity::mob::block_at, game::raids, world::Dimension};
use glowberry_data::EntityTypeId;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Siege {
    Idle,
    Seeking,
    Attacking { centre: [i32; 2], ticks: u8 },
}

impl Game {
    pub(super) fn try_siege(&mut self) {
        if self.dimension() != Dimension::Overworld {
            return;
        }
        let midnight = self.world.day_time().rem_euclid(24000) == 18000;
        if !midnight && self.spawning.siege == Siege::Idle {
            return;
        }
        if !self.world.spawn_monsters()
            || self.world.difficulty() == Difficulty::Peaceful
            || self.world.sky_darken() < 4
        {
            self.spawning.siege = Siege::Idle;
            return;
        }
        if midnight {
            self.spawning.siege = if self.spawning.random.below(10) == 0 {
                Siege::Seeking
            } else {
                Siege::Idle
            };
        }
        // Spend the turn even if the village or its chunks have gone.
        let centre = match self.spawning.siege {
            Siege::Idle => return,
            Siege::Seeking => None,
            Siege::Attacking { centre, ticks } => {
                self.spawning.siege = if ticks == 1 {
                    Siege::Idle
                } else {
                    Siege::Attacking {
                        centre,
                        ticks: ticks - 1,
                    }
                };
                if ticks % 3 != 0 {
                    return;
                }
                Some(centre)
            }
        };
        let lookup =
            |name| EntityTypeId::from_name(name).and_then(|id| self.world.mob_registry().get(id));
        let (Some(villager), Some(ty)) = (lookup("minecraft:villager"), lookup("minecraft:zombie"))
        else {
            return;
        };
        let plot = Plot {
            game: self,
            villager,
            ty,
        };
        let mut random = self.spawning.random.clone();
        let chosen = centre.or_else(|| plot.start(&mut random));
        let at = chosen.and_then(|c| plot.place(c, &mut random));
        self.spawning.random = random;
        if centre.is_none()
            && let Some(centre) = chosen
        {
            self.spawning.siege = Siege::Attacking { centre, ticks: 59 };
        }
        if let Some(at) = at {
            self.spawn_single(ty, at, 0., Origin::Siege);
        }
    }
}

struct Plot<'a> {
    game: &'a Game,
    villager: RegisteredMob,
    ty: RegisteredMob,
}

impl Plot<'_> {
    fn village(&self, pos: BlockPos) -> bool {
        let section = [pos.x >> 4, pos.y >> 4, pos.z >> 4];
        self.game
            .entities
            .of_type(self.villager)
            .flat_map(|(slot, _)| self.game.held_sites(slot))
            .chain(self.game.world.claims.sites())
            .any(|site| raids::covers(site, section))
    }

    fn start(&self, random: &mut CarverRandom) -> Option<[i32; 2]> {
        for player in &self.game.players {
            let p = block_at(player.position);
            if player.game_mode == GameMode::Spectator
                || player.credits_pending
                || !self.village(p)
                || tags::worldgen_biome::WITHOUT_ZOMBIE_SIEGES
                    .contains(self.game.world.biome([p.x, p.y, p.z]))
            {
                continue;
            }
            for _ in 0..10 {
                let (sin, cos) = (random.next_f32() * std::f32::consts::TAU).sin_cos();
                let centre = [
                    p.x + (32. * cos).floor() as i32,
                    p.z + (32. * sin).floor() as i32,
                ];
                // The initial successful search only chooses the neighbourhood.
                if self.place(centre, random).is_some() {
                    return Some(centre);
                }
            }
        }
        None
    }

    fn place(&self, [cx, cz]: [i32; 2], random: &mut CarverRandom) -> Option<[f64; 3]> {
        for _ in 0..10 {
            let x = cx + random.below(16) - 8;
            let z = cz + random.below(16) - 8;
            let column = ChunkPos {
                x: x >> 4,
                z: z >> 4,
            };
            if self
                .game
                .entity_chunks
                .get(&column)
                .is_some_and(EntityChunkState::failed)
            {
                continue;
            }
            if self.game.world.failed_to_load(column) {
                continue;
            }
            let Some(chunk) = self.game.world.loaded(column) else {
                continue;
            };
            let y = chunk.height(2, (x & 15) as usize, (z & 15) as usize);
            let at = BlockPos::new(x, y, z);
            if self.village(at)
                && monster_light(
                    self.game.world.sky_light(at),
                    || self.game.world.block_light(at),
                    current_shade(&self.game.world),
                    random,
                    monster_light_rule(Dimension::Overworld),
                )
                && self
                    .ty
                    .has_spawn_ground(self.game.world.block(BlockPos::new(x, y - 1, z)))
            {
                return Some([x as f64 + 0.5, y as f64, z as f64 + 0.5]);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::mob::villager::Place;
    use crate::game::entity_chunks::tests::{TestWorld, join_probe, load};
    use glowberry_anvil::gamerules::{RuleValue, find_rule};

    fn plot() -> (Game, TestWorld) {
        let (mut game, dir) = super::super::tests::flat_game();
        for x in -3..=3 {
            for z in -3..=3 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        game.world.set_difficulty(Difficulty::Normal);
        join_probe(&mut game, [8.5, -60., 8.5]);
        game.players[0].game_mode = GameMode::Creative;
        (game, dir)
    }

    fn homes(game: &mut Game, radius: i32) {
        for x in -radius..=radius {
            for z in -radius..=radius {
                let pos = BlockPos::new(8 + x * 16, -60, 8 + z * 16);
                let id = game.next_entity_id;
                game.summon(
                    "minecraft:villager",
                    [pos.x as f64, -60., pos.z as f64],
                    Default::default(),
                )
                .unwrap();
                let slot = game.entities.by_id(id).unwrap();
                game.entities
                    .mob_mut(slot)
                    .villager_mut()
                    .unwrap()
                    .memories
                    .home = Some(Place { dimension: 0, pos });
            }
        }
    }

    fn step(game: &mut Game, time: i64, seed: i64) -> Option<[f64; 3]> {
        game.world.set_day_time(time);
        game.world.settle_sky();
        game.spawning.random.reseed(seed);
        let id = game.next_entity_id;
        game.try_siege();
        game.entities.by_id(id).map(|s| {
            let mob = game.entities.mob(s);
            assert_eq!(mob.type_id.name(), "minecraft:zombie");
            mob.pos
        })
    }

    #[test]
    fn siege_wave_and_late_viewer() {
        let (mut game, _dir) = plot();
        homes(&mut game, 2);

        let mut actual = Vec::new();
        for i in 0..84 {
            if let Some(pos) = step(&mut game, 18000 + i, 0) {
                let slot = game.entities.by_id(game.next_entity_id - 1).unwrap();
                let yaw = game.entities.mob(slot).yaw;
                assert_eq!(yaw, if i == 0 { 0.49919128 } else { 98.98343 });
                actual.push((i, pos));
            }
        }
        let expected: Vec<_> = (0..60)
            .step_by(3)
            .map(|i| {
                (
                    i,
                    if i == 0 {
                        [24.5, -60., -12.5]
                    } else {
                        [23.5, -60., -26.5]
                    },
                )
            })
            .collect();
        assert_eq!(actual, expected);
        if let Some(path) = std::env::var_os("GLOWBERRY_SIEGE_TRACE") {
            let trace = std::fs::read_to_string(path).unwrap();
            let recorded: Vec<_> = trace
                .split_once("wave steady\n")
                .unwrap()
                .1
                .lines()
                .take_while(|l| l.starts_with("spawn "))
                .map(|line| {
                    let mut it = line.split_whitespace().skip(1);
                    (
                        it.next().unwrap().parse::<i64>().unwrap(),
                        std::array::from_fn(|_| it.next().unwrap().parse::<f64>().unwrap()),
                    )
                })
                .collect();
            assert_eq!(actual, recorded);
        }
        let _viewer = join_probe(&mut game, [8., -60., -20.]);
        for (_, [x, _, z]) in actual {
            game.players[1]
                .chunks
                .sent
                .insert(ChunkPos::containing(x, z));
        }
        for (x, count) in [(8., 20), (500., 0), (8., 20)] {
            game.players[1].position[0] = x;
            game.sync_entities();
            let tracked = game
                .entities
                .mob_slots()
                .filter(|&s| {
                    let m = game.entities.mob(s);
                    m.type_id.name() == "minecraft:zombie"
                        && game.players[1].tracking.contains(&m.id)
                })
                .count();
            assert_eq!(tracked, count);
        }
    }

    #[test]
    fn siege_waits_for_a_village_and_stops_at_dawn() {
        let (mut game, _dir) = plot();
        assert!(step(&mut game, 17999, 0).is_none());
        assert!(step(&mut game, 18000, 0).is_none());
        homes(&mut game, 2);
        assert_eq!(step(&mut game, 18020, 0), Some([0.5, -60., -25.5]));
        step(&mut game, 6000, 0);
        for t in 18001..18010 {
            assert!(step(&mut game, t, 0).is_none());
        }
        let biomes = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let origin = ChunkPos { x: 0, z: 0 };
        game.world.fill_test_biome(
            origin,
            biomes.id_of("minecraft:mushroom_fields").unwrap() as u16,
        );
        assert!(step(&mut game, 18000, 0).is_none());
        game.world
            .fill_test_biome(origin, biomes.id_of("minecraft:plains").unwrap() as u16);
        game.players[0].game_mode = GameMode::Spectator;
        assert!(step(&mut game, 18000, 0).is_none());
        game.players[0].game_mode = GameMode::Creative;
        game.world.set_difficulty(Difficulty::Peaceful);
        assert!(step(&mut game, 18000, 0).is_none());
        game.world.set_difficulty(Difficulty::Normal);
        game.world
            .set_game_rule(find_rule("spawn_monsters").unwrap(), RuleValue::Bool(false));
        assert!(step(&mut game, 18000, 0).is_none());
        game.world
            .set_game_rule(find_rule("spawn_monsters").unwrap(), RuleValue::Bool(true));
        assert!(step(&mut game, 18000, 0).is_some());
    }

    #[test]
    fn siege_one_claim_matches_midnight_sample() {
        let (mut game, _dir) = plot();
        homes(&mut game, 0);
        let hits = (0..4096)
            .filter(|&seed| {
                step(&mut game, 6000, 0);
                step(&mut game, 18000, seed).is_some()
            })
            .count();
        assert_eq!(hits, 201);
    }

    #[test]
    fn siege_restart_keeps_only_the_zombies() {
        use crate::game::entity_chunks::tests::open_game_with_mobs;
        let (mut game, dir) = plot();
        homes(&mut game, 2);
        game.world.set_day_time(18000);
        game.world.settle_sky();
        game.spawning.phantom_wait = 20;
        game.spawning.random.reseed(0);
        let mobs = find_rule("spawn_mobs").unwrap();
        game.world.set_game_rule(mobs, RuleValue::Bool(false));
        let id = game.next_entity_id;
        game.spawn_natural_mobs();
        assert_eq!(game.next_entity_id, id);
        game.world.set_game_rule(mobs, RuleValue::Bool(true));
        game.spawn_natural_mobs();
        let first = game.entities.by_id(id).expect("midnight spawn");
        let mob = game.entities.mob(first);
        assert_eq!(mob.pos, [24.5, -60., -12.5]);
        let uuid = mob.uuid;
        for i in 1..10 {
            step(&mut game, 18000 + i, 0);
        }
        game.save_and_flush();
        game.world.shutdown();
        let mut game =
            open_game_with_mobs(&dir.0, crate::entity::mob::MobRegistry::vanilla(), false);
        load(&mut game, ChunkPos { x: 1, z: -1 });
        assert!(
            game.entities
                .mob_slots()
                .any(|s| game.entities.mob(s).uuid == uuid)
        );
        join_probe(&mut game, [8.5, -60., 8.5]);
        homes(&mut game, 2);
        for t in 18010..18070 {
            assert!(step(&mut game, t, 0).is_none());
        }
    }
}
