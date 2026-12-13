//! Entity ticking, mob interactions and client tracking on the game thread.

mod breeding;
pub(super) mod nether;
use crate::enchantments::{self as enchanting, Context as EnchantContext};
use glowberry_data::enchantments::ValueKind;
pub(super) mod hostile;
pub(super) use hostile::mob_damage;
mod blaze;
mod cube;
mod enderman;
mod frostbite;
mod ghast;
mod ranged;
mod spider;

use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, SoundEventId, StaticRegistry, SyncedRegistry, tags};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Text, encode,
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::{
        block::{Hand, Sound},
        play::{self, EntityData, GameMode, pack_angle},
    },
};
use smallvec::SmallVec;

use super::{Game, Player, projectiles::HitSource};
use crate::{
    entity::{
        ARROWS, BOBBERS, CLOUDS, EYES, Entities, FALLING_BLOCKS, FIREBALLS, ICE_BALLS, ITEMS,
        LARGE_FIREBALLS, ORBS, Slot, TNT, WIND_CHARGES, falling_block,
        item::BLOCK_DROP_DELAY,
        mob::{
            AttackGoal, Hazard, Metadata, Mob, MobAction, MobSound, Pursuit, Target,
            vanilla::{cube as cubes, storm, strider},
        },
        physics, projectile,
        saved::{self, StoredEntity},
        tnt,
    },
    loot,
    vitals::DamageKind,
    world::chunk::ChunkPos,
};

#[derive(Debug)]
pub(crate) enum SummonError {
    InvalidData,
    DuplicateUuid,
}

impl Game {
    pub(crate) fn summonable_types(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.world
            .mob_registry()
            .names()
            .chain([
                saved::ITEM,
                saved::ORB,
                falling_block::NAME,
                tnt::NAME,
                crate::entity::cloud::NAME,
            ])
            .chain(projectile::TYPES.iter().map(|ty| ty.name))
    }

