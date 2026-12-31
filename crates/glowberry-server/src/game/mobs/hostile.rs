//! Hostile goals on the game thread, before navigation and movement.

use glowberry_anvil::Difficulty;
use glowberry_data::{Aabb, EntityTypeId, TagKey, block, enchantments::ValueKind};
use glowberry_protocol::packets::play::GameMode;

use super::{
    Game, Mob, Player, Pursuit, Slot, Target, distance_squared, melee_attribute, ranged::hand_state,
};
use crate::{
    effects::{Effect, EffectId},
    enchantments::{self, Context, MAIN},
    entity::{
        Entities,
        mob::{
            AttackGoal, MonsterRules, block_at,
            hostile::{Despawn, Hostile, HostileState, Melee},
        },
        physics,
    },
    game::{combat, effects::Living, projectiles::HitSource, ray::Ray},
    vitals::DamageKind,
    world::World,
};

impl Game {
    pub(in crate::game) fn check_despawn(&mut self, slot: Slot, shade: u8) -> bool {
        let mob = self.entities.mob(slot);
        if mob.health <= 0.0 {
            return false;
        }
        let rules = if let Some(hostile) = &mob.ty.hostile {
            &hostile.despawn
        } else if let Some(kind) = mob.ty.hooks.swimmer {
            &Despawn {
                in_peaceful: false,
                near: 32.0,
                far: kind.range,
            }
        } else if mob
            .ty
            .riding
            .despawn_when_far
            .is_some_and(|active| active(mob))
        {
            &Despawn {
                in_peaceful: false,
                ..Despawn::MONSTER
            }
        } else {
            if mob.ty.hooks.land_stroll.checks_idle() {
                let near = self.players.iter().any(|p| {
                    p.game_mode != GameMode::Spectator
                        && distance_squared(p.position, mob.pos) < 32. * 32.
                });
                let idle = if near { 0 } else { mob.idle_ticks() };
                let elapsed = u16::from(!mob.no_ai);
                self.entities
                    .mob_mut(slot)
                    .set_idle_ticks(idle.saturating_add(elapsed));
            }
            return false;
        };
        let keeps_villager = crate::entity::mob::vanilla::zombie::keeps_villager(mob);
        // A raid holds its raiders here, so this is where one that is over lets go.
        let persistent = keeps_villager
            || self.entities.excluded_from_spawn_caps(slot)
                && !(self.retire_raider(slot) && !self.entities.excluded_from_spawn_caps(slot));
        let mob = self.entities.mob_mut(slot);
        let peaceful = rules.in_peaceful && self.world.difficulty() == Difficulty::Peaceful;
        let mut discard = peaceful;
        let mut ticks = mob.idle_ticks();
        if !peaceful {
            let nearest = self
                .players
                .iter()
                .filter(|player| player.game_mode != GameMode::Spectator)
                .map(|player| distance_squared(player.position, mob.pos))
                .min_by(f64::total_cmp);
            if let Some(distance) = nearest {
                // An idle mob rolls even at the near boundary or beyond the hard limit.
                let idle = !persistent
                    && ticks > 600
                    && self.rng.below(800) == 0
                    && !mob
                        .extra
                        .as_ref()
                        .is_some_and(|n| n.bool("Patrolling") == Some(true));
                if distance < rules.near * rules.near {
                    ticks = 0;
                }
                discard = !persistent
                    && (distance > rules.far * rules.far
                        || (idle && rules.far.is_finite() && distance > rules.near * rules.near));
            }
        }
        if discard {
            // Sweep in entity order after the pass. Discarding produces no loot or death animation.
            mob.death_ticks = 20;
        } else {
            // Above the brightness threshold, monsters idle two extra counts per tick.
            let bright = mob.ty.is_monster()
                && (mob.ty.hooks.monster_rules == MonsterRules::AlwaysBright || {
                    let [x, y, z] = mob.pos;
                    let eye = block_at([x, y + mob.dimensions()[2], z]);
                    self.world.local_brightness(eye, shade) >= 12
                });
            let elapsed = u16::from(!mob.no_ai) + 2 * u16::from(bright);
            mob.set_idle_ticks(ticks.saturating_add(elapsed));
        }
        discard
    }

