//! Damage calls use the species' placement rules, without pack caps or
//! the normal exclusion around spawn. Positions are block corners.
use super::{Game, LightDraws, Origin, SpawnWorld, current_shade, mob_obstructs};
use crate::{
    entity::{Slot, attributes::Change, mob::Mob, physics},
    game::{HitSource, effects::Living, mobs::distance_squared},
    world::chunk::ChunkPos,
};
use glowberry_anvil::Difficulty;
use glowberry_protocol::packets::{
    block::BlockPos,
    play::{AttributeModifier, GameMode},
};

const CHANCE: &str = "minecraft:spawn_reinforcements";

fn sites(origin: [f64; 3], rng: &mut impl LightDraws) -> impl Iterator<Item = BlockPos> {
    let base = origin.map(|v| v.floor() as i32);
    (0..50).map(move |_| {
        let [x, y, z] = base.map(|v| v + rng.between(7, 40) * rng.between(-1, 1));
        BlockPos::new(x, y, z)
    })
}

fn charge(mob: &mut Mob, id: &'static str, mut amount: f64) {
    let old = mob
        .saved_attribute(CHANCE, 0.)
        .1
        .find(|m| m.id == id)
        .map(|m| m.amount);
    if let Some(previous) = old {
        amount += previous;
        mob.change_attribute(CHANCE, Change::Remove(id));
    }
    mob.change_attribute(
        CHANCE,
        Change::Add(AttributeModifier {
            id,
            amount,
            operation: 0,
        }),
    );
}

impl Game {
    pub(crate) fn hurt_reinforcing_mob(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        if !self.apply_mob_hit(slot, amount, source, attack, looting, bypass) {
            return false;
        }
        if self.world.difficulty() == Difficulty::Hard {
            self.call_reinforcement(slot, attack.cause.map(|(id, _)| id));
        }
        true
    }

    fn call_reinforcement(&mut self, slot: Slot, attacker: Option<i32>) {
        let caller = self.entities.mob(slot);
        let Some(target) = Some(caller.goal_target).filter(|&id| id != 0).or(attacker) else {
            return;
        };
        let player = self.players.iter().find(|p| p.entity_id == target);
        if player.is_none()
            && !self
                .entities
                .by_id(target)
                .is_some_and(|s| s.is_mob() || s.pool() == crate::entity::STANDS)
        {
            return;
        }
        let rules = self.world.game_rules();
        let chance = Living::Mob(slot)
            .attribute(self, CHANCE)
            .unwrap_or_default();
        if f64::from(self.rng.next_f32()) >= chance
            || !rules.get_bool("minecraft:spawn_mobs", true)
            || !rules.get_bool("minecraft:spawn_monsters", true)
        {
            return;
        }
        let Some(ty) = self.world.mob_registry().get(caller.type_id) else {
            return;
        };
        let origin = caller.pos;
        let target = if player
            .is_some_and(|p| matches!(p.game_mode, GameMode::Creative | GameMode::Spectator))
        {
            0
        } else {
            target
        };
        let world = SpawnWorld {
            terrain: &self.world,
            entities: &mut self.entities,
            next_id: &mut self.next_entity_id,
            entity_chunks: &self.entity_chunks,
        };
        let spot = world.reinforcement_site(
            ty,
            &self.players,
            sites(origin, &mut self.rng),
            &mut self.spawning.random,
        );
        if let Some(at) = spot {
            let ally = self.spawn_single(ty, at, 0., Origin::Reinforcement);
            self.entities.mob_mut(ally).goal_target = target;
            charge(
                self.entities.mob_mut(slot),
                "minecraft:reinforcement_caller_charge",
                -0.05,
            );
            charge(
                self.entities.mob_mut(ally),
                "minecraft:reinforcement_callee_charge",
                f64::from(-0.05_f32),
            );
        }
    }
}

