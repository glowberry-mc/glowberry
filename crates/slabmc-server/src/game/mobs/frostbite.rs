use slabmc_data::tags;
use slabmc_protocol::{encode, packets::play};

use super::{Game, Pursuit, Slot, Target, distance_squared};
use crate::{
    block::BlockWorld,
    entity::{
        arrow::Pickup,
        mob::{
            block_at,
            vanilla::{frostbite, zombie},
        },
        physics, projectile,
    },
    game::projectiles::Shot,
    vitals::Difficulty,
};

impl Game {
    pub(super) fn frostbite_attack(&mut self, slot: Slot, index: usize, visible: bool) -> Target {
        let player = &self.players[index];
        let feet = player.position;
        let eyes = player.actor().eye_position()[1];
        let mob = self.entities.mob(slot);
        let melee = mob.ty.hostile.as_ref().unwrap().melee.as_ref().unwrap();
        let weapon = mob.equipment("mainhand");
        let distance = distance_squared(mob.pos, feet);
        let was_throwing = mob.state[4] & frostbite::THROWING != 0;
        let switch_distance = if was_throwing { 9.0 } else { 25.0 };
        let reachable = super::hostile::melee_reach(mob.bbox(), player.hitbox(), melee.reach);
        let throws = weapon.item().name() == crate::entity::fireball::ICE_NAME
            && distance <= 16.0 * 16.0
            && (distance >= switch_distance || !reachable && mob.partial_path_to(block_at(feet)));
        let mut memory = mob.goals.hostile();
        let mob = self.entities.mob_mut(slot);
        if throws != was_throwing {
            mob.state[4] ^= frostbite::THROWING;
            memory.attack_cooldown = 0;
            memory.melee_ticks = 0;
        }
        if !throws {
            return self.melee_goal(slot, index, melee, memory, Some(visible));
        }

        let difficulty = self.world.difficulty();
        let [min, max] = match difficulty {
            Difficulty::Easy => [60.0, 60.0],
            Difficulty::Hard => [15.0, 30.0],
            _ => [20.0, 40.0],
        };
        let ratio = (distance.sqrt() / 16.0) as f32;
        let interval = (min + ratio * (max - min)) as u8;
        let release = memory.attack_cooldown == 1 && visible;
        memory.attack_cooldown = match memory.attack_cooldown {
            0 => interval,
            1 if visible => interval,
            ticks => ticks - 1,
        };
        mob.goals.set_hostile(memory);
        mob.set_aggressive(true);
        let position = [
            mob.pos[0],
            mob.pos[1] + mob.dimensions()[2] - f64::from(0.1_f32),
            mob.pos[2],
        ];
        let origin = mob.pos;
        let silent = mob.flags.silent();
        let owner = (mob.id, mob.uuid.as_u128());
        if release {
            let direction = [
                feet[0] - position[0],
                feet[1] + (player.hitbox().max[1] - feet[1]) / 3.0 - position[1]
                    + (feet[0] - position[0]).hypot(feet[2] - position[2]) * 0.12,
                feet[2] - position[2],
            ];
            self.launch_projectile(
                &projectile::ICE_BALL,
                Shot {
                    owner,
                    position,
                    direction,
                    inherited: [0.0; 3],
                    speed: 1.6,
                    spread: f32::from(14 - difficulty as u8 * 4),
                    base_damage: 0.0,
                    critical: false,
                    pickup: Pickup::Disallowed,
                    ammunition: weapon.with_count(1),
                    weapon,
                },
            );
            let swing = encode(&play::HandSwing {
                entity_id: owner.0,
                hand: slabmc_protocol::packets::block::Hand::Main,
            });
            self.broadcast_entity(owner.0, swing);
            if !silent {
                let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
                self.entity_sound("minecraft:entity.frostbite.throw", origin, 1.0, pitch);
            }
        }
        Target {
            feet,
            eyes: Some(eyes),
            pursuit: Some(Pursuit::Melee),
        }
    }

    pub(super) fn tick_ice_conversion(&mut self, slot: Slot, powder: bool) -> bool {
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0.0 {
            return false;
        }
        let (exposure, afflicted, target, event) = match mob.type_id.name() {
            "minecraft:zombie" => (
                zombie::FREEZING_EXPOSURE,
                powder && !mob.freeze_immune_wearables(),
                frostbite::NAME,
                1056,
            ),
            frostbite::NAME => (
                zombie::DROWNING_EXPOSURE,
                physics::in_water(
                    &self.world,
                    [mob.pos[0], mob.pos[1] + mob.dimensions()[2], mob.pos[2]],
                ),
                "minecraft:zombie",
                1057,
            ),
            _ => return false,
        };
        if !zombie::tick_conversion(self.entities.mob_mut(slot), exposure, afflicted) {
            return false;
        }
        let (position, silent) = self.convert_mob(slot, target, false);
        if !silent {
            let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
            level.level_event(None, event, block_at(position), 0);
            let effects = level.effects;
            self.apply_effects(effects);
        }
        true
    }