    pub(super) fn tick_exposed_fire(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let shade = mob
            .ty
            .hooks
            .sunshade
            .or_else(|| mob.ty.hostile.as_ref()?.burns_in_daylight.then_some("head"))
            .filter(|_| mob.health > 0.0 && self.world.monsters_burn());
        if shade.is_none() && mob.fire <= 0 {
            return;
        }
        let [x, y, z] = mob.pos;
        let eye = block_at([x, y + mob.dimensions()[2], z]);
        let feet = block_at(mob.pos);
        let wet = if mob.fire > 0 {
            crate::entity::current::Immersion::still(&self.world, mob.bbox())
                .water()
                .is_some()
        } else {
            physics::in_water(&self.world, [x, y + 0.05, z])
        } || self.world.rains_at(eye)
            || self.world.rains_at(feet);
        let damage = mob.tick_fire(wet);
        if let Some(shade) = shade
            && !wet
            && self.world.block(feet) != block::POWDER_SNOW
            && self.world.sees_sky(eye)
            && self.rng.next_f32() < 0.04
        {
            if mob.equipment(shade).is_empty() {
                mob.ignite(160);
            } else if shade == "head" && self.rng.below(2) != 0 {
                self.wear_mob_armour(slot, 5, "head", 1);
            }
        }
        if damage {
            self.damage_mob(slot, 1.0, "minecraft:on_fire", None, 0, false);
        }
    }

    /// Blazes and the like are hurt by water and by rain.
    pub(super) fn tick_water_sensitivity(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if !mob.ty.hooks.water_sensitive || mob.health <= 0.0 {
            return;
        }
        let [x, y, z] = mob.pos;
        let wet = physics::in_water(&self.world, [x, y + 0.05, z])
            || self.world.rains_at(block_at(mob.pos))
            || self
                .world
                .rains_at(block_at([x, y + mob.dimensions()[2], z]));
        if wet {
            self.damage_mob(slot, 1.0, "minecraft:drown", None, 0, false);
        }
    }