    pub(crate) fn summonable_name(&self, name: &str) -> Option<&'static str> {
        let id = EntityTypeId::from_name(name)?;
        let name = id.name();
        (matches!(
            name,
            saved::ITEM | saved::ORB | falling_block::NAME | tnt::NAME | crate::entity::cloud::NAME
        ) || projectile::TYPES.iter().any(|ty| ty.name == name)
            || self.world.mob_registry().get(id).is_some())
        .then_some(name)
    }

    pub(crate) fn summon(
        &mut self,
        kind: &str,
        pos: [f64; 3],
        mut nbt: Compound,
    ) -> Result<Slot, SummonError> {
        let entry = saved::summoned(
            kind,
            pos,
            crate::host::uuid().as_u128(),
            &mut nbt,
            self.world.mob_registry(),
        )
        .ok_or(SummonError::InvalidData)?;
        let uuid = match &entry {
            StoredEntity::Mob(mob) => mob.uuid.as_u128(),
            StoredEntity::Item(item) => item.uuid,
            StoredEntity::Orb(orb) => orb.uuid,
            StoredEntity::Arrow(arrow) => arrow.uuid,
            StoredEntity::FallingBlock(entity) => entity.uuid,
            StoredEntity::Tnt(entity) => entity.uuid,
            StoredEntity::Fireball(entity) => entity.uuid,
            StoredEntity::Cloud(entity) => entity.uuid,
            StoredEntity::Eye(entity) => entity.uuid,
            StoredEntity::Raw(_) => return Err(SummonError::InvalidData),
        };
        if self.players.iter().any(|p| p.uuid.as_u128() == uuid)
            || (0..self.entities.len())
                .any(|index| self.entities.identity(self.entities.at(index)).1 == uuid)
        {
            return Err(SummonError::DuplicateUuid);
        }
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        Ok(match entry {
            StoredEntity::Mob(mut mob) => {
                mob.id = id;
                if matches!(mob.ty.hooks.attack, Some(AttackGoal::Hop(_))) && !nbt.contains("Size")
                {
                    let difficulty = self
                        .world
                        .spawn_equipment_factor(ChunkPos::containing(pos[0], pos[2]));
                    let mut random = glowberry_features::random::FeatureRandom::new(uuid as i64);
                    cubes::roll_size(&mut mob, difficulty, &mut random);
                }
                if let Some(summoned) = mob.ty.hooks.summoned {
                    summoned(&mut mob, &nbt, &mut self.rng);
                }
                if mob.type_id.name() == crate::entity::mob::nether::BRUTE {
                    nether::set_brute_home(&mut mob, self.world.dimension().id());
                }
                if let Some(villager) = mob.villager_mut() {
                    let biome = self.world.biome(pos.map(|v| v.floor() as i32));
                    villager.settle_kind(crate::entity::mob::villager::biome_name(biome));
                }
                self.entities.add_mob(mob, self.world.mob_registry())
            }
            StoredEntity::Item(mut item) => {
                if item.stack.is_empty() {
                    return Err(SummonError::InvalidData);
                }
                item.id = id;
                self.entities.add_item(item)
            }
            StoredEntity::Orb(mut orb) => {
                orb.id = id;
                self.entities.add_orb(orb)
            }
            StoredEntity::Arrow(mut arrow) => {
                arrow.id = id;
                self.entities.add_arrow(arrow)
            }
            StoredEntity::FallingBlock(mut entity) => {
                entity.id = id;
                self.entities.add_falling_block(entity)
            }
            StoredEntity::Tnt(mut entity) => {
                entity.id = id;
                self.entities.add_tnt(entity)
            }
            StoredEntity::Fireball(mut entity) => {
                entity.id = id;
                self.entities.add_fireball(entity)
            }
            StoredEntity::Cloud(mut entity) => {
                entity.id = id;
                self.entities.add_cloud(entity)
            }
            StoredEntity::Eye(mut entity) => {
                entity.id = id;
                self.entities.add_eye(entity)
            }
            StoredEntity::Raw(_) => unreachable!("raw entity rejected above"),
        })
    }

    pub(super) fn tick_entities(&mut self) {
        for player in &mut self.players {
            player.update_attack_item(self.ticks);
        }
        let rain = self.world.rain_level();
        let shade = if self.dimension().has_fixed_time() {
            self.world.sky_darken()
        } else {
            super::spawning::sky_darken(
                self.world.day_time(),
                rain,
                self.world.thunder_level() * rain,
            )
        };
        // Drops appended during this pass get their first tick next time.
        for index in 0..self.entities.len() {
            let slot = self.entities.at(index);
            match slot.pool() {
                ITEMS => self.tick_item(slot),
                ORBS => self.tick_orb(slot),
                ARROWS => {
                    let before = self.entities.arrow(slot).pos;
                    self.tick_arrow(slot);
                    self.tick_arrow_cauldron(slot, before);
                }
                FALLING_BLOCKS => self.tick_falling_block(slot),
                TNT => self.tick_tnt(slot),
                FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => self.tick_fireball(slot),
                CLOUDS => self.tick_cloud(slot),
                BOBBERS => self.tick_bobber(slot),
                EYES => self.tick_eye(slot),
                _ => self.tick_mob(slot, shade),
            }
        }
    }

    fn tick_mob(&mut self, slot: Slot, shade: u8) {
        let mob = self.entities.mob(slot);
        let before = mob.pos;
        if !self
            .world
            .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            return;
        }
        if let Some(hostile) = &mob.ty.hostile
            && self.hostile_despawn(slot, &hostile.despawn, shade)
        {
            return;
        }
        if self.entities.mob(slot).type_id.name() == storm::HORSE && self.tick_trap(slot) {
            return;
        }
        self.tick_mob_effects(slot);
        if self.tick_zombification(slot) {
            return;
        }
        self.tick_villager(slot);
        let mob = self.entities.mob(slot);
        if let Some(hostile) = &mob.ty.hostile {
            if mob.health > 0.0
                && let Some(before_tick) = mob.ty.hooks.before_tick
            {
                let mob = self.entities.mob_mut(slot);
                let action = before_tick(mob);
                if matches!(action, Some(MobAction::Discard)) {
                    mob.death_ticks = 20;
                    return;
                }
                if matches!(
                    action,
                    Some(
                        MobAction::PrimeFuse
                            | MobAction::Explode {
                                just_primed: true,
                                ..
                            }
                    )
                ) && !mob.flags.silent()
                {
                    let pos = mob.pos;
                    self.entity_sound_from("minecraft:entity.creeper.primed", pos, 1.0, 0.5, 5);
                }
                if let Some(MobAction::Explode { power, .. }) = action {
                    let mob = self.entities.mob_mut(slot);
                    let explosion = super::explosion::Explosion::mob(mob, power);
                    // Keep the source addressable for death messages until the entity sweep.
                    mob.death_ticks = 20;
                    self.explode(explosion);
                    self.creeper_cloud(slot);
                    return;
                }
            }
            self.tick_hostile_fire(slot, hostile);
        }
        self.tick_water_sensitivity(slot);
        let mob = self.entities.mob(slot);
        // Mobs count down their damage cooldown later, in their movement tick.
        let [width, _, eyes] = mob.dimensions();
        let [x, y, z] = mob.pos;
        if mob.health > 0.0
            && physics::eyes_in_wall(
                &self.world,
                [x, y + f64::from(eyes as f32), z],
                width as f32,
            )
        {
            self.damage_mob(
                slot,
                1.0,
                DamageKind::InWall.registry_name(),
                None,
                0,
                false,
            );
        }
        let mob = self.entities.mob(slot);
        let target = if let Some(hostile) = &mob.ty.hostile {
            if !mob.no_ai && mob.health > 0.0 {
                self.tick_neutral_anger(slot);
                if let Some(admire) = self.piglin_items(slot) {
                    Some(admire)
                } else if let Some(avoid) = self.hoglin_avoidance(slot) {
                    avoid
                } else if self.world.difficulty() != glowberry_anvil::Difficulty::Peaceful {
                    self.hostile_goal(slot, hostile)
                        .or_else(|| self.brute_guard(slot))
                } else {
                    None
                }
            } else {
                None
            }
        } else if !mob.no_ai && mob.health > 0.0 {
            find_target(mob, &self.players)
        } else {
            None
        };
        let mob = self.entities.mob(slot);
        let target = if mob.ty.breeding.is_some()
            && (mob.age < 0 || mob.goals.in_love() > 0 || mob.goal_target != 0)
            && (mob.ty.hostile.is_none() || (target.is_none() && !nether::hoglin_pacified(mob)))
        {
            self.animal_goal(slot, target).or(target)
        } else {
            target
        };
        // Villagers go where their day takes them instead.
        let target = if self.entities.mob(slot).villager().is_some() {
            self.villager_goal(slot)
        } else {
            target
        };
        if self.entities.mob(slot).type_id.name() == crate::entity::mob::vanilla::ghast::NAME {
            self.fly_ghast(slot);
        }
        // Anything that moved the mob before this, such as a teleport, has
        // already refiled it.
        let before = self.entities.mob(slot).pos;
        let mob = self.entities.mob_mut(slot);
        if mob.ty.hooks.lava_walker {
            strider::update_temperature(mob, &self.world);
        }
        let mount = mob.data::<storm::Riding>().map(|riding| riding.0);
        let step = if mob.ty.hooks.flying || mount.is_some() {
            None
        } else {
            mob.navigate(
                &self.world,
                &mut self.pathfinder,
                target.as_ref(),
                &mut self.rng,
            )
        };
        let mut result = mob.tick(&self.world, target.as_ref(), step, &mut self.rng);
        if let Some(AttackGoal::Hop(hop)) = mob.ty.hooks.attack {
            self.cube_landing(slot, hop);
        }
        if let Some(horse) = mount {
            self.follow_mount(slot, horse);
        }
        self.entities.refile(slot, before);
        let mob = self.entities.mob(slot);
        if result.landed_from > 0.5 && mob.health > 0.0 {
            self.land_on_block(mob.bbox(), result.landed_from, false);
        }
        let mob = self.entities.mob(slot);
        let powder = super::effects::in_powder_snow(&self.world, mob.bbox());
        self.tick_mob_freezing(slot, powder);
        if self.tick_ice_conversion(slot, powder) {
            return;
        }
        let mob = self.entities.mob(slot);
        if mob.on_ground
            && mob.health > 0.0
            && !glowberry_data::tags::entity_type::DOES_NOT_BREAK_BRITTLE_ICE
                .contains(mob.type_id.0)
        {
            self.step_on_brittle_ice(mob.pos, None);
        }
        if let Some((kind, amount)) = result.damage {
            let source = match kind {
                Hazard::Fall => "minecraft:fall",
                Hazard::Stalagmite => "minecraft:stalagmite",
                Hazard::Drown => "minecraft:drown",
                Hazard::Fire => "minecraft:on_fire",
                Hazard::Lava => "minecraft:lava",
                Hazard::Void => "minecraft:out_of_world",
            };
            self.damage_mob(slot, amount, source, None, 0, matches!(kind, Hazard::Void));
            self.entities
                .mob_mut(slot)
                .advance_life(&mut self.rng, &mut result);
        }
        if self.entities.mob(slot).villager().is_some() {
            self.pick_up_villager_items(slot);
        }
        if self.entities.mob(slot).type_id.name() == crate::entity::mob::vanilla::frostbite::NAME {
            self.frostbite_pickup(slot);
        }
        self.tick_mob_contact(slot, before);
        self.bubble_particles(result.bubble_surfaces);
        if result.growth_particle {
            self.send_growth_particle(slot);
        }
        if let Some(drop) = result.drop {
            let mob = self.entities.mob(slot);
            if mob.health > 0.0 {
                let (pos, silent) = (mob.pos, mob.flags.silent());
                let drop = drop(mob);
                self.mob_drop(pos, drop.stack);
                if !silent {
                    self.entity_sound(drop.sound, pos, 1.0, 1.0);
                }
            }
        }
        if result.ambient {
            self.mob_sound(slot, MobSound::Ambient, 1.0);
        }
        if result.step {
            self.mob_sound(slot, MobSound::Step, 0.15);
        }
    }

    fn reachable_mob(&self, player_index: usize, id: i32, range: f64) -> Option<Slot> {
        let player = &self.players[player_index];
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !player.tracking.contains(&id)
        {
            return None;
        }
        let slot = self.entities.by_id(id)?;
        if !Entities::is_mob(slot) {
            return None;
        }
        let mob = self.entities.mob(slot);
        (mob.health > 0.0
            && distance_to_box(player.actor().eye_position(), mob.bbox()) < range * range)
            .then_some(slot)
    }

    pub(super) fn attack_mob(&mut self, index: usize, id: i32) {
        if self.deflect_fireball(index, id) {
            return;
        }
        // The server allows the vanilla interaction range plus a 3-block
        // tolerance for the position the attacking client's already seen.
        let Some(slot) = self.reachable_mob(index, id, 6.0) else {
            return;
        };
        let player = &mut self.players[index];
        player.update_attack_item(self.ticks);
        let weapon = player.inventory.main_hand();
        let base = weapon.item().melee();
        if base.piercing {
            return;
        }
        let damage = (melee_attribute(weapon, "minecraft:attack_damage", 1.0, base.damage, 2048.0)
            + player.effects.attack_modifier())
        .max(0.0);
        let speed = melee_attribute(weapon, "minecraft:attack_speed", 4.0, base.speed, 1024.0)
            * player.effects.attack_speed_multiplier();
        let elapsed = player
            .last_attack
            .map_or(u64::MAX, |last| self.ticks.saturating_sub(last));
        let charge = attack_charge(elapsed, speed);
        let full = charge > 0.9;
        let critical = full
            && !player.on_ground
            && !player.flying
            && !player.sprinting
            && player.effects.level("minecraft:blindness") == 0
            && player.vitals.fall_distance > 0.0
            && !physics::in_water(&self.world, player.position);
        let context = EnchantContext::melee(self.entities.mob(slot).type_id.name());
        let enchanted = enchanting::modify(
            weapon,
            enchanting::MAIN,
            ValueKind::Damage,
            damage,
            context,
            None,
        ) - damage;
        let damage = scaled_damage(damage, charge, critical) + enchanted * charge;
        let looting = loot::enchantment_level(weapon, "minecraft:looting");
        let flame = (enchanting::burn_seconds(weapon, context) * 20.0) as i16;
        let knockback = f64::from(enchanting::modify(
            weapon,
            enchanting::MAIN,
            ValueKind::Knockback,
            0.0,
            context,
            None,
        )) * 0.5
            + if full && player.sprinting { 0.5 } else { 0.0 };
        let weapon = weapon.clone();
        let (attacker, pos, yaw) = (player.entity_id, player.position, player.yaw);
        player.last_attack = Some(self.ticks);
        if damage <= 0.0 {
            return;
        }

        if self.damage_mob(
            slot,
            damage,
            "minecraft:player_attack",
            Some((attacker, pos)),
            looting,
            false,
        ) {
            if flame > 0 {
                self.entities.mob_mut(slot).ignite(flame);
            }
            for effect in enchanting::inflicted(&weapon, context, &mut self.rng) {
                self.add_effect(super::effects::Living::Mob(slot), effect);
            }
            if knockback > 0.0 {
                let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
                self.entities
                    .mob_mut(slot)
                    .knockback([-sin, cos], knockback, &mut self.rng);
            }
            if critical {
                self.broadcast_entity(
                    id,
                    encode(&play::Animate {
                        entity_id: id,
                        action: play::EntityAnimation::CriticalHit,
                    }),
                );
            }
            let sound = if critical {
                "minecraft:entity.player.attack.crit"
            } else if knockback > 0.0 {
                "minecraft:entity.player.attack.knockback"
            } else if full {
                "minecraft:entity.player.attack.strong"
            } else {
                "minecraft:entity.player.attack.weak"
            };
            self.entity_sound_from(sound, pos, 1.0, 1.0, 7);
            self.players[index].vitals.add_exhaustion(0.1);
            self.damage_held_item(index, false, u16::from(base.durability));
        } else {
            self.entity_sound_from("minecraft:entity.player.attack.nodamage", pos, 1.0, 1.0, 7);
        }
    }

    pub(super) fn damage_mob(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attacker: Option<(i32, [f64; 3])>,
        looting: u8,
        bypass: bool,
    ) -> bool {
        self.damage_mob_from(
            slot,
            amount,
            source,
            HitSource::melee(attacker),
            looting,
            bypass,
        )
    }

    pub(super) fn damage_mob_from(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        if self.entities.mob(slot).ty.hooks.attack == Some(crate::entity::mob::AttackGoal::Gaze) {
            return self.hurt_enderman(slot, amount, source, attack, looting, bypass);
        }
        self.hurt_mob_from(slot, amount, source, attack, looting, bypass)
    }

    fn hurt_mob_from(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        // At the edge of a splash, damage can round to zero and still credit the thrower.
        let potion = source == "minecraft:indirect_magic";
        if amount == 0.0 && source != "minecraft:thrown" && !potion {
            return false;
        }
        let arrow = source == "minecraft:arrow";
        let melee = source == "minecraft:player_attack";
        let thrown = matches!(source, "minecraft:thrown" | "minecraft:wind_charge");
        let attacker = attack
            .cause
            .and_then(|(id, _)| self.players.iter().find(|p| p.entity_id == id));
        // Credit a player for their projectiles independently of which item hit.
        let player_attack = melee || ((arrow || thrown) && attacker.is_some());
        let victim = self.entities.mob(slot).type_id.name();
        let amount = if glowberry_data::tags::entity_type::FREEZE_HURTS_EXTRA_TYPES
            .contains(self.entities.mob(slot).type_id.0)
            && crate::enchantments::damage_tag(
                source,
                glowberry_data::tags::damage_type::IS_FREEZING,
            ) {
            amount * 5.0
        } else {
            amount
        };
        let reflected_ghast_shot = victim == crate::entity::mob::vanilla::ghast::NAME
            && source == "minecraft:fireball"
            && attacker.is_some()
            && attack.direct.is_some_and(|id| {
                self.entities
                    .by_id(id)
                    .is_some_and(|slot| slot.pool() == crate::entity::LARGE_FIREBALLS)
            });
        let context = if arrow {
            EnchantContext::arrow(victim, attacker.map(|_| "minecraft:player"))
        } else if melee {
            EnchantContext::melee(victim)
        } else if thrown {
            EnchantContext {
                target: Some(victim),
                attacker: attacker.map(|_| "minecraft:player"),
                direct: attack
                    .direct
                    .and_then(|id| self.entities.by_id(id))
                    .map(|slot| self.entities.description(slot).0),
                damage: Some(source),
                item: None,
            }
        } else {
            EnchantContext {
                damage: Some(source),
                ..EnchantContext::default()
            }
        };
        let weapon = if arrow {
            attack
                .direct
                .and_then(|id| self.entities.by_id(id))
                .filter(|slot| slot.pool() == crate::entity::ARROWS)
                .map(|slot| self.entities.arrow(slot).weapon.clone())
        } else if thrown {
            None
        } else {
            attacker.map(|attacker| attacker.inventory.main_hand().clone())
        };
        let drop_bonus = weapon.as_ref().map_or(0.0, |weapon| {
            enchanting::modify(
                weapon,
                enchanting::MAIN,
                ValueKind::EquipmentDrops,
                0.0,
                context,
                None,
            )
        });
        let mob = self.entities.mob_mut(slot);
        if (mob.ty.hooks.fire_immune
            && !reflected_ghast_shot
            && enchanting::damage_tag(source, tags::damage_type::IS_FIRE))
            || (matches!(source, "minecraft:on_fire" | "minecraft:lava")
                && mob.effects.level("minecraft:fire_resistance") > 0)
        {
            return false;
        }
        let resistance = mob.effects.resistance(source);
        let explosion = matches!(source, "minecraft:explosion" | "minecraft:player_explosion");
        let falling = matches!(
            source,
            "minecraft:falling_anvil" | "minecraft:falling_stalactite" | "minecraft:falling_block"
        );
        let mut defence = [0.0; 2];
        let mut protection = 0.0;
        let uses_armour = !enchanting::damage_tag(source, tags::damage_type::BYPASSES_ARMOR);
        let uses_effects = !enchanting::damage_tag(source, tags::damage_type::BYPASSES_EFFECTS);
        if uses_armour {
            let natural = mob
                .ty
                .hostile
                .as_ref()
                .map_or(0.0, |hostile| hostile.armour);
            defence[0] = mob.attribute("minecraft:armor", f64::from(natural)) as f32;
            defence[1] = mob.attribute("minecraft:armor_toughness", 0.0) as f32;
        }
        for (slot, _, equipment) in mob.equipped() {
            let mask = 1 << slot;
            if enchanting::immune(&equipment, mask, context) {
                return false;
            }
            if uses_armour && (2..=5).contains(&slot) {
                let [points, toughness] = armour(&equipment, i32::from(slot) + 2);
                defence[0] += points;
                defence[1] += toughness;
            }
            if uses_effects {
                protection = enchanting::modify(
                    &equipment,
                    mask,
                    ValueKind::Protection,
                    protection,
                    context,
                    None,
                );
            }
        }
        let mitigate = |damage| {
            let armour = crate::vitals::armour_fraction(damage, defence[0], defence[1]);
            let armour = weapon
                .as_ref()
                .filter(|_| uses_armour)
                .map_or(armour, |weapon| {
                    enchanting::modify(
                        weapon,
                        enchanting::MAIN,
                        ValueKind::ArmourEffectiveness,
                        armour,
                        context,
                        None,
                    )
                });
            damage
                * (1.0 - armour.clamp(0.0, 1.0))
                * (1.0 - protection.clamp(0.0, 20.0) / 25.0)
                * resistance
        };
        let amount = if reflected_ghast_shot {
            1000.0
        } else if falling && !mob.equipment("head").is_empty() {
            amount * 0.75
        } else {
            amount
        };
        let Some(hurt) = mob.hurt_mitigated(amount, bypass, mitigate) else {
            return false;
        };
        let mut thorns = SmallVec::<[f32; 4]>::new();
        if player_attack {
            for (slot, _, stack) in mob.equipped() {
                thorns.extend(
                    enchanting::retaliation(&stack, 1 << slot, &mut self.rng)
                        .into_iter()
                        .map(|(damage, _)| damage),
                );
            }
        }
        let (id, pos) = (mob.id, mob.pos);
        if player_attack || reflected_ghast_shot || (potion && attacker.is_some()) {
            mob.player_damage_ticks = 100;
        }
        if mob.ty.hostile.is_none() {
            mob.flee();
        }
        // A blast pushes with its own impulse, so only direct hits knock back here.
        if hurt.animate
            && !potion
            && !explosion
            && let Some((_, at)) = attack.cause
        {
            let mut away = attack.direction.unwrap_or([pos[0] - at[0], pos[2] - at[2]]);
            if away[0].hypot(away[1]) < 0.001 {
                away = [
                    self.rng.between_f64(-1.0, 1.0),
                    self.rng.between_f64(-1.0, 1.0),
                ];
            }
            let scale = if arrow {
                1.0 - mob
                    .attribute("minecraft:knockback_resistance", 0.0)
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            if scale > 0.0 {
                mob.knockback(away, f64::from(0.4_f32) * scale, &mut self.rng);
            }
        }
        if hurt.animate {
            let damage_type = SyncedRegistry::get("minecraft:damage_type")
                .and_then(|r| r.id_of(source))
                .expect("vanilla damage type") as i32;
            self.broadcast_entity(
                id,
                encode(&play::DamageEvent {
                    entity_id: id,
                    source_type: damage_type,
                    source_cause_id: attack.cause.map(|(id, _)| id),
                    source_direct_id: attack.direct,
                    source_position: None,
                }),
            );
            self.mob_sound(
                slot,
                if hurt.killed {
                    MobSound::Death
                } else {
                    MobSound::Hurt
                },
                1.0,
            );
        }
        if hurt.killed {
            // A save can run before the rider's next movement tick.
            if let Some(passenger) = self.entities.mob(slot).data::<storm::MountedBy>()
                && let Some(rider) = self.entities.by_id(passenger.0)
            {
                self.entities.mob_mut(rider).data = None;
                self.broadcast_entity(
                    id,
                    encode(&play::SetPassengers {
                        vehicle: id,
                        passengers: &[],
                    }),
                );
            }
            let mob = self.entities.mob_mut(slot);
            if mob
                .ty
                .hostile
                .as_ref()
                .is_some_and(|hostile| hostile.ranged.is_some())
            {
                ranged::clear(mob);
                mob.set_aggressive(false);
            }
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 3,
                }),
            );
            if self
                .world
                .game_rules()
                .get_bool("minecraft:mob_drops", true)
            {
                let mob = self.entities.mob(slot);
                let drops = loot::mob_drops(mob, looting, &mut self.rng);
                let equipped = loot::mob_equipment_drops(mob, drop_bonus, &mut self.rng);
                for stack in drops.chain(equipped) {
                    self.mob_drop(pos, stack);
                }
                if reflected_ghast_shot {
                    self.mob_drop(pos, loot::farm_stack("music_disc_tears", 1));
                }
                self.drop_piglin_inventory(slot, false);
                let points = loot::mob_experience(self.entities.mob(slot), &mut self.rng);
                if points > 0 {
                    self.spawn_experience(pos, points);
                }
            }
        }
        if let Some(index) = attack.cause.and_then(|(attacker, _)| {
            self.players
                .iter()
                .position(|player| player.entity_id == attacker)
        }) {
            if !hurt.killed {
                self.anger_from_hit(slot, index);
            }
            for damage in thorns {
                self.hurt(index, crate::vitals::DamageKind::Thorns, damage);
            }
        }
        true
    }

    pub(super) fn interact_mob(&mut self, index: usize, id: i32, hand: Hand) {
        let Some(slot) = self.reachable_mob(index, id, 6.0) else {
            return;
        };
        if self.offer_piglin_ingot(slot, index, hand)
            || self.use_villager(index, slot, hand == Hand::Main)
        {
            return;
        }
        let player = &self.players[index];
        let tool = match hand {
            Hand::Main => player.inventory.main_hand(),
            Hand::Off => player.inventory.off_hand(),
        };
        let mob = self.entities.mob_mut(slot);
        if let Some(saddle) = strider::put_on_saddle(mob, tool) {
            let (pos, silent) = (mob.pos, mob.flags.silent());
            if player.game_mode != GameMode::Creative {
                self.players[index].inventory.consume(hand == Hand::Off, 1);
            }
            self.broadcast_entity(
                id,
                encode(&play::SetEquipment {
                    entity_id: id,
                    slots: &[(7, saddle)],
                }),
            );
            if !silent {
                self.entity_sound("minecraft:entity.strider.saddle", pos, 1.0, 1.0);
            }
            return;
        }
        let Some(interaction) = mob
            .ty
            .hooks
            .interact
            .and_then(|interact| interact(mob, tool.item(), &mut self.rng))
        else {
            if !tool.is_empty() {
                self.feed_mob(index, slot, hand == Hand::Off, tool.item());
            }
            return;
        };
        let (pos, silent) = (mob.pos, mob.flags.silent());
        let source = if mob.ty.hostile.is_some() { 5 } else { 6 };
        if let Some((stack, rolls)) = interaction.drops {
            for _ in 0..rolls {
                self.mob_drop(pos, stack.clone());
            }
        }
        if !silent {
            self.entity_sound_from(interaction.sound, pos, 1.0, interaction.pitch, source);
        }
        let off_hand = hand == Hand::Off;
        if interaction.consume && self.players[index].game_mode != GameMode::Creative {
            self.players[index].inventory.consume(off_hand, 1);
        }
        self.damage_held_item(index, off_hand, interaction.tool_damage);
    }

    fn mob_drop(&mut self, pos: [f64; 3], stack: ItemStack) {
        let vel = [
            self.rng.between_f64(-0.1, 0.1),
            0.2,
            self.rng.between_f64(-0.1, 0.1),
        ];
        self.spawn_item(pos, vel, stack, BLOCK_DROP_DELAY, None);
    }

    fn mob_sound(&mut self, slot: Slot, action: MobSound, volume: f32) {
        let mob = self.entities.mob(slot);
        if mob.flags.silent()
            || !self
                .players
                .iter()
                .any(|p| distance_squared(mob.pos, p.position) < 256.0)
        {
            return;
        }
        let pos = mob.pos;
        let sound = mob
            .ty
            .hooks
            .sound
            .map_or_else(|| mob.ty.sounds.get(action), |select| select(mob, action));
        let volume = if matches!(mob.ty.hooks.attack, Some(AttackGoal::Hop(_))) {
            if sound.is_empty() {
                return;
            }
            0.4 * cubes::size(mob) as f32
        } else {
            volume
        };
        let pitch =
            (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + if mob.age < 0 { 1.5 } else { 1.0 };
        let source = if mob.ty.hostile.is_some() { 5 } else { 6 };
        self.entity_sound_from(sound, pos, volume, pitch, source);
    }

    pub(super) fn entity_sound(&mut self, name: &str, pos: [f64; 3], volume: f32, pitch: f32) {
        self.entity_sound_from(name, pos, volume, pitch, 6); // Neutral creatures.
    }

    pub(super) fn entity_sound_from(
        &mut self,
        name: &str,
        pos: [f64; 3],
        volume: f32,
        pitch: f32,
        source: i32,
    ) {
        let Some(sound) = SoundEventId::from_name(name) else {
            return;
        };
        self.broadcast_entity_sound(pos, 16.0, |seed| {
            encode(&Sound {
                sound,
                source,
                position: pos,
                volume,
                pitch,
                seed,
            })
        });
    }

    pub(super) fn broadcast_entity_sound(
        &mut self,
        pos: [f64; 3],
        range: f64,
        encode_sound: impl Fn(i64) -> Bytes,
    ) {
        let mut packet = None;
        for player in self
            .players
            .iter()
            .filter(|p| distance_squared(pos, p.position) < range * range)
        {
            let body = packet.get_or_insert_with(|| encode_sound(self.rng.next_u64() as i64));
            player.send_bytes(body.clone());
        }
    }

    pub(super) fn sync_mob(&mut self, slot: Slot, has_viewers: bool) {
        let mob = self.entities.mob_mut(slot);
        let (id, pos, velocity, yaw, pitch, head_yaw, ground) = (
            mob.id,
            mob.pos,
            mob.vel,
            mob.yaw,
            mob.pitch,
            mob.head_yaw,
            mob.on_ground,
        );
        let angles = [yaw, pitch, head_yaw].map(pack_angle);
        let mut updates = SmallVec::<[Bytes; 4]>::new();
        let dirty = mob.sync.dirty;
        if dirty && has_viewers {
            updates.push(metadata(mob, false));
        }
        mob.sync.dirty = false;
        mob.sync.clear_arrows_changed();
        mob.sync.clear_effects_changed();
        let sync = &mut mob.sync;
        // Tracking starts at tick zero, before the first movement tick is counted.
        if sync.urgent() || dirty || mob.ticks.saturating_sub(1).is_multiple_of(3) || !has_viewers {
            let moving = distance_squared(sync.base, pos) >= 7.629_394_5e-6;
            let turning = angles[..2] != sync.angles[..2];
            if has_viewers {
                let delta = std::array::from_fn(|i| {
                    i16::try_from(
                        (pos[i] * 4096.0).round() as i64 - (sync.base[i] * 4096.0).round() as i64,
                    )
                });
                let absolute =
                    ground != sync.on_ground() || moving && delta.iter().any(Result::is_err);
                let movement = if absolute {
                    Some(encode(&play::EntityPositionSync {
                        entity_id: id,
                        path: play::PositionPath::Linear(pos),
                        yaw,
                        pitch,
                        head_yaw,
                        on_ground: ground,
                    }))
                } else if moving {
                    match delta {
                        [Ok(dx), Ok(dy), Ok(dz)] if turning => {
                            Some(encode(&play::MoveEntityPosRot {
                                entity_id: id,
                                delta: play::PositionDelta::Linear([dx, dy, dz]),
                                yaw,
                                pitch,
                                on_ground: ground,
                            }))
                        }
                        [Ok(dx), Ok(dy), Ok(dz)] => Some(encode(&play::MoveEntityPos {
                            entity_id: id,
                            delta: play::PositionDelta::Linear([dx, dy, dz]),
                            on_ground: ground,
                        })),
                        _ => unreachable!("relative movement fits the wire"),
                    }
                } else if turning {
                    Some(encode(&play::MoveEntityRot {
                        entity_id: id,
                        yaw,
                        pitch,
                        on_ground: ground,
                    }))
                } else {
                    None
                };
                updates.extend(movement);
                if !absolute && sync.angles[2] != angles[2] {
                    updates.push(encode(&play::RotateHead {
                        entity_id: id,
                        head_yaw,
                    }));
                }
                if sync.urgent() || distance_squared(sync.velocity, velocity) > 1.0e-7 {
                    updates.push(encode(&play::SetEntityMotion {
                        entity_id: id,
                        velocity,
                    }));
                    sync.velocity = velocity;
                }
            } else {
                sync.velocity = velocity;
            }
            if moving || ground != sync.on_ground() || !has_viewers {
                sync.base = pos;
            }
            sync.angles = angles;
            sync.set_on_ground(ground);
            sync.clear_urgent();
        }
        for body in updates {
            self.broadcast_entity(id, body);
        }
        self.villager_birth_hearts(slot);
    }
}

