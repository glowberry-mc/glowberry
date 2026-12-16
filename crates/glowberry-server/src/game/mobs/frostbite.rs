use glowberry_data::{EquipmentSlot, TagKey};
use glowberry_protocol::{encode, item::ItemStack, packets::play};

use super::{Game, Slot, Target, distance_squared};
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
    game::{effects::Living, projectiles::Shot},
    inventory::equipment_slot,
    vitals::Difficulty,
};

impl Game {
    pub(super) fn frostbite_attack(&mut self, slot: Slot, victim: Living, visible: bool) -> Target {
        let (target, _, bounds) = self.melee_target(victim);
        let feet = target.feet;
        let mob = self.entities.mob(slot);
        let melee = mob.ty.hostile.as_ref().unwrap().melee.as_ref().unwrap();
        let weapon = mob.equipment("mainhand");
        let distance = distance_squared(mob.pos, feet);
        let was_throwing = mob.state[4] & frostbite::THROWING != 0;
        let switch_distance = if was_throwing { 9.0 } else { 25.0 };
        let reachable = super::hostile::melee_reach(mob.bbox(), bounds, melee.reach);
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
            return self.melee_goal(slot, victim, melee, memory, Some(visible));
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
                feet[1] + (bounds.max[1] - feet[1]) / 3.0 - position[1]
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
                stab_ticks: None,
                entity_id: owner.0,
                hand: glowberry_protocol::packets::block::Hand::Main,
            });
            self.broadcast_entity(owner.0, swing);
            if !silent {
                let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
                self.entity_sound("minecraft:entity.frostbite.throw", origin, 1.0, pitch);
            }
        }
        target
    }

    pub(super) fn tick_environment_conversion(&mut self, slot: Slot, powder: bool) -> bool {
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0.0 {
            return false;
        }
        let conversion = if let Some(freeze) = mob.ty.hooks.snow_conversion {
            let exposed = powder && !mob.freeze_immune_wearables();
            freeze(self.entities.mob_mut(slot), exposed)
        } else if let Some(target) = mob.ty.hooks.water_conversion {
            let wet = physics::in_water(
                &self.world,
                [mob.pos[0], mob.pos[1] + mob.dimensions()[2], mob.pos[2]],
            );
            let mob = self.entities.mob_mut(slot);
            if zombie::tick_conversion(mob, zombie::DROWNING_EXPOSURE, wet) {
                Some(target)
            } else if mob.type_id.name() == "minecraft:zombie"
                && zombie::tick_conversion(
                    mob,
                    zombie::FREEZING_EXPOSURE,
                    powder && !mob.freeze_immune_wearables(),
                )
            {
                Some((frostbite::NAME, 1056))
            } else {
                None
            }
        } else {
            None
        };
        let Some((target, event)) = conversion else {
            return false;
        };
        let (position, silent, _) = self.convert_mob(slot, target, false);
        if !silent {
            let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
            level.level_event(None, event, block_at(position), 0);
            let effects = level.effects;
            self.apply_effects(effects);
        }
        true
    }

    pub(super) fn pick_up_equipment(&mut self, slot: Slot, preferred: TagKey) {
        let mob = self.entities.mob(slot);
        if mob.health <= 0.0
            || mob.no_ai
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
        let Some((item, name, network_slot, held)) = self
            .entities
            .items_in(&bounds)
            .into_iter()
            .find_map(|slot| {
                let item = self.entities.item(slot);
                if item.removed || item.pickup_delay != 0 {
                    return None;
                }
                let equipment = equipment_slot(&item.stack);
                if equipment.is_some()
                    && crate::inventory::equipment::wearable(&item.stack, mob.type_id).is_none()
                {
                    return None;
                }
                let (name, network_slot) = match equipment {
                    None | Some(EquipmentSlot::Mainhand) => ("mainhand", 0),
                    Some(EquipmentSlot::Offhand) => ("offhand", 1),
                    Some(EquipmentSlot::Feet) => ("feet", 2),
                    Some(EquipmentSlot::Legs) => ("legs", 3),
                    Some(EquipmentSlot::Chest) => ("chest", 4),
                    Some(EquipmentSlot::Head) => ("head", 5),
                    Some(EquipmentSlot::Body | EquipmentSlot::Saddle) => return None,
                };
                let held = mob.equipment(name);
                better_equipment(preferred, equipment, &item.stack, &held).then_some((
                    slot,
                    name,
                    network_slot,
                    held,
                ))
            })
        else {
            return;
        };
        let ground = &self.entities.item(item).stack;
        let stack = if network_slot == 0 {
            ground.clone()
        } else {
            ground.with_count(1)
        };
        let drop_old = !held.is_empty()
            && (self.rng.next_f32() - 0.1).max(0.0) < mob.equipment_drop_chance(name);
        let at = mob.pos;
        let mob = self.entities.mob_mut(slot);
        mob.equip_loot(name, &stack);
        let id = mob.id;
        let item = self.entities.item_mut(item);
        let remaining = item.stack.count() - stack.count();
        if remaining == 0 {
            item.removed = true;
        } else {
            item.stack = item.stack.with_count(remaining);
            item.sync.stack_changed = true;
        }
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
                slots: &[(network_slot, stack)],
            }),
        );
        if drop_old {
            self.mob_drop(at, held);
        }
    }
}