    pub(super) fn hostile_goal(&mut self, slot: Slot, hostile: &Hostile) -> Option<Target> {
        if self.entities.mob(slot).type_id.name() == crate::entity::mob::vanilla::creaking::NAME {
            return self.creaking_goal(slot, hostile);
        }
        if self.entities.mob(slot).ty.hooks.flight == Some(crate::entity::mob::FlightGoal::Swoop) {
            return None;
        }
        if self.entities.mob(slot).ty.hooks.attack == Some(AttackGoal::TuskedHunt) {
            return self.zoglin_goal(slot, hostile.melee.as_ref()?);
        }
        if hostile.targeting.search_interval == 0 {
            if self.entities.mob(slot).ty.hooks.goal.is_none() {
                self.entities.mob_mut(slot).goal_target = 0;
            }
            return None;
        }
        if self.entities.mob(slot).ty.hooks.attack == Some(AttackGoal::Gaze) {
            return self.enderman_goal(slot, hostile);
        }
        let mob = self.entities.mob(slot);
        if mob.ty.hooks.attack == Some(AttackGoal::Witch)
            && !self.world.raids.list.is_empty()
            && let Some(patient) = self.witch_patient(slot)
        {
            let id = self.entities.mob(patient).id;
            let mob = self.entities.mob_mut(slot);
            if mob.goal_target != id {
                mob.goal_target = id;
                let mut state = mob.goals.hostile();
                state.attack_cooldown = 0;
                state.unseen = 0;
                mob.goals.set_hostile(state);
                if !mob.strolling() {
                    mob.reset_navigation();
                }
            }
            // Choosing a patient doesn't interrupt an idle walk.
            if mob.strolling() {
                return self.witch_goal(slot, None);
            }
            return self.raider_goal(slot, Some(Living::Mob(patient)), hostile, false);
        }
        let mob = self.entities.mob(slot);
        let update = mob.goal_update();
        let mut state = mob.goals.hostile();
        let range = mob.follow_range();
        let can_see = |world: &World, mob: &Mob, player: &Player| {
            let [x, y, z] = mob.pos;
            !Ray::between(
                [x, y + mob.dimensions()[2], z],
                player.actor().eye_position(),
            )
            .hits_collision(world)
        };
        let now = self.world.game_time();
        let universal = self
            .world
            .game_rules()
            .get_bool("minecraft:universal_anger", false);
        let valid = |player: &Player| {
            attackable(player)
                && mob.ty.hooks.neutral.is_none_or(|spec| {
                    super::neutral::is_angry_at(mob, spec, player, now, universal)
                })
                && mob
                    .ty
                    .hooks
                    .can_target_player
                    .is_none_or(|allow| allow(mob, player))
                && (!mob.ty.hooks.aquatic_hunter
                    || !physics::Terrain::bright_outside(&self.world)
                    || physics::in_water(&self.world, player.position))
        };
        let mut sight = None;
        let mut target = (mob.goal_target != 0)
            .then(|| {
                self.players
                    .iter()
                    .position(|player| player.entity_id == mob.goal_target && valid(player))
            })
            .flatten();
        let frostbite = mob.ty.hooks.attack == Some(AttackGoal::IceBalls);
        let social = super::company::is_social(mob);
        // Hoglins hold on to a foe for longer than they would look for one.
        let hold = if social && !super::company::is_kin(mob) {
            range.max(super::company::SIGHT)
        } else {
            range
        };
        let hunts_mobs = social
            || matches!(mob.ty.hooks.attack, Some(AttackGoal::Beam { .. }))
            || frostbite
            || mob.ty.hooks.attack == Some(AttackGoal::Gusts)
            || crate::entity::mob::vanilla::zombie::infects(mob.type_id.name())
            || matches!(mob.ty.hooks.attack, Some(AttackGoal::Raider(_)));
        let mut prey = if hunts_mobs && mob.goal_target != 0 && target.is_none() {
            self.entities
                .by_id(mob.goal_target)
                .filter(|&slot| Entities::is_mob(slot))
                .filter(|&slot| {
                    let prey = self.entities.mob(slot);
                    can_hunt(mob, prey) && distance_squared(mob.pos, prey.pos) <= hold * hold
                })
        } else {
            None
        };
        let mut acquired_neutral = None;
        if update {
            // A blow gives the next search a target, even in daylight. The
            // melee goal still waits for its own turn to start chasing.
            if mob.ty.hooks.melee_check_interval != 0
                && mob.ty.hooks.neutral.is_none()
                && let Some(&(attacker, tick)) = self.entities.attackers.get(&mob.id)
                && mob.ticks.wrapping_sub(tick) <= 1
                && hostile
                    .ranged
                    .as_ref()
                    .is_none_or(|weapon| weapon.hand(mob).is_none())
                && let Some(index) = self
                    .players
                    .iter()
                    .position(|p| p.entity_id == attacker && valid(p))
            {
                target = Some(index);
                prey = None;
            }
            target = target.filter(|&index| {
                let player = &self.players[index];
                if distance_squared(mob.pos, player.position) > hold * hold
                    || !within_height(mob, player)
                {
                    return false;
                }
                let visible = can_see(&self.world, mob, player);
                sight = Some(visible);
                state.unseen = if visible {
                    0
                } else {
                    state.unseen.saturating_add(1)
                };
                state.unseen <= hostile.targeting.unseen_updates
            });
            let interval = hostile.targeting.search_interval;
            let shy = mob.ty.hooks.shy_in_light && super::spider::too_bright(&self.world, mob);
            let delayed_neutral =
                mob.ty.hooks.neutral.is_some() && self.neutral_scan_delayed(mob.id, now);
            let looks = if social {
                // Once a second, on one of its goal updates.
                (mob.ticks.wrapping_add(1).wrapping_add(mob.id as u32)).is_multiple_of(20)
            } else {
                !shy && !delayed_neutral && self.rng.below(interval) == 0
            };
            // Piglins go for whoever is nearest each time, or for the one who
            // has wronged them.
            let fickle = super::company::is_kin(mob);
            if (target.is_none() || fickle) && looks {
                let found = self
                    .players
                    .iter()
                    .enumerate()
                    .filter(|(_, player)| valid(player) && within_height(mob, player))
                    .filter_map(|(index, player)| {
                        let visible_range = visible_range(player, range, mob.type_id);
                        let distance = distance_squared(mob.pos, player.position);
                        let [x, y, z] = mob.pos;
                        let eye_distance =
                            distance_squared([x, y + mob.dimensions()[2], z], player.position);
                        let min_sq = hostile.targeting.min_range * hostile.targeting.min_range;
                        ((min_sq == 0. || distance > min_sq) && distance <= visible_range.powi(2))
                            .then_some((eye_distance, index))
                    })
                    .filter(|&(_, index)| can_see(&self.world, mob, &self.players[index]))
                    .min_by(|a, b| {
                        let owes = |index: usize| {
                            fickle && super::nether::piglin_angry_at(mob, &self.players[index])
                        };
                        owes(b.1).cmp(&owes(a.1)).then(a.0.total_cmp(&b.0))
                    })
                    .map(|(_, index)| index);
                if found.is_some() || target.is_none() {
                    target = found;
                    sight = found.map(|_| true);
                }
                if mob.ty.hooks.neutral.is_some() {
                    acquired_neutral = target;
                }
                if hunts_mobs
                    && target.is_none()
                    && prey.is_none()
                    && (!social || super::nether::holds_grudge(mob))
                {
                    prey = nearest_prey(&self.entities, mob, range);
                }
            }
            // A spider's bite sometimes gives up on its prey in the light.
            if shy
                && target.is_some()
                && mob.state[0] & crate::entity::mob::vanilla::spider::LEAPING == 0
                && self.rng.below(100) == 0
            {
                target = None;
            }
        }
        if mob.ty.hooks.attack == Some(AttackGoal::Vex)
            && let Some(owner) = mob
                .extra
                .as_ref()
                .and_then(|data| crate::entity::saved::read_uuid(data, "owner"))
                .and_then(|uuid| self.entities.find_mob_by_uuid(uuid))
        {
            let id = self.entities.mob(owner).goal_target;
            if let Some(index) = self
                .players
                .iter()
                .position(|p| p.entity_id == id && valid(p))
            {
                target = Some(index);
            } else if let Some(v) = self
                .entities
                .by_id(id)
                .filter(|s| s.is_mob() && *s != slot && self.entities.mob(*s).health > 0.)
            {
                target = None;
                prey = Some(v);
            }
        }
        let id = target
            .map(|index| self.players[index].entity_id)
            .or_else(|| prey.map(|slot| self.entities.mob(slot).id))
            .unwrap_or(0);
        let mob = self.entities.mob_mut(slot);
        if let Some(index) = acquired_neutral {
            super::neutral::bind_target(
                mob,
                self.players[index].uuid.as_u128(),
                now,
                &mut self.rng,
            );
        }
        // It lets go once it has nobody to aim at or nothing to aim with.
        if let Some(ranged) = &hostile.ranged
            && (mob.goal_target != id || hand_state(mob) != 0 && ranged.hand(mob).is_none())
        {
            self.lower_weapon(slot);
        }
        let victim = target.map(Living::Player).or_else(|| prey.map(Living::Mob));
        let throw_at = victim.filter(|&v| frostbite && self.frostbite_throws(slot, v));
        let mob = self.entities.mob_mut(slot);
        let interval = mob.ty.hooks.melee_check_interval;
        let ranged = throw_at.is_some()
            || hostile
                .ranged
                .as_ref()
                .is_some_and(|weapon| weapon.hand(mob).is_some());
        if interval != 0 && (hostile.ranged.is_some() || frostbite) {
            mob.goals.switch_weapon(&mut state, interval, ranged);
        }
        let waiting = interval != 0 && state.melee_ticks == 0 && !ranged;
        if mob.goal_target != id {
            mob.goal_target = id;
            state.unseen = 0;
            state.melee_ticks = 0;
            if !waiting {
                state.attack_cooldown = 0;
            }
            // A breeze finishes its stroll. Finding prey on land does not
            // interrupt a walk to the bank either.
            if mob.ty.hooks.attack != Some(AttackGoal::Gusts)
                && !mob.ty.hooks.seeks_shore
                && !(mob.ty.hooks.stroll_requires_no_target && mob.strolling())
            {
                mob.reset_navigation();
            }
        }
        let delayed = waiting && state.waiting(interval, update, id != 0);
        if let Some(index) = target
            && super::spider::leap_at(
                mob,
                &mut state,
                self.players[index].position,
                update,
                &mut self.rng,
            )
        {
            mob.goals.set_hostile(state);
            let player = &self.players[index];
            return Some(Target {
                feet: player.position,
                eyes: Some(player.actor().eye_position()[1]),
                pursuit: None,
            });
        }
        if let Some(pursue) = mob.ty.hooks.hostile_pursuit {
            let distance =
                target.map(|index| distance_squared(mob.pos, self.players[index].position));
            let visible = |mob: &Mob| {
                sight.unwrap_or_else(|| {
                    target.is_some_and(|index| can_see(&self.world, mob, &self.players[index]))
                })
            };
            let moving = pursue(mob, update, distance, &visible);
            if moving && delayed {
                mob.goals.set_hostile(state);
                return None;
            }
            state.melee_ticks = u8::from(moving && target.is_some());
            mob.goals.set_hostile(state);
            return target
                .map(|index| {
                    let player = &self.players[index];
                    Target {
                        feet: player.position,
                        eyes: Some(player.actor().eye_position()[1]),
                        pursuit: moving.then_some(Pursuit::Melee),
                    }
                })
                .or_else(|| {
                    (!moving).then_some(Target {
                        feet: mob.pos,
                        eyes: None,
                        pursuit: None,
                    })
                });
        }
        if matches!(
            mob.ty.hooks.attack,
            Some(AttackGoal::Raider(_) | AttackGoal::Witch | AttackGoal::Vex)
        ) {
            mob.goals.set_hostile(state);
            return self.raider_goal(slot, victim, hostile, delayed);
        }
        if delayed {
            mob.goals.set_hostile(state);
            mob.set_aggressive(false);
            // The last approach with a ranged weapon can run on while the
            // next melee check is pending.
            return mob.ranged_path().map(|end| Target {
                feet: [
                    f64::from(end.x) + 0.5,
                    f64::from(end.y),
                    f64::from(end.z) + 0.5,
                ],
                eyes: None,
                pursuit: Some(Pursuit::Ranged),
            });
        }
        if let Some(AttackGoal::Beam { elder }) = mob.ty.hooks.attack {
            mob.goals.set_hostile(state);
            return self.guardian_goal(slot, elder, victim, update);
        }
        if mob.ty.hooks.attack == Some(AttackGoal::Gusts) {
            mob.goals.set_hostile(state);
            return self.gust_goal(slot, victim);
        }
        if let Some(victim) = throw_at {
            mob.goals.set_hostile(state);
            return Some(self.throw_ice_ball(slot, victim, sight));
        }
        match mob.ty.hooks.attack {
            Some(AttackGoal::LargeFireball) => {
                mob.goals.set_hostile(state);
                self.ghast_attack(slot, target);
                return None;
            }
            Some(AttackGoal::Fireballs) => {
                mob.goals.set_hostile(state);
                return self.fireball_goal(slot, target);
            }
            Some(AttackGoal::Hop(hop)) => {
                mob.goals.set_hostile(state);
                let aim = target.map(|index| super::cube::Aim {
                    pos: self.players[index].position,
                    turns: true,
                    eager: hop.bite(mob).is_some(),
                    arrived: false,
                });
                return self.hop_goal(slot, aim, hop);
            }
            _ => {}
        }
        if target.is_none()
            && let Some(victim) = prey
            && let Some(melee) = &hostile.melee
        {
            return Some(self.melee_goal(slot, Living::Mob(victim), melee, state, None));
        }
        let Some(index) = target else {
            mob.goals.set_hostile(state);
            mob.set_aggressive(false);
            return None;
        };
        let player = &self.players[index];
        let target = Target {
            feet: player.position,
            eyes: Some(player.actor().eye_position()[1]),
            pursuit: None,
        };
        if let Some(ranged) = &hostile.ranged
            && let Some(hand) = ranged.hand(mob)
        {
            let visible = sight.unwrap_or_else(|| can_see(&self.world, mob, player));
            mob.goals.set_hostile(state);
            return Some(self.ranged_goal(
                slot,
                Living::Player(index),
                ranged,
                hand,
                visible,
                target,
            ));
        }
        let Some(melee) = &hostile.melee else {
            mob.goals.set_hostile(state);
            return Some(target);
        };
        Some(self.melee_goal(slot, Living::Player(index), melee, state, sight))
    }