    pub(super) fn frostbite_pickup(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let preferred = tags::item::FROSTBITE_PREFERRED_WEAPONS;
        let held = mob.equipment("mainhand");
        if mob.health <= 0.0
            || mob.no_ai
            || preferred.contains(held.item().0)
            || !frostbite::picks_up_loot(mob)
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        let mut bounds = mob.bbox();
        for axis in [0, 2] {
            bounds.min[axis] -= 1.0;
            bounds.max[axis] += 1.0;
        }
        let Some(item) = self.entities.items_in(&bounds).into_iter().find(|&item| {
            let item = self.entities.item(item);
            item.pickup_delay == 0 && preferred.contains(item.stack.item().0)
        }) else {
            return;
        };
        let stack = self.entities.item(item).stack.clone();
        let drop_old = !held.is_empty()
            && (self.rng.next_f32() - 0.1).max(0.0) < mob.equipment_drop_chance("mainhand");
        let at = mob.pos;
        let mob = self.entities.mob_mut(slot);
        let extra = std::sync::Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
        for name in ["equipment", "drop_chances"] {
            if extra.compound(name).is_none() {
                extra.insert(name, slabmc_nbt::Compound::new());
            }
        }
        extra
            .compound_mut("equipment")
            .unwrap()
            .insert("mainhand", stack.to_nbt(|_| {}).unwrap());
        extra
            .compound_mut("drop_chances")
            .unwrap()
            .insert("mainhand", 2.0_f32);
        extra.insert("PersistenceRequired", true);
        let id = mob.id;
        let item = self.entities.item_mut(item);
        item.removed = true;
        let item_id = item.id;
        self.broadcast_entity(
            item_id,
            encode(&play::TakeItemEntity {
                item_entity_id: item_id,
                collector_entity_id: id,
                amount: stack.count(),
            }),
        );
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(0, stack)],
            }),
        );
        if drop_old {
            self.mob_drop(at, held);
        }
    }
}

#[cfg(test)]
mod tests {
    use slabmc_data::block;
    use slabmc_nbt::{Compound, Tag};
    use slabmc_protocol::packets::{block::BlockPos, play::GameMode};
    use uuid::Uuid;

    use super::*;
    use crate::{
        effects::{Effect, EffectId},
        entity::{ICE_BALLS, saved::StoredEntity},
        game::{
            effects::Living,
            entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        },
        world::chunk::ChunkPos,
    };