fn better_equipment(
    preferred: TagKey,
    slot: Option<EquipmentSlot>,
    candidate: &ItemStack,
    held: &ItemStack,
) -> bool {
    if held.is_empty() {
        return true;
    }
    let order = match slot {
        None | Some(EquipmentSlot::Mainhand) => preferred
            .contains(candidate.item().0)
            .cmp(&preferred.contains(held.item().0))
            .then_with(|| {
                candidate
                    .item()
                    .melee()
                    .damage
                    .total_cmp(&held.item().melee().damage)
            }),
        Some(EquipmentSlot::Offhand) => return false,
        _ => {
            let [armour, toughness] = candidate.item().armour();
            let [old_armour, old_toughness] = held.item().armour();
            armour
                .total_cmp(&old_armour)
                .then_with(|| toughness.total_cmp(&old_toughness))
        }
    };
    order.is_gt()
        || order.is_eq()
            && candidate.integer_component("minecraft:damage", Some(0))
                < held.integer_component("minecraft:damage", Some(0))
}

#[cfg(test)]
mod tests {
    use glowberry_anvil::gamerules::{RuleValue, find_rule};
    use glowberry_data::{StaticRegistry, block};
    use glowberry_nbt::{Compound, Tag};
    use glowberry_protocol::packets::{block::BlockPos, play::GameMode};
    use uuid::Uuid;

    use super::*;
    use crate::{
        effects::{Effect, EffectId, FULLY_FROZEN},
        entity::{ICE_BALLS, saved::StoredEntity},
        game::{
            effects::Living,
            entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        },
        world::chunk::ChunkPos,
    };