    /// Chases a living target and hits it when in reach. Reuse the line of
    /// sight if the target check already worked it out this tick.
    pub(super) fn melee_goal(
        &mut self,
        slot: Slot,
        victim: Living,
        melee: &Melee,
        mut state: HostileState,
        sight: Option<bool>,
    ) -> Target {
        let (target, eyes, bounds) = self.melee_target(victim);
        let mob = self.entities.mob_mut(slot);
        let can_see = || sees(mob, eyes, &self.world);

        state.melee_ticks = state.melee_ticks.saturating_add(1);
        state.attack_cooldown = state.attack_cooldown.saturating_sub(1);
        let attacks = state.attack_cooldown == 0
            && armed_reach(mob, bounds, melee.reach)
            && sight.unwrap_or_else(can_see);
        if attacks {
            state.attack_cooldown = if super::nether::is_tusked(mob) && mob.age < 0 {
                15
            } else {
                melee.interval
            };
        }
        mob.goals.set_hostile(state);
        mob.set_aggressive(
            state.melee_ticks >= melee.raise_arms_after
                && state.attack_cooldown < melee.interval / 2,
        );
        if attacks {
            match victim {
                _ if super::nether::is_tusked(mob) => {
                    self.hoglin_attack(slot, victim, melee.damage);
                }
                _ => {
                    if mob.ty.hooks.attack
                        == Some(AttackGoal::Raider(
                            crate::entity::mob::vanilla::illager::Role::Ravager,
                        ))
                    {
                        mob.state[0] = 10;
                        let id = mob.id;
                        self.broadcast_entity(
                            id,
                            glowberry_protocol::encode(
                                &glowberry_protocol::packets::play::EntityEvent {
                                    entity_id: id,
                                    event: 4,
                                },
                            ),
                        );
                    }
                    self.strike_living(slot, victim, melee.damage);
                }
            }
        }
        target
    }