    fn setup() -> (TestWorld, Game) {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("slabmc-frostbite-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.world.set_difficulty(Difficulty::Normal);
        game.world.set_day_time(18_000);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        (dir, game)
    }

    #[test]
    fn ice_ball_uses_vanilla_flight_and_thrown_damage() {
        let (_dir, mut game) = setup();
        game.summon(
            "minecraft:pig",
            [8.5, 80.0, 4.5],
            Compound::new().with("NoGravity", true),
        )
        .unwrap();
        game.summon(
            "minecraft:ice_ball",
            [5.5, 80.5, 4.5],
            Compound::new().with(
                "Motion",
                vec![Tag::Double(1.5), Tag::Double(0.0), Tag::Double(0.0)],
            ),
        )
        .unwrap();
        let victim = game.entities.mob_slots().next().unwrap();
        let shot = (0..game.entities.len())
            .map(|i| game.entities.at(i))
            .find(|slot| slot.pool() == ICE_BALLS)
            .unwrap();
        game.tick_fireball(shot);
        let ball = game.entities.fireball(shot);
        assert!((ball.pos[0] - 6.985).abs() < 0.000_01);
        assert!((ball.pos[1] - 80.4703).abs() < 0.000_01);
        game.tick_fireball(shot);
        let ball = game.entities.fireball(shot);
        assert!((ball.pos[0] - 8.05).abs() < 0.000_01);
        assert!((ball.pos[1] - 80.42748).abs() < 0.000_01);
        assert!(ball.removed);
        let victim = game.entities.mob(victim);
        assert_eq!(victim.health, 8.0);
        assert_eq!(victim.effects.level("minecraft:freezing"), 0);
        game.world.shutdown();
    }

    #[test]
    fn frostbite_melee_applies_sixty_ticks_of_freezing() {
        let (_dir, mut game) = setup();
        join_probe(&mut game, [3.5, 80.0, 2.5]);
        game.players[0].position = [3.5, 80.0, 2.5];
        game.players[0].game_mode = GameMode::Survival;
        game.players[0].spawn_protection = 0;
        game.summon(frostbite::NAME, [2.5, 80.0, 2.5], Compound::new())
            .unwrap();
        let frostbite = game.entities.mob_slots().next().unwrap();
        game.strike_player(frostbite, 0, 3.0);
        assert_eq!(game.players[0].vitals.health, 17.0);
        assert_eq!(game.players[0].effects.iter().next().unwrap().duration, 60);
        let effect = Effect::new(EffectId::named("minecraft:freezing").unwrap(), 60, 0, true);
        assert!(!game.add_effect(Living::Mob(frostbite), effect));
        for tick in 1..=61 {
            game.ticks = tick;
            game.tick_player_effects(0);
            match tick {
                1 => assert_eq!(game.players[0].frozen_ticks, 1),
                59 => assert_eq!(game.players[0].frozen_ticks, 59),
                60 => assert_eq!(game.players[0].frozen_ticks, 58),
                61 => assert_eq!(game.players[0].frozen_ticks, 56),
                _ => {}
            }
        }
        game.world.shutdown();
    }

    #[test]
    fn effect_immunities_match_vanilla_entity_tags() {
        let (_dir, mut game) = setup();
        for (kind, accepted) in [
            ("minecraft:zombie", [false, false, true]),
            (frostbite::NAME, [false, false, true]),
            ("minecraft:pig", [true, true, true]),
            ("minecraft:spider", [false, true, true]),
            ("minecraft:wither_skeleton", [false, false, false]),
        ] {
            game.summon(kind, [8.5, 80.0, 8.5], Compound::new())
                .unwrap();
            let mob = game.entities.mob_slots().last().unwrap();
            for (name, expected) in [
                "minecraft:poison",
                "minecraft:regeneration",
                "minecraft:wither",
            ]
            .into_iter()
            .zip(accepted)
            {
                let effect = Effect::new(EffectId::named(name).unwrap(), 60, 0, true);
                assert_eq!(
                    game.add_effect(Living::Mob(mob), effect),
                    expected,
                    "{name} on {kind}"
                );
            }
        }
        game.world.shutdown();
    }

    #[test]
    fn frostbite_prefers_the_whole_ice_ball_stack_to_a_sword() {
        let (_dir, mut game) = setup();
        let position = [8.5, 80.0, 8.5];
        let item = |name, count| Compound::new().with("id", name).with("count", count);
        game.summon(
            frostbite::NAME,
            position,
            Compound::new().with("CanPickUpLoot", true).with(
                "equipment",
                Compound::new().with("mainhand", item("minecraft:iron_sword", 1_i32)),
            ),
        )
        .unwrap();
        let mob = game.entities.mob_slots().next().unwrap();
        game.summon(
            "minecraft:item",
            position,
            Compound::new().with("Item", item("minecraft:ice_ball", 4_i32)),
        )
        .unwrap();
        game.frostbite_pickup(mob);
        let stack = game.entities.mob(mob).equipment("mainhand");
        assert_eq!(
            (stack.item().name(), stack.count()),
            ("minecraft:ice_ball", 4)
        );
        assert!(
            game.entities
                .mob(mob)
                .extra
                .as_ref()
                .unwrap()
                .bool("PersistenceRequired")
                .unwrap()
        );
        game.world.shutdown();
    }

    #[test]
    fn zombie_and_frostbite_convert_on_the_vanilla_ticks() {
        let (_dir, mut game) = setup();
        let ice_ball = Compound::new().with(
            "equipment",
            Compound::new().with(
                "mainhand",
                Compound::new()
                    .with("id", "minecraft:ice_ball")
                    .with("count", 1_i32),
            ),
        );
        for (source, state, wait, keys, target, data) in [
            (
                "minecraft:zombie",
                block::POWDER_SNOW,
                140,
                ("FreezingTime", "FrostbiteConversionTime"),
                frostbite::NAME,
                Compound::new(),
            ),
            (
                frostbite::NAME,
                block::WATER,
                600,
                ("InWaterTime", "DrownedConversionTime"),
                "minecraft:zombie",
                ice_ball,
            ),
        ] {
            let at = BlockPos::new(10, 80, 10);
            game.world.set_block(at, state);
            game.world.set_block(BlockPos::new(10, 81, 10), state);
            game.summon(source, [10.5, 80.0, 10.5], data).unwrap();
            let old = game.entities.mob_slots().last().unwrap();
            let powder = state == block::POWDER_SNOW;
            for tick in 1..=wait + 300 {
                assert!(
                    !game.tick_ice_conversion(old, powder),
                    "early conversion at tick {tick}"
                );
                if [wait - 1, wait, wait + 300].contains(&tick) {
                    let nbt = StoredEntity::Mob(game.entities.mob(old).clone())
                        .into_nbt()
                        .unwrap();
                    assert_eq!(nbt.int(keys.0), Some(tick.min(wait)));
                    let countdown = if tick < wait { -1 } else { wait + 300 - tick };
                    assert_eq!(nbt.int(keys.1), Some(countdown));
                }
            }
            assert!(game.tick_ice_conversion(old, powder));
            let new = game.entities.mob(game.entities.mob_slots().last().unwrap());
            assert_eq!(new.type_id.name(), target);
            assert_eq!(
                new.health,
                if target == frostbite::NAME {
                    24.0
                } else {
                    20.0
                }
            );
            if source == frostbite::NAME {
                assert_eq!(
                    new.equipment("mainhand").item().name(),
                    "minecraft:ice_ball"
                );
            }
            game.sweep_entities();
        }
        game.world.shutdown();
    }
}