impl SpawnWorld<'_> {
    fn reinforcement_site(
        &self,
        ty: super::RegisteredMob,
        players: &[super::Player],
        mut candidates: impl Iterator<Item = BlockPos>,
        random: &mut super::CarverRandom,
    ) -> Option<[f64; 3]> {
        let kind = ty.natural_spawn()?;
        let shade = current_shade(self.terrain);
        candidates.find_map(|pos| {
            if !self.can_spawn_in(ChunkPos::of_block(pos))
                || !self.ground_allows(pos, ty, kind, shade, random)
            {
                return None;
            }
            let at = [pos.x, pos.y, pos.z].map(f64::from);
            let area = ty.initial_box(at);
            if players.iter().any(|p| {
                p.game_mode != GameMode::Spectator
                    && !p.credits_pending
                    && distance_squared(p.position, at) < 49.
            }) || !physics::is_open(self.terrain, &area)
                || mob_obstructs(self.entities, &area)
            {
                return None;
            }
            Some(at)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{
        entity_chunks::tests::{join_probe, load},
        spawning::{CarverRandom, tests::flat_game},
    };

    #[test]
    fn reinforcements_match_vanilla() {
        let (mut game, _dir) = flat_game();
        for x in -3..=2 {
            for z in -3..=2 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        let origin = [0.5, -60., 0.5];
        let _packets = join_probe(&mut game, [2., -60., 0.]);
        game.players[0].game_mode = GameMode::Survival;
        game.world.set_day_time(18000);
        game.world.set_difficulty(Difficulty::Hard);
        let caller = game
            .summon("minecraft:zombie", origin, Default::default())
            .unwrap();
        game.entities.mob_mut(caller).set_attribute(CHANCE, 1.);
        let ty = game
            .world
            .mob_registry()
            .get(game.entities.mob(caller).type_id)
            .unwrap();
        let world = SpawnWorld {
            terrain: &game.world,
            entities: &mut game.entities,
            next_id: &mut game.next_entity_id,
            entity_chunks: &game.entity_chunks,
        };
        let find = |seed| {
            let mut rng = CarverRandom::new(seed);
            // The initial hit takes two pitch draws, then the chance roll.
            for _ in 0..3 {
                rng.next_f32();
            }
            world.reinforcement_site(
                ty,
                &game.players,
                sites(origin, &mut rng),
                &mut CarverRandom::new(seed),
            )
        };
        assert_eq!(find(13), Some([39., -60., 0.]));
        if let Ok(path) = std::env::var("GLOWBERRY_REINFORCEMENTS") {
            let trace = std::fs::read_to_string(path).unwrap();
            let mut points = trace
                .lines()
                .filter_map(|row| row.strip_prefix("point "))
                .peekable();
            for i in 0..512 {
                let seed = 7919 * i + 13;
                let expected = points
                    .next_if(|line| line.starts_with(&format!("{seed} ")))
                    .map(|line| {
                        let values: Vec<f64> = line
                            .split_whitespace()
                            .skip(1)
                            .map(|v| v.parse().unwrap())
                            .collect();
                        [values[0], values[1] - 160., values[2]]
                    });
                assert_eq!(find(seed), expected, "seed {seed}");
            }
            assert!(points.next().is_none());
        }

        let attacker = Some((game.players[0].entity_id, game.players[0].position));
        game.rng = crate::rng::Rng::seeded(13);
        game.spawning.random.reseed(13);
        assert!(game.damage_mob(caller, 1., "minecraft:player_attack", attacker, 0, false));
        let ally = game
            .entities
            .mob_slots()
            .find(|&s| s != caller && game.entities.mob(s).type_id == ty.id())
            .unwrap();
        assert_eq!(
            game.entities.mob(ally).goal_target,
            game.players[0].entity_id
        );
        let newcomer = game.entities.mob(ally);
        let mut individual =
            glowberry_features::random::FeatureRandom::new(newcomer.uuid.as_u128() as i64);
        assert_eq!(newcomer.yaw, individual.next_f32() * 360.);
        assert_eq!(newcomer.head_yaw, newcomer.yaw);
        assert_eq!(game.entities.mob(caller).attribute(CHANCE, 0.), 0.95);
        assert_eq!(
            game.entities
                .mob(ally)
                .saved_attribute(CHANCE, 0.)
                .1
                .find(|m| m.id == "minecraft:reinforcement_callee_charge")
                .unwrap()
                .amount,
            f64::from(-0.05_f32)
        );
        game.tick();
        game.shutdown();
    }
}