    pub(super) fn melee_target(&self, victim: Living) -> (Target, [f64; 3], Aabb) {
        let (feet, eyes, bounds) = match victim {
            Living::Player(index) => {
                let player = &self.players[index];
                (
                    player.position,
                    player.actor().eye_position(),
                    player.hitbox(),
                )
            }
            Living::Mob(slot) => {
                let mob = self.entities.mob(slot);
                (mob.pos, mob_eyes(mob), mob.bbox())
            }
            Living::Stand(slot) => {
                let stand = self.entities.stand(slot);
                (stand.pos, stand.eye(), stand.bounds())
            }
        };
        (
            Target {
                feet,
                eyes: Some(eyes[1]),
                pursuit: Some(Pursuit::Melee),
            },
            eyes,
            bounds,
        )
    }

    /// A mob's blow with whatever it holds, at `base` damage bare-handed.
    pub(in crate::game) fn strike_living(&mut self, slot: Slot, victim: Living, base: f32) -> bool {
        self.shove_living(slot, victim, base, None)
    }

    /// A blow that can come with a push of its own on top of the usual one.
    pub(in crate::game) fn shove_living(
        &mut self,
        slot: Slot,
        victim: Living,
        base: f32,
        shove: Option<Shove>,
    ) -> bool {
        let mob = self.entities.mob(slot);
        let weapon = mob.equipment("mainhand");
        let base = mob.attribute("minecraft:attack_damage", f64::from(base));
        let damage = melee_attribute(
            &weapon,
            "minecraft:attack_damage",
            base,
            base + weapon.item().melee().damage - 1.0,
            2048.0,
        );
        let source = (mob.id, mob.pos);
        let mut damage = (damage + mob.effects.attack_modifier()).max(0.0);
        let difficulty = self.world.difficulty();
        let hit_effect = mob.ty.hooks.hit_effect.and_then(|effect| {
            effect(
                mob,
                difficulty,
                self.world
                    .regional_difficulty(crate::world::chunk::ChunkPos::containing(
                        mob.pos[0], mob.pos[2],
                    )),
            )
        });
        let mut hit = HitSource::melee(Some(source));
        let fall = mob.fall as f32;
        let smash = combat::smashes(&weapon, fall);
        let kind = if smash {
            DamageKind::MaceSmash
        } else {
            combat::weapon::damage_kind(&weapon, mob.ty.hooks.melee_kind)
        };
        let enchanted = !enchantments::list(&weapon, false).is_empty();
        let context = enchanted.then(|| Context {
            attacker: Some(mob.type_id.name()),
            direct: Some(mob.type_id.name()),
            damage: Some(kind.registry_name()),
            ..victim.enchantment_context(self)
        });
        if let Some(context) = context {
            damage = enchantments::modify(&weapon, MAIN, ValueKind::Damage, damage, context, None);
        }
        if smash {
            damage += combat::smash_damage(&weapon, fall, context.unwrap_or_default());
        }
        if let Some(shove) = shove {
            hit.thrust = Some(shove.direction);
            hit.melee_knockback = shove.strength;
        } else {
            let own = mob
                .registered_attribute("minecraft:attack_knockback")
                .unwrap_or_default();
            hit.melee_knockback = context.map_or(own, |context| {
                f64::from(enchantments::modify(
                    &weapon,
                    MAIN,
                    ValueKind::Knockback,
                    own as f32,
                    context,
                    None,
                ))
            }) * 0.5;
            if hit.melee_knockback > 0. {
                let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
                hit.thrust = Some([-sin, cos]);
            }
        }
        if !self.apply_melee_hit(victim, kind, damage, hit, &weapon) {
            return false;
        }
        if shove.is_none() && hit.melee_knockback > 0. {
            let attacker = self.entities.mob_mut(slot);
            attacker.vel[0] *= 0.6;
            attacker.vel[2] *= 0.6;
        }
        if let Some((name, duration)) = hit_effect
            && let Some(id) = EffectId::named(name)
        {
            self.add_effect(victim, Effect::new(id, duration, 0, true));
        }
        if smash {
            self.smash(Living::Mob(slot), victim, victim.bounds(self), fall);
        }
        if let Some(context) = context {
            self.wind_burst(&weapon, source.1, fall);
            self.weapon_effects(victim, &weapon, context, true);
        }
        true
    }
}