    fn setup() -> (TestWorld, Game) {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-frostbite-{}", Uuid::new_v4())));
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
    fn horizontal_ice_ball_keeps_no_gravity_through_a_save() {
        let (_dir, mut game) = setup();
        let start = [2.5, 90.5, 2.5];
        game.summon(
            crate::entity::fireball::ICE_NAME,
            start,
            Compound::new().with("NoGravity", true).with(
                "Motion",
                vec![Tag::Double(1.5), Tag::Double(0.0), Tag::Double(0.0)],
            ),
        )
        .unwrap();
        let shot = game.entities.at(0);
        game.tick_fireball(shot);
        let ball = game.entities.fireball(shot);
        assert!((ball.pos[0] - 3.985).abs() < 0.000_01);
        assert_eq!(ball.pos[1], 90.5);
        let saved = StoredEntity::Fireball(ball.clone()).into_nbt().unwrap();
        assert_eq!(saved.bool("NoGravity"), Some(true));
        let after_one_tick = ball.pos;
        game.entities.fireball_mut(shot).removed = true;
        game.sweep_entities();

        game.summon(crate::entity::fireball::ICE_NAME, after_one_tick, saved)
            .unwrap();
        let shot = game.entities.at(0);
        game.tick_fireball(shot);
        let ball = game.entities.fireball(shot);
        assert!((ball.pos[0] - 5.45515).abs() < 0.000_01);
        assert_eq!(ball.pos[1], 90.5);
        game.world.shutdown();
    }

    #[test]
    fn freeze_rule_leaves_players_frozen_without_hurting_them() {
        let (_dir, mut game) = setup();
        let pos = [3.5, 80.0, 2.5];
        join_probe(&mut game, pos);
        let (out, mut packets) = crate::net::play_channel();
        let player = &mut game.players[0];
        player.out = out;
        player.game_mode = GameMode::Survival;
        player.spawn_protection = 0;
        player.frozen_ticks = FULLY_FROZEN - 1;
        game.world.set_block(block_at(pos), block::POWDER_SNOW);
        let rule = find_rule("freeze_damage").unwrap();
        game.world.set_game_rule(rule, RuleValue::Bool(false));
        game.ticks = 40;
        game.tick_player_effects(0);
        assert_eq!(game.players[0].frozen_ticks, FULLY_FROZEN);
        assert_eq!(game.players[0].vitals.health, 20.0);
        let player = &game.players[0];
        let movement = StaticRegistry::get("minecraft:attribute")
            .unwrap()
            .id_of("minecraft:movement_speed")
            .unwrap();
        let slowdown = encode(&play::UpdateAttributes {
            entity_id: player.entity_id,
            attributes: &[(
                movement as i32,
                f64::from(player.walk_speed),
                &[play::AttributeModifier {
                    id: "minecraft:powder_snow",
                    amount: f64::from(-0.05_f32),
                    operation: 0,
                }],
            )],
        });
        assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|packet| packet == slowdown));

        game.summon(
            "minecraft:pig",
            [4.5, 80.0, 2.5],
            Compound::new().with("TicksFrozen", i32::from(FULLY_FROZEN)),
        )
        .unwrap();
        let pig = game.entities.mob_slots().next().unwrap();
        game.tick_mob_freezing(pig, true);
        assert_eq!(game.entities.mob(pig).health, 9.0);