impl Player {
    fn update_attack_item(&mut self, tick: u64) {
        let item = self.inventory.main_hand().item();
        if item != self.attack_item {
            self.last_attack = Some(tick);
            self.attack_item = item;
        }
    }
}

pub(super) fn pairing(mob: &Mob) -> SmallVec<[Bytes; 3]> {
    let add = encode(&play::AddEntity {
        entity_id: mob.id,
        uuid: mob.uuid,
        kind: i32::from(mob.type_id.0),
        position: mob.sync.base,
        yaw: mob.yaw,
        pitch: mob.pitch,
        head_yaw: mob.head_yaw,
        data: 0,
        velocity: mob.sync.velocity,
    });
    let mut packets = smallvec::smallvec![add, metadata(mob, true)];
    let slots = mob
        .equipped()
        .map(|(slot, _, stack)| (slot, stack))
        .collect::<SmallVec<[_; 8]>>();
    if !slots.is_empty() {
        packets.push(encode(&play::SetEquipment {
            entity_id: mob.id,
            slots: &slots,
        }));
    }
    if let Some(riding) = mob.data::<storm::Riding>() {
        packets.push(encode(&play::SetPassengers {
            vehicle: riding.0,
            passengers: &[mob.id],
        }));
    }
    packets
}

pub(super) fn custom_name(mob: &Mob) -> Option<Text> {
    Some(Text::from_nbt(
        mob.extra.as_ref()?.get("CustomName")?.clone(),
    ))
}