/// A push along the ground, by a unit vector.
#[derive(Clone, Copy)]
pub(in crate::game) struct Shove {
    pub direction: [f64; 2],
    pub strength: f64,
}

pub(super) fn mob_eyes(mob: &Mob) -> [f64; 3] {
    let [x, y, z] = mob.pos;
    [x, y + mob.dimensions()[2], z]
}

pub(super) fn sees(mob: &Mob, eyes: [f64; 3], world: &crate::world::World) -> bool {
    !Ray::between(mob_eyes(mob), eyes).hits_collision(world)
}

fn nearest_prey(entities: &Entities, mob: &Mob, range: f64) -> Option<Slot> {
    let area = Aabb {
        min: mob.pos.map(|axis| axis - range),
        max: mob.pos.map(|axis| axis + range),
    };
    let mut nearest = None;
    let mut best = range * range;
    entities.visit_sections(&area, |slot| {
        if !Entities::is_mob(slot) {
            return;
        }
        let prey = entities.mob(slot);
        let distance = distance_squared(mob.pos, prey.pos);
        if distance <= best && can_hunt(mob, prey) {
            best = distance;
            nearest = Some(slot);
        }
    });
    nearest
}

fn can_hunt(hunter: &Mob, prey: &Mob) -> bool {
    if prey.health <= 0. || prey.id == hunter.id {
        return false;
    }
    if super::company::is_social(hunter) {
        return super::company::resents(hunter, prey);
    }
    if crate::entity::mob::vanilla::zombie::infects(hunter.type_id.name()) {
        return matches!(
            prey.type_id.name(),
            "minecraft:villager" | "minecraft:iron_golem" | "minecraft:wandering_trader"
        );
    }
    if matches!(hunter.ty.hooks.attack, Some(AttackGoal::Beam { .. })) {
        let min_sq = hunter
            .ty
            .hostile
            .as_ref()
            .map_or(0., |h| h.targeting.min_range * h.targeting.min_range);
        return matches!(
            prey.type_id.name(),
            "minecraft:squid" | "minecraft:glow_squid" | "minecraft:axolotl"
        ) && (hunter.goal_target == prey.id
            || min_sq == 0.
            || distance_squared(hunter.pos, prey.pos) > min_sq);
    }
    if hunter.ty.hooks.attack == Some(AttackGoal::IceBalls) {
        return prey.villager().is_some();
    }
    if hunter.ty.hooks.attack == Some(AttackGoal::Gusts) {
        return prey.type_id.name() == "minecraft:iron_golem" && hunter.breeze_notices(prey.id);
    }
    let johnny = hunter.ty.hooks.attack
        == Some(AttackGoal::Raider(
            crate::entity::mob::vanilla::illager::Role::Vindicator,
        ))
        && hunter.extra.as_ref().is_some_and(|n| {
            n.bool("Johnny") == Some(true)
                || n.str("CustomName") == Some("Johnny")
                || n.compound("CustomName").and_then(|c| c.str("text")) == Some("Johnny")
        });
    (johnny && !glowberry_data::tags::entity_type::ILLAGER_FRIENDS.contains(prey.type_id.0))
        || prey.type_id.name() == "minecraft:iron_golem"
        || (prey.villager().is_some() && prey.age >= 0)
}