        game.world.set_game_rule(rule, RuleValue::Bool(true));
        game.ticks = 80;
        game.tick_player_effects(0);
        assert_eq!(game.players[0].vitals.health, 19.0);
        game.world.shutdown();
    }

    #[test]
    fn players_see_each_other_freeze_and_thaw() {
        let (_dir, mut game) = setup();
        let subject = [3.5, 80.0, 2.5];
        join_probe(&mut game, subject);
        join_probe(&mut game, [3.5, 80.0, 3.5]);
        let (subject_out, mut subject_packets) = crate::net::play_channel();
        let (observer_out, mut observer_packets) = crate::net::play_channel();
        game.players[0].out = subject_out;
        game.players[1].out = observer_out;
        let id = game.players[0].entity_id;
        game.world.set_block(block_at(subject), block::POWDER_SNOW);
        game.tick_player_effects(0);
        game.world.set_block(block_at(subject), block::AIR);
        game.tick_player_effects(0);

        let expected = [1, 0].map(|ticks| {
            encode(&play::SetEntityData {
                entity_id: id,
                values: &[(play::ENTITY_TICKS_FROZEN, play::EntityData::VarInt(ticks))],
            })
        });
        for receiver in [&mut subject_packets, &mut observer_packets] {
            let seen: Vec<_> = std::iter::from_fn(|| receiver.try_recv().ok())
                .filter(|packet| expected.contains(packet))
                .collect();
            assert_eq!(seen, expected);
        }
        game.world.shutdown();
    }

    #[test]
    fn frostbite_selects_villagers_for_melee_and_ice_balls() {
        for (weapon, x) in [("minecraft:iron_sword", 9.5), ("minecraft:ice_ball", 2.5)] {
            let (_dir, mut game) = setup();
            game.rng = crate::rng::Rng::seeded(42);
            for x in 1..15 {
                for z in 9..12 {
                    game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
                }
            }
            game.summon(
                "minecraft:villager",
                [10.5, 80.0, 10.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
            game.summon(
                frostbite::NAME,
                [x, 80.0, 10.5],
                Compound::new().with(
                    "equipment",
                    Compound::new().with(
                        "mainhand",
                        Compound::new().with("id", weapon).with("count", 1_i32),
                    ),
                ),
            )
            .unwrap();
            let villager = game.entities.mob_slots().next().unwrap();
            let attacker = game.entities.mob_slots().last().unwrap();
            let mut launched = false;
            for _ in 0..100 {
                game.tick_entities();
                launched = game
                    .entities
                    .all_slots()
                    .any(|slot| slot.pool() == ICE_BALLS);
                if launched || game.entities.mob(villager).health != 20.0 {
                    break;
                }
            }
            let victim = game.entities.mob(villager);
            assert_eq!(game.entities.mob(attacker).goal_target, victim.id);
            if weapon == "minecraft:ice_ball" {
                assert!(launched);
                assert_eq!(victim.health, 20.0);
                assert_eq!(victim.effects.level("minecraft:freezing"), 0);
            } else {
                assert_eq!(victim.health, 12.0);
                assert!(victim.effects.level("minecraft:freezing") > 0);
            }
            game.world.shutdown();
        }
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
        game.strike_living(frostbite, Living::Player(0), 3.0);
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
    fn frostbite_prefers_ice_balls_and_still_picks_up_other_equipment() {
        let (_dir, mut game) = setup();
        let position = [8.5, 80.0, 8.5];
        game.summon(
            frostbite::NAME,
            position,
            Compound::new()
                .with("CanPickUpLoot", true)
                .with("equipment", Compound::new()),
        )
        .unwrap();
        let mob = game.entities.mob_slots().next().unwrap();
        for (candidate, count, equipment, equipped, equipped_count) in [
            (
                "minecraft:iron_sword",
                1,
                "mainhand",
                "minecraft:iron_sword",
                1,
            ),
            ("minecraft:ice_ball", 4, "mainhand", "minecraft:ice_ball", 4),
            (
                "minecraft:diamond_sword",
                1,
                "mainhand",
                "minecraft:ice_ball",
                4,
            ),
            (
                "minecraft:carved_pumpkin",
                4,
                "head",
                "minecraft:carved_pumpkin",
                1,
            ),
            (
                "minecraft:iron_helmet",
                1,
                "head",
                "minecraft:iron_helmet",
                1,
            ),
            (
                "minecraft:diamond_helmet",
                1,
                "head",
                "minecraft:diamond_helmet",
                1,
            ),
        ] {
            game.summon(
                "minecraft:item",
                position,
                Compound::new().with(
                    "Item",
                    Compound::new().with("id", candidate).with("count", count),
                ),
            )
            .unwrap();
            let ground = game.entities.slots().last().unwrap();
            game.pick_up_equipment(mob, glowberry_data::tags::item::FROSTBITE_PREFERRED_WEAPONS);
            let stack = game.entities.mob(mob).equipment(equipment);
            assert_eq!(
                (stack.item().name(), stack.count()),
                (equipped, equipped_count)
            );
            if candidate == "minecraft:carved_pumpkin" {
                assert_eq!(game.entities.item(ground).stack.count(), 3);
            }
            game.sweep_entities();
        }
        assert_eq!(
            game.entities
                .mob(mob)
                .extra
                .as_ref()
                .unwrap()
                .bool("PersistenceRequired"),
            Some(true)
        );
        game.world.shutdown();
    }

    #[test]
    fn stray_conversion_matches_vanilla() {
        let Ok(path) = std::env::var("GLOWBERRY_STRAY_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mut rows = trace.lines().peekable();
        let mut plots = 0;
        while let Some(first) = rows.peek() {
            let plot = first.split_whitespace().nth(1).unwrap();
            let (_dir, mut game) = setup();
            join_probe(&mut game, [4.5, 80., 8.5]);
            let (out, mut packets) = crate::net::play_channel();
            game.players[0].out = out;
            let mut gear = Compound::new().with(
                "mainhand",
                Compound::new()
                    .with("id", "minecraft:iron_sword")
                    .with("count", 1),
            );
            if let Some((slot, item)) = match plot {
                "boots" => Some(("feet", "minecraft:leather_boots")),
                "helmet" => Some(("head", "minecraft:leather_helmet")),
                _ => None,
            } {
                gear.insert(slot, Compound::new().with("id", item).with("count", 1));
            }
            let slot = game
                .summon(
                    "minecraft:skeleton",
                    [8.5, 80., 8.5],
                    Compound::new()
                        .with("equipment", gear)
                        .with("PersistenceRequired", true)
                        .with("NoAI", plot == "disabled"),
                )
                .unwrap();
            for row in rows.by_ref() {
                let fields = row.split_whitespace().collect::<Vec<_>>();
                match fields.as_slice() {
                    ["clock", name, tick, powder, countdown, exposure] => {
                        assert_eq!(*name, plot);
                        assert!(
                            !game.tick_environment_conversion(slot, *powder == "true"),
                            "{row}"
                        );
                        let saved = StoredEntity::Mob(game.entities.mob(slot).clone())
                            .into_nbt()
                            .unwrap();
                        assert_eq!(saved.int("FreezingTime"), exposure.parse().ok(), "{row}");
                        assert_eq!(
                            saved.int("StrayConversionTime"),
                            countdown.parse().ok(),
                            "{row}"
                        );
                        if matches!((plot, *tick), ("early", "100") | ("reload", "200")) {
                            let StoredEntity::Mob(mut restored) = StoredEntity::read_counting(
                                saved,
                                game.world.mob_registry(),
                                &mut Default::default(),
                            )
                            .unwrap() else {
                                panic!("{row}")
                            };
                            restored.id = game.entities.mob(slot).id;
                            *game.entities.mob_mut(slot) = restored;
                        }
                    }
                    ["result", name, kind, hand, persistent, event] => {
                        assert_eq!(*name, plot);
                        if *kind == "minecraft:stray" {
                            assert!(game.tick_environment_conversion(slot, true), "{row}");
                        }
                        let mob = game.entities.mob(game.entities.mob_slots().last().unwrap());
                        assert_eq!(mob.type_id.name(), *kind);
                        assert_eq!(mob.equipment("mainhand").item().name(), *hand);
                        assert_eq!(
                            mob.extra.as_ref().unwrap().bool("PersistenceRequired"),
                            persistent.parse().ok()
                        );
                        let expected = event.strip_prefix("level:").map(|fields| {
                            let mut fields = fields.split(':');
                            encode(&glowberry_protocol::packets::block::LevelEvent {
                                event: fields.next().unwrap().parse().unwrap(),
                                data: fields.next().unwrap().parse().unwrap(),
                                pos: BlockPos::from_packed(fields.next().unwrap().parse().unwrap()),
                                global: false,
                            })
                        });
                        assert_eq!(packets.try_recv().ok(), expected, "{row}");
                        plots += 1;
                        break;
                    }
                    _ => panic!("{row}"),
                }
            }
            game.world.shutdown();
        }
        assert_eq!(plots, 8);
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
                    !game.tick_environment_conversion(old, powder),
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
            assert!(game.tick_environment_conversion(old, powder));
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