fn metadata(mob: &Mob, full: bool) -> Bytes {
    let name = if full { custom_name(mob) } else { None };
    let particles = mob.effects.particles();
    let mut values = Metadata::new();
    if full && mob.frozen_ticks > 0 {
        values.push((
            play::ENTITY_TICKS_FROZEN,
            EntityData::VarInt(i32::from(mob.frozen_ticks)),
        ));
    }
    let sync_effects = if full {
        !particles.is_empty()
    } else {
        mob.sync.effects_changed()
    };
    if sync_effects {
        values.push((
            play::LIVING_EFFECT_PARTICLES,
            EntityData::EffectParticles(&particles),
        ));
        values.push((
            play::LIVING_EFFECT_AMBIENCE,
            EntityData::Bool(mob.effects.ambient_particles()),
        ));
    }
    if full {
        let visible_name = mob
            .extra
            .as_ref()
            .is_some_and(|extra| extra.bool("CustomNameVisible") == Some(true));
        values.extend([
            (
                play::ENTITY_CUSTOM_NAME,
                EntityData::OptionalText(name.as_ref()),
            ),
            (
                play::ENTITY_CUSTOM_NAME_VISIBLE,
                EntityData::Bool(visible_name),
            ),
            (play::ENTITY_SILENT, EntityData::Bool(mob.flags.silent())),
            (play::ENTITY_NO_GRAVITY, EntityData::Bool(mob.no_gravity)),
        ]);
        if mob.ty.hostile.is_none() {
            values.push((play::MOB_AGE_LOCKED, EntityData::Bool(mob.age_locked)));
        }
        if let Some(write) = mob.ty.hooks.initial_metadata {
            write(mob, &mut values);
        }
    }
    if full || mob.ty.hostile.is_some() {
        let left = mob
            .extra
            .as_ref()
            .and_then(|extra| extra.bool("LeftHanded"))
            .unwrap_or(false);
        let flags =
            u8::from(mob.no_ai) | (u8::from(left) << 1) | (u8::from(mob.flags.aggressive()) << 2);
        values.push((play::MOB_FLAGS, EntityData::Byte(flags)));
    }
    values.extend([
        (
            play::ENTITY_SHARED_FLAGS,
            EntityData::Byte(u8::from(mob.fire > 0) | mob.effects.shared_flags()),
        ),
        (
            play::ENTITY_AIR_SUPPLY,
            EntityData::VarInt(i32::from(mob.air)),
        ),
        (play::LIVING_HEALTH, EntityData::Float(mob.health)),
    ]);
    if mob.ty.hostile.is_none() {
        values.push((play::MOB_BABY, EntityData::Bool(mob.age < 0)));
    }
    if mob
        .ty
        .hostile
        .as_ref()
        .is_some_and(|hostile| hostile.ranged.is_some())
    {
        values.push((
            play::LIVING_HAND_STATES,
            EntityData::Byte(ranged::hand_state(mob)),
        ));
    }
    if mob.sync.arrows_stuck != 0 || mob.sync.arrows_changed() {
        values.push((
            play::LIVING_ARROW_COUNT,
            EntityData::VarInt(i32::from(mob.sync.arrows_stuck)),
        ));
    }
    if let Some(write) = mob.ty.hooks.metadata {
        write(mob, &mut values);
    }
    encode(&play::SetEntityData {
        entity_id: mob.id,
        values: &values,
    })
}