/// How far away a mob can pick out `player`: less when they crouch, are
/// invisible or wearing equipment that hides them from it.
pub(in crate::game) fn visible_range(player: &Player, range: f64, observer: EntityTypeId) -> f64 {
    let mut visible_range = range;
    if player.effects.level("minecraft:invisibility") > 0 {
        let armour = crate::inventory::ARMOUR
            .filter(|&slot| !player.inventory.slot(slot).is_empty())
            .count();
        visible_range *= 0.7 * (armour as f64 / 4.0).max(0.1);
    }
    if player.crouching() {
        visible_range *= 0.8;
    }
    for slot in crate::inventory::ARMOUR {
        let stack = player.inventory.slot(slot);
        if !stack.is_empty()
            && let Some(scale) = visibility(stack, observer)
            && crate::inventory::armour_slot(stack) == Some(slot)
        {
            visible_range *= f64::from(scale);
        }
    }
    visible_range.max(2.)
}

fn visibility(stack: &glowberry_protocol::item::ItemStack, observer: EntityTypeId) -> Option<f32> {
    use glowberry_protocol::item::{Component, ComponentValue as V};
    let Some(patch) = enchantments::component(stack, "minecraft:mob_visibility") else {
        return stack.item().mob_visibility(observer);
    };
    let Component::Other(V::Record(fields)) = patch? else {
        return None;
    };
    let [targets, V::Float(scale)] = fields.as_ref() else {
        return None;
    };
    let matches = match targets {
        V::RegistryTag(name) => TagKey::lookup("minecraft:entity_type", name)
            .is_some_and(|tag| tag.contains(observer.0)),
        V::RegistryList(ids) => ids.contains(&V::VarInt(i32::from(observer.0))),
        _ => false,
    };
    matches.then(|| f32::from_bits(*scale))
}

