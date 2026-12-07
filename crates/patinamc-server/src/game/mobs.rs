//! Entity ticking, mob interactions and client tracking on the game thread.

use bytes::Bytes;
use patinamc_data::{Aabb, SoundEventId, StaticRegistry, SyncedRegistry};
use patinamc_nbt::Compound;
use patinamc_protocol::{
    Text, encode,
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::{
        block::{Hand, Sound},
        play::{self, EntityData, GameMode, pack_angle},
    },
};
use smallvec::SmallVec;
use uuid::Uuid;

use super::{Game, Player, items::position_sync};
use crate::{
    entity::{
        ITEMS, ORBS, Slot,
        item::BLOCK_DROP_DELAY,
        mob::{Hazard, Mob, MobKind, Target},
        physics,
        saved::{self, StoredEntity},
    },
    loot,
    world::chunk::ChunkPos,
};

pub(crate) const SUMMONABLE: &[&str] = &[
    "minecraft:pig",
    "minecraft:cow",
    "minecraft:sheep",
    "minecraft:chicken",
    "minecraft:item",
    "minecraft:experience_orb",
];

pub(crate) enum SummonError {
    InvalidData,
    DuplicateUuid,
}

impl Game {
    pub(crate) fn summon(
        &mut self,
        kind: &str,
        pos: [f64; 3],
        nbt: Compound,
    ) -> Result<Text, SummonError> {
        let default_egg_timer = !nbt.contains("EggLayTime");
        let entry = saved::summoned(kind, pos, Uuid::new_v4().as_u128(), nbt)
            .ok_or(SummonError::InvalidData)?;
        let uuid = match &entry {
            StoredEntity::Mob(mob) => mob.uuid,
            StoredEntity::Item(item) => item.uuid,
            StoredEntity::Orb(orb) => orb.uuid,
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
        let default_name = |key| Text::translate(key, []);
        Ok(match entry {
            StoredEntity::Mob(mut mob) => {
                mob.id = id;
                if mob.kind == MobKind::Chicken && default_egg_timer {
                    mob.egg_timer = 6000 + self.rng.below(6000) as i32;
                }
                let name = custom_name(&mob)
                    .unwrap_or_else(|| default_name(mob.kind.definition().translation));
                // All future spawn paths can install the same typed mob.
                self.entities.add_mob(mob);
                name
            }
            StoredEntity::Item(mut item) => {
                if item.stack.is_empty() {
                    return Err(SummonError::InvalidData);
                }
                item.id = id;
                let name = super::commands::item_display_name(&item.stack);
                self.entities.add_item(item);
                name
            }
            StoredEntity::Orb(mut orb) => {
                orb.id = id;
                self.entities.add_orb(orb);
                default_name("entity.minecraft.experience_orb")
            }
            StoredEntity::Raw(_) => unreachable!("raw entity rejected above"),
        })
    }

    pub(super) fn tick_entities(&mut self) {
        for player in &mut self.players {
            player.update_attack_item(self.ticks);
        }
        // Drops appended during this pass get their first tick next time.
        for index in 0..self.entities.len() {
            let slot = self.entities.at(index);
            match slot.pool() {
                ITEMS => self.entities.tick_item(slot, &self.world, &mut self.rng),
                ORBS => self.tick_orb(slot),
                _ => self.tick_mob(slot),
            }
        }
    }

    fn tick_mob(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let before = mob.pos;
        if !self
            .world
            .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            return;
        }
        let target = (!mob.no_ai && mob.health > 0.0)
            .then(|| find_target(mob, &self.players))
            .flatten();
        let result = self
            .entities
            .mob_mut(slot)
            .tick(&self.world, target, &mut self.rng);
        self.entities.refile(slot, before);
        if let Some((kind, amount)) = result.damage {
            let source = match kind {
                Hazard::Fall => "minecraft:fall",
                Hazard::Drown => "minecraft:drown",
                Hazard::Fire => "minecraft:on_fire",
                Hazard::Void => "minecraft:out_of_world",
            };
            self.damage_mob(slot, amount, source, None, 0, matches!(kind, Hazard::Void));
        }
        if result.egg && self.entities.mob(slot).health > 0.0 {
            let mob = self.entities.mob(slot);
            let item = match mob.kind.variant_name(mob.variant, false) {
                Some("minecraft:cold") => "blue_egg",
                Some("minecraft:warm") => "brown_egg",
                _ => "egg",
            };
            let (pos, silent) = (mob.pos, mob.silent);
            self.mob_drop(pos, loot::farm_stack(item, 1));
            if !silent {
                self.entity_sound("minecraft:entity.chicken.egg", pos, 1.0, 1.0);
            }
        }
        if result.ambient {
            self.mob_sound(slot, "ambient", 1.0);
        }
        if result.step {
            self.mob_sound(slot, "step", 0.15);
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
        if matches!(slot.pool(), ITEMS | ORBS) {
            return None;
        }
        let mob = self.entities.mob(slot);
        (mob.health > 0.0
            && distance_to_box(player.actor().eye_position(), mob.bbox()) < range * range)
            .then_some(slot)
    }

    pub(super) fn attack_mob(&mut self, index: usize, id: i32) {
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
        let damage = melee_attribute(weapon, "minecraft:attack_damage", 1.0, base.damage, 2048.0);
        let speed = melee_attribute(weapon, "minecraft:attack_speed", 4.0, base.speed, 1024.0);
        let elapsed = player
            .last_attack
            .map_or(u64::MAX, |last| self.ticks.saturating_sub(last));
        let charge = attack_charge(elapsed, speed);
        let full = charge > 0.9;
        let critical = full
            && !player.on_ground
            && !player.flying
            && !player.sprinting
            && player.vitals.fall_distance > 0.0
            && !physics::in_water(&self.world, player.position);
        let sharpness = loot::enchantment_level(weapon, "minecraft:sharpness");
        let enchanted = if sharpness == 0 {
            0.0
        } else {
            (0.5 + f32::from(sharpness) * 0.5) * charge
        };
        let damage = scaled_damage(damage, charge, critical) + enchanted;
        let looting = loot::enchantment_level(weapon, "minecraft:looting");
        let flame = loot::enchantment_level(weapon, "minecraft:fire_aspect");
        let knockback = f64::from(loot::enchantment_level(weapon, "minecraft:knockback")) * 0.5
            + if full && player.sprinting { 0.5 } else { 0.0 };
        let (attacker, pos, yaw) = (player.entity_id, player.position, player.yaw);
        player.last_attack = Some(self.ticks);
        if damage <= 0.0 {
            return;
        }

        let previous_fire = self.entities.mob(slot).fire;
        if flame != 0 {
            self.entities.mob_mut(slot).fire = previous_fire.max(i16::from(flame) * 80);
        }
        if self.damage_mob(
            slot,
            damage,
            "minecraft:player_attack",
            Some((attacker, pos)),
            looting,
            false,
        ) {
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
            self.entities.mob_mut(slot).fire = previous_fire;
            self.entity_sound_from("minecraft:entity.player.attack.nodamage", pos, 1.0, 1.0, 7);
        }
    }

    fn damage_mob(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &str,
        attacker: Option<(i32, [f64; 3])>,
        looting: u8,
        bypass: bool,
    ) -> bool {
        let mob = self.entities.mob_mut(slot);
        let Some(hurt) = mob.hurt(amount, bypass) else {
            return false;
        };
        let (id, pos) = (mob.id, mob.pos);
        if let Some((_, at)) = attacker {
            mob.player_damage_ticks = 100;
            let mut away = [pos[0] - at[0], pos[2] - at[2]];
            if away[0].hypot(away[1]) < 0.001 {
                away = [
                    self.rng.between_f64(-1.0, 1.0),
                    self.rng.between_f64(-1.0, 1.0),
                ];
            }
            mob.flee(away);
            if hurt.animate {
                mob.knockback(away, f64::from(0.4_f32), &mut self.rng);
            }
        } else {
            mob.flee([
                self.rng.between_f64(-1.0, 1.0),
                self.rng.between_f64(-1.0, 1.0),
            ]);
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
                    source_cause_id: attacker.map(|(id, _)| id),
                    source_direct_id: attacker.map(|(id, _)| id),
                    source_position: None,
                }),
            );
            self.mob_sound(slot, if hurt.killed { "death" } else { "hurt" }, 1.0);
        }
        if hurt.killed {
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
                let gives_experience = mob.player_damage_ticks > 0 && mob.age >= 0;
                let drops = loot::farm_drops(mob, looting, &mut self.rng);
                for stack in drops {
                    self.mob_drop(pos, stack);
                }
                if gives_experience {
                    let points = 1 + self.rng.below(3) as i32;
                    self.spawn_experience(pos, points);
                }
            }
        }
        true
    }

    pub(super) fn interact_mob(&mut self, index: usize, id: i32, hand: Hand) {
        let Some(slot) = self.reachable_mob(index, id, 6.0) else {
            return;
        };
        let player = &self.players[index];
        let tool = match hand {
            Hand::Main => player.inventory.main_hand(),
            Hand::Off => player.inventory.off_hand(),
        };
        let mob = self.entities.mob_mut(slot);
        if tool.item().name() != "minecraft:shears"
            || mob.kind != MobKind::Sheep
            || mob.age < 0
            || mob.wool & 16 != 0
        {
            return;
        }
        let (pos, wool, silent) = (mob.pos, mob.wool, mob.silent);
        mob.wool |= 16;
        mob.sync.dirty = true;
        let count = 1 + self.rng.below(3) as i32;
        for _ in 0..count {
            self.mob_drop(pos, loot::sheep_wool(wool, 1));
        }
        if !silent {
            self.entity_sound("minecraft:entity.sheep.shear", pos, 1.0, 1.0);
        }
        self.damage_held_item(index, hand == Hand::Off, 1);
    }

    fn mob_drop(&mut self, pos: [f64; 3], stack: ItemStack) {
        let vel = [
            self.rng.between_f64(-0.1, 0.1),
            0.2,
            self.rng.between_f64(-0.1, 0.1),
        ];
        self.spawn_item(pos, vel, stack, BLOCK_DROP_DELAY, None);
    }

    fn mob_sound(&mut self, slot: Slot, action: &str, volume: f32) {
        let mob = self.entities.mob(slot);
        if mob.silent
            || !self
                .players
                .iter()
                .any(|p| distance_squared(mob.pos, p.position) < 256.0)
        {
            return;
        }
        let pos = mob.pos;
        let voice = mob.kind.variant_name(mob.voice, true);
        let animal = match (mob.kind, mob.age < 0, voice, action) {
            (MobKind::Pig, true, _, _) => "baby_pig",
            (MobKind::Chicken, true, _, _) => "baby_chicken",
            (MobKind::Pig, false, Some("minecraft:big"), "ambient" | "hurt" | "death") => "pig_big",
            (MobKind::Pig, false, Some("minecraft:mini"), "ambient" | "hurt" | "death") => {
                "pig_mini"
            }
            (MobKind::Cow, _, Some("minecraft:moody"), _) => "cow_moody",
            (MobKind::Chicken, false, Some("minecraft:picky"), "ambient" | "hurt" | "death") => {
                "chicken_picky"
            }
            (MobKind::Pig, _, _, _) => "pig",
            (MobKind::Cow, _, _, _) => "cow",
            (MobKind::Sheep, _, _, _) => "sheep",
            (MobKind::Chicken, _, _, _) => "chicken",
        };
        let pitch =
            (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + if mob.age < 0 { 1.5 } else { 1.0 };
        self.entity_sound(
            &format!("minecraft:entity.{animal}.{action}"),
            pos,
            volume,
            pitch,
        );
    }

    fn entity_sound(&mut self, name: &str, pos: [f64; 3], volume: f32, pitch: f32) {
        self.entity_sound_from(name, pos, volume, pitch, 6); // Neutral creatures.
    }

    fn entity_sound_from(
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
        let mut packet = None;
        for player in self
            .players
            .iter()
            .filter(|p| distance_squared(pos, p.position) < 256.0)
        {
            let body = packet.get_or_insert_with(|| {
                encode(&Sound {
                    sound,
                    source,
                    position: pos,
                    volume,
                    pitch,
                    seed: self.rng.next_u64() as i64,
                })
            });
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
        if mob.sync.dirty && has_viewers {
            updates.push(metadata(mob, false));
        }
        mob.sync.dirty = false;
        let sync = &mut mob.sync;
        if sync.urgent || mob.ticks.is_multiple_of(3) || !has_viewers {
            let moving = distance_squared(sync.base, pos) >= 7.629_394_5e-6;
            let turning = angles[..2] != sync.angles[..2];
            if has_viewers {
                let delta = std::array::from_fn(|i| {
                    i16::try_from(
                        (pos[i] * 4096.0).round() as i64 - (sync.base[i] * 4096.0).round() as i64,
                    )
                });
                let movement = if ground != sync.on_ground {
                    Some(position_sync(id, pos, [yaw, pitch], ground))
                } else if moving {
                    match delta {
                        [Ok(dx), Ok(dy), Ok(dz)] if turning => {
                            Some(encode(&play::MoveEntityPosRot {
                                entity_id: id,
                                delta: [dx, dy, dz],
                                yaw,
                                pitch,
                                on_ground: ground,
                            }))
                        }
                        [Ok(dx), Ok(dy), Ok(dz)] => Some(encode(&play::MoveEntityPos {
                            entity_id: id,
                            delta: [dx, dy, dz],
                            on_ground: ground,
                        })),
                        _ => Some(position_sync(id, pos, [yaw, pitch], ground)),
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
                if sync.angles[2] != angles[2] {
                    updates.push(encode(&play::RotateHead {
                        entity_id: id,
                        head_yaw,
                    }));
                }
                if sync.urgent || distance_squared(sync.velocity, velocity) > 1.0e-7 {
                    updates.push(encode(&play::SetEntityMotion {
                        entity_id: id,
                        velocity,
                    }));
                    sync.velocity = velocity;
                }
            } else {
                sync.velocity = velocity;
            }
            if moving || ground != sync.on_ground || !has_viewers {
                sync.base = pos;
            }
            sync.angles = angles;
            sync.on_ground = ground;
            sync.urgent = false;
        }
        for body in updates {
            self.broadcast_entity(id, body);
        }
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

pub(super) fn pairing(mob: &Mob) -> [Bytes; 2] {
    let kind = StaticRegistry::get("minecraft:entity_type")
        .and_then(|r| r.id_of(mob.kind.definition().name))
        .expect("vanilla entity type");
    let add = encode(&play::AddEntity {
        entity_id: mob.id,
        uuid: Uuid::from_u128(mob.uuid),
        kind: kind as i32,
        position: mob.sync.base,
        yaw: mob.yaw,
        pitch: mob.pitch,
        head_yaw: mob.head_yaw,
        data: 0,
        velocity: mob.sync.velocity,
    });
    [add, metadata(mob, true)]
}

fn custom_name(mob: &Mob) -> Option<Text> {
    Some(Text::from_nbt(
        mob.extra.as_ref()?.get("CustomName")?.clone(),
    ))
}

fn metadata(mob: &Mob, full: bool) -> Bytes {
    let name = if full { custom_name(mob) } else { None };
    let mut values = SmallVec::<[(u8, EntityData<'_>); 16]>::new();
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
            (play::ENTITY_SILENT, EntityData::Bool(mob.silent)),
            (play::ENTITY_NO_GRAVITY, EntityData::Bool(mob.no_gravity)),
            (play::MOB_FLAGS, EntityData::Byte(u8::from(mob.no_ai))),
            (play::MOB_AGE_LOCKED, EntityData::Bool(mob.age_locked)),
        ]);
        match mob.kind {
            MobKind::Pig => values.extend([
                (19, EntityData::PigVariant(mob.variant)),
                (20, EntityData::PigSound(mob.voice)),
            ]),
            MobKind::Cow => values.extend([
                (18, EntityData::CowVariant(mob.variant)),
                (19, EntityData::CowSound(mob.voice)),
            ]),
            MobKind::Chicken => values.extend([
                (18, EntityData::ChickenVariant(mob.variant)),
                (19, EntityData::ChickenSound(mob.voice)),
            ]),
            MobKind::Sheep => {}
        }
    }
    values.extend([
        (
            play::ENTITY_SHARED_FLAGS,
            EntityData::Byte(u8::from(mob.fire > 0)),
        ),
        (
            play::ENTITY_AIR_SUPPLY,
            EntityData::VarInt(i32::from(mob.air)),
        ),
        (play::LIVING_HEALTH, EntityData::Float(mob.health)),
        (play::MOB_BABY, EntityData::Bool(mob.age < 0)),
    ]);
    if mob.kind == MobKind::Sheep {
        values.push((play::SHEEP_WOOL, EntityData::Byte(mob.wool)));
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
            let tempted = [p.inventory.main_hand(), p.inventory.off_hand()]
                .into_iter()
                .any(|stack| !stack.is_empty() && mob.kind.tempts(stack.item()));
            (tempted || distance <= 36.0).then(|| {
                (
                    Target {
                        feet: p.position,
                        eyes: p.actor().eye_position()[1],
                        tempted,
                    },
                    distance,
                )
            })
        })
        .min_by(|(a, da), (b, db)| b.tempted.cmp(&a.tempted).then_with(|| da.total_cmp(db)))
        .map(|(target, _)| target)
}

fn distance_to_box(point: [f64; 3], bounds: Aabb) -> f64 {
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
            && matches!(slot, 0 | 1 | 3)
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
    use patinamc_data::ItemId;

    use super::*;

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
        let mut sheep = Mob::new(MobKind::Sheep, 0, [0.0; 3]);
        sheep.id = 300;
        sheep.health = 4.0;
        sheep.wool = 0x1e; // Red and sheared.
        assert_eq!(
            &metadata(&sheep, false)[..],
            &[
                101, 0xac, 2, 0, 0, 0, 1, 1, 0xac, 2, 9, 3, 0x40, 0x80, 0, 0, 16, 8, 0, 18, 0,
                0x1e, 0xff,
            ]
        );
    }
}