fn find_target(mob: &Mob, players: &[Player]) -> Option<Target> {
    players
        .iter()
        .filter(|p| !p.vitals.is_dead() && p.game_mode != GameMode::Spectator)
        .filter_map(|p| {
            let distance = distance_squared(mob.pos, p.position);
            if distance > 100.0 {
                return None;
            }
            let tempted = mob.can_tempt()
                && [p.inventory.main_hand(), p.inventory.off_hand()]
                    .into_iter()
                    .any(|stack| !stack.is_empty() && mob.ty.tempts(stack.item()));
            (tempted || distance <= 36.0).then(|| {
                (
                    Target {
                        feet: p.position,
                        eyes: Some(p.actor().eye_position()[1]),
                        pursuit: tempted.then_some(Pursuit::Tempt),
                    },
                    distance,
                )
            })
        })
        .min_by(|(a, da), (b, db)| {
            b.pursuit
                .is_some()
                .cmp(&a.pursuit.is_some())
                .then_with(|| da.total_cmp(db))
        })
        .map(|(target, _)| target)
}

pub(super) fn distance_to_box(point: [f64; 3], bounds: Aabb) -> f64 {
    (0..3)
        .map(|i| (point[i] - point[i].clamp(bounds.min[i], bounds.max[i])).powi(2))
        .sum()
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

fn attack_charge(ticks: u64, speed: f32) -> f32 {
    let delay = (20.0 / f64::from(speed)) as f32;
    ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0)
}