/// Cubes only go after players within four blocks of their own height.
fn within_height(mob: &Mob, player: &Player) -> bool {
    !matches!(
        mob.ty.hooks.attack,
        Some(AttackGoal::Hop(_) | AttackGoal::LargeFireball)
    ) || (player.position[1] - mob.pos[1]).abs() <= 4.0
}

pub(super) fn attackable(player: &Player) -> bool {
    matches!(player.game_mode, GameMode::Survival | GameMode::Adventure)
        && !player.vitals.is_dead()
        && !player.credits_pending
}

pub(in crate::game) fn armed_reach(mob: &Mob, target: Aabb, reach: f64) -> bool {
    let bounds = mob.bbox();
    let Some(held) = mob.equipment_data("mainhand") else {
        return melee_reach(bounds, target, reach);
    };
    // Chasing a target can leave the cooldown at zero for many ticks.
    // Only decode a patch when it can change reach.
    let stack = if held.compound("components").is_some_and(|patch| {
        patch.iter().any(|(key, _)| {
            matches!(
                key,
                "attack_range"
                    | "minecraft:attack_range"
                    | "!attack_range"
                    | "!minecraft:attack_range"
            )
        })
    }) {
        mob.equipment("mainhand")
    } else {
        let Some(item) = held.str("id").and_then(glowberry_data::ItemId::from_name) else {
            return melee_reach(bounds, target, reach);
        };
        glowberry_protocol::item::ItemStack::new(item, 1, None)
    };
    let Some(range) = combat::weapon::range(&stack, false) else {
        return melee_reach(bounds, target, reach);
    };
    // Mobs measure from the sides of their box, without the player's ray margin.
    melee_reach(bounds, target, range.max * range.mob_factor)
        && (range.min == 0. || !melee_reach(bounds, target, range.min * range.mob_factor))
}

pub(super) fn melee_reach(mob: Aabb, player: Aabb, reach: f64) -> bool {
    (0..3).all(|axis| {
        let expansion = if axis == 1 { 0.0 } else { reach };
        mob.min[axis] - expansion < player.max[axis] && mob.max[axis] + expansion > player.min[axis]
    })
}

pub(in crate::game) fn mob_damage(damage: f32, difficulty: Difficulty) -> f32 {
    match difficulty {
        Difficulty::Peaceful => 0.0,
        Difficulty::Easy => damage.min(damage * 0.5 + 1.0),
        Difficulty::Normal => damage,
        Difficulty::Hard => damage * 1.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zombie_reach_matches_vanilla_at_edges_and_corners() {
        let ty = crate::entity::mob::test_type("zombie");
        let mut mob = Mob::new(ty, 1, [0.0; 3]);
        let reach = mob
            .ty
            .hostile
            .as_ref()
            .unwrap()
            .melee
            .as_ref()
            .unwrap()
            .reach;

        // Centre offsets at the measured boundary in tools/movement-probe.
        for (age, horizontal, above) in [
            (0, 1.428285672351, 1.950000047680),
            (-24000, 1.373285665199, 0.980000019070),
        ] {
            mob.age = age;
            let bounds = mob.bbox();
            for direction in [
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0],
            ] {
                let limit = match direction[1] {
                    1.0 => above,
                    -1.0 => 1.799999952313,
                    _ => horizontal,
                };
                let player_at =
                    |offset| crate::block::bounding_box(direction.map(|axis| axis * offset), 1.8);
                assert!(melee_reach(bounds, player_at(limit - 1.0e-9), reach));
                assert!(!melee_reach(bounds, player_at(limit + 1.0e-9), reach));
            }
        }
    }

    #[test]
    fn unarmed_zombie_damage_matches_each_difficulty() {
        for (difficulty, expected) in [
            (Difficulty::Peaceful, 0.0),
            (Difficulty::Easy, 2.5),
            (Difficulty::Normal, 3.0),
            (Difficulty::Hard, 4.5),
        ] {
            assert_eq!(mob_damage(3.0, difficulty), expected);
        }
    }
}

#[cfg(test)]
#[test]
fn players_watching_end_credits_cannot_be_targeted() {
    use crate::game::entity_chunks::tests::{TestWorld, join_probe, open_game};

    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-hostile-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    join_probe(&mut game, [0.5, 64.0, 0.5]);
    let player = &mut game.players[0];
    assert!(attackable(player));
    player.credits_pending = true;
    assert!(!attackable(player));
    game.shutdown();
}