fn scaled_damage(damage: f32, charge: f32, critical: bool) -> f32 {
    damage * (0.2 + charge * charge * 0.8) * if critical { 1.5 } else { 1.0 }
}

/// The stack patch replaces the item's built-in attribute modifiers.
fn melee_attribute(stack: &ItemStack, attribute: &str, base: f64, default: f64, max: f64) -> f32 {
    equipment_attribute(stack, attribute, &[0, 1, 3], base, default, max)
}

pub(super) fn armour(stack: &ItemStack, group: i32) -> [f32; 2] {
    use glowberry_data::EquipmentSlot;
    let expected = match group {
        4 => EquipmentSlot::Feet,
        5 => EquipmentSlot::Legs,
        6 => EquipmentSlot::Chest,
        7 => EquipmentSlot::Head,
        _ => unreachable!("armour group expected"),
    };
    let [points, toughness] = if stack.item().data().equipment_slot == Some(expected) {
        stack.item().armour()
    } else {
        [0.0; 2]
    };
    [
        equipment_attribute(
            stack,
            "minecraft:armor",
            &[0, group, 8],
            0.0,
            f64::from(points),
            30.0,
        ),
        equipment_attribute(
            stack,
            "minecraft:armor_toughness",
            &[0, group, 8],
            0.0,
            f64::from(toughness),
            20.0,
        ),
    ]
}

fn equipment_attribute(
    stack: &ItemStack,
    attribute: &str,
    groups: &[i32],
    base: f64,
    default: f64,
    max: f64,
) -> f32 {
    let Some(patch) = stack.patch() else {
        return default as f32;
    };
    let ty = ComponentType::from_name("minecraft:attribute_modifiers").unwrap();
    let Some(replacement) = patch.get(ty) else {
        return default as f32;
    };
    let Some(Component::Other(ComponentValue::List(modifiers))) = replacement else {
        return base as f32;
    };
    let Some(attribute) = SyncedRegistry::get("minecraft:attribute")
        .and_then(|r| r.id_of(attribute))
        .or_else(|| StaticRegistry::get("minecraft:attribute").and_then(|r| r.id_of(attribute)))
    else {
        return base as f32;
    };
    let (mut additive, mut relative, mut total) = (0.0, 0.0, 1.0);
    for modifier in modifiers.iter() {
        if let ComponentValue::Record(fields) = modifier
            && let [
                ComponentValue::VarInt(id),
                _,
                ComponentValue::Double(bits),
                ComponentValue::VarInt(operation),
                ComponentValue::VarInt(slot),
                _,
            ] = fields.as_ref()
            && *id == attribute as i32
            && groups.contains(slot)
        {
            let amount = f64::from_bits(*bits);
            match operation {
                0 => additive += amount,
                1 => relative += amount,
                2 => total *= 1.0 + amount,
                _ => {}
            }
        }
    }
    let value = (base + additive) * (1.0 + relative) * total;
    if value.is_nan() {
        base as f32
    } else {
        value.clamp(0.0, max) as f32
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::ItemId;

    use super::*;
    use crate::entity::mob::test_type;

    #[test]
    fn attack_delays_and_damage_follow_vanilla_weapons() {
        let hand = ItemId(0).melee();
        let iron = ItemId::from_name("minecraft:iron_sword").unwrap().melee();
        let axe = ItemId::from_name("minecraft:diamond_axe").unwrap().melee();
        assert_eq!((hand.damage, iron.damage, axe.damage), (1.0, 6.0, 9.0));
        assert_eq!(attack_charge(0, hand.speed as f32), 0.1);
        assert_eq!(attack_charge(5, hand.speed as f32), 1.0);
        assert!((attack_charge(12, iron.speed as f32) - 1.0).abs() < 1.0e-6);
        assert!(attack_charge(19, axe.speed as f32) < 1.0);
        assert_eq!(scaled_damage(6.0, 1.0, true), 9.0);
        assert!((scaled_damage(6.0, 0.5, false) - 2.4).abs() < 1.0e-6);
    }

    #[test]
    fn sheep_health_and_wool_use_vanilla_metadata_slots() {
        let mut sheep = Mob::new(test_type("sheep"), 0, [0.0; 3]);
        sheep.id = 300;
        sheep.health = 4.0;
        sheep.state[0] = 0x1e; // Red and sheared.
        assert_eq!(
            &metadata(&sheep, false)[..],
            &[
                102, 0xac, 2, 0, 0, 0, 1, 1, 0xac, 2, 9, 3, 0x40, 0x80, 0, 0, 16, 8, 0, 18, 0,
                0x1e, 0xff,
            ]
        );
    }

    #[test]
    fn zombie_uses_vanilla_aggressive_baby_and_freezing_metadata() {
        let mut zombie = Mob::new(test_type("zombie"), 0, [0.0; 3]);
        zombie.id = 1;
        zombie.set_age(-24_000);
        zombie.set_aggressive(true);
        assert_eq!(
            &metadata(&zombie, false)[..],
            &[
                102, 1, 15, 0, 4, 0, 0, 0, 1, 1, 0xac, 2, 9, 3, 0x41, 0xa0, 0, 0, 16, 8, 1, 19, 8,
                0, 0xff,
            ]
        );
        use crate::entity::mob::vanilla::zombie::{FREEZING_EXPOSURE, load_countdown};
        load_countdown(&mut zombie, FREEZING_EXPOSURE, 300);
        assert!(metadata(&zombie, false).ends_with(&[19, 8, 1, 0xff]));
    }

    #[test]
    fn villager_data_uses_vanilla_slots_and_serialiser() {
        let mut villager = Mob::new(test_type("villager"), 0, [0.0; 3]);
        villager.id = 2;
        let data = villager.villager_mut().unwrap();
        data.set_profession("minecraft:farmer");
        data.settle_kind("minecraft:taiga");
        data.level = 2;
        data.unhappy = 40;
        // Unhappy counter, then type, profession and level by registry id.
        assert!(metadata(&villager, false).ends_with(&[18, 1, 40, 19, 18, 6, 5, 2, 0xff]));
        assert!(
            metadata(&villager, true)
                .windows(3)
                .any(|w| w == [20, 8, 1])
        );
    }

    #[test]
    fn calf_metadata_toggles_the_vanilla_baby_flag() {
        let mut calf = Mob::new(test_type("cow"), 1, [0.0; 3]);
        for (age, baby) in [(-24_000, 1), (0, 0)] {
            calf.set_age(age);
            assert!(metadata(&calf, false).ends_with(&[16, 8, baby, 0xff]));
        }
    }
}
