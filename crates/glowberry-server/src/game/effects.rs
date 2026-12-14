//! Applies status effects to living entities on the game thread.

use glowberry_data::{Aabb, EntityTypeId, StaticRegistry, block, tags};
use glowberry_protocol::packets::play::{self, AttributeModifier, EntityData};
use glowberry_protocol::{encode, packets::block::BlockPos};
use smallvec::SmallVec;

use super::{Game, Player};
use crate::{
    effects::{Action, Change, Effect, EffectId, Effects, FULLY_FROZEN, freezing_slowdown},
    entity::{Slot, physics},
    vitals::DamageKind,
    world::World,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::game) enum Living {
    Player(usize),
    Mob(Slot),
}

impl Living {
    pub(super) fn id(self, game: &Game) -> i32 {
        match self {
            Self::Player(index) => game.players[index].entity_id,
            Self::Mob(slot) => game.entities.mob(slot).id,
        }
    }

    fn effects(self, game: &mut Game) -> &mut Effects {
        match self {
            Self::Player(index) => &mut game.players[index].effects,
            Self::Mob(slot) => &mut game.entities.mob_mut(slot).effects,
        }
    }

    pub(super) fn health(self, game: &Game) -> f32 {
        match self {
            Self::Player(index) => game.players[index].vitals.health,
            Self::Mob(slot) => game.entities.mob(slot).health,
        }
    }

    pub(super) fn entity_type(self, game: &Game) -> EntityTypeId {
        match self {
            Self::Player(_) => EntityTypeId::from_name("minecraft:player").unwrap(),
            Self::Mob(slot) => game.entities.mob(slot).type_id,
        }
    }

    fn freezes(self, game: &Game) -> bool {
        match self {
            Self::Player(index) => {
                let player = &game.players[index];
                player.projectile_fire <= 0
                    && player.game_mode != play::GameMode::Spectator
                    && (5..=8).all(|slot| {
                        !tags::item::FREEZE_IMMUNE_WEARABLES
                            .contains(player.inventory.slot(slot).item().0)
                    })
            }
            Self::Mob(slot) => {
                let mob = game.entities.mob(slot);
                mob.fire <= 0
                    && !tags::entity_type::IMMUNE_TO_FREEZING.contains(mob.type_id.0)
                    && !mob.freeze_immune_wearables()
            }
        }
    }
}

pub(super) fn in_powder_snow(world: &World, bounds: Aabb) -> bool {
    let min = bounds.min.map(|a| (a + 0.000_001).floor() as i32);
    let max = bounds.max.map(|a| (a - 0.000_001).floor() as i32);
    (min[1]..=max[1]).any(|y| {
        (min[2]..=max[2]).any(|z| {
            (min[0]..=max[0]).any(|x| world.block(BlockPos::new(x, y, z)) == block::POWDER_SNOW)
        })
    })
}

impl crate::entity::mob::Mob {
    pub(super) fn freeze_immune_wearables(&self) -> bool {
        self.extra
            .as_ref()
            .is_some_and(|nbt| nbt.contains("equipment"))
            && ["feet", "legs", "chest", "head", "body"]
                .into_iter()
                .any(|slot| {
                    tags::item::FREEZE_IMMUNE_WEARABLES.contains(self.equipment(slot).item().0)
                })
    }
}

impl Player {
    pub(super) fn send_effects_on_join(&self) {
        if self.frozen_ticks > 0 || self.effects.iter().next().is_some() {
            self.send_effect_attributes();
            for effect in self.effects.iter() {
                self.send(&effect.packet(self.entity_id, false));
            }
        }
    }

    fn send_effect_attributes(&self) {
        let registry = StaticRegistry::get("minecraft:attribute").expect("vanilla attributes");
        let mut movement: SmallVec<[AttributeModifier; 2]> = SmallVec::new();
        for (effect, id, scale) in [
            ("minecraft:speed", "minecraft:effect.speed", 0.2_f32),
            ("minecraft:slowness", "minecraft:effect.slowness", -0.15_f32),
        ] {
            let level = self.effects.level(effect);
            if level > 0 {
                movement.push(AttributeModifier {
                    id,
                    amount: f64::from(scale) * f64::from(level),
                    operation: 2,
                });
            }
        }
        if self.frozen_ticks > 0 {
            movement.push(AttributeModifier {
                id: "minecraft:powder_snow",
                amount: freezing_slowdown(self.frozen_ticks),
                operation: 0,
            });
        }
        if self.sprinting {
            movement.push(AttributeModifier {
                id: "minecraft:sprinting",
                amount: 0.3,
                operation: 2,
            });
        }
        let movement_id = registry
            .id_of("minecraft:movement_speed")
            .expect("movement speed") as i32;
        self.send(&play::UpdateAttributes {
            entity_id: self.entity_id,
            attributes: &[(movement_id, f64::from(self.walk_speed), &movement)],
        });
    }
}

impl Game {
    pub(in crate::game) fn add_effect(&mut self, target: Living, effect: Effect) -> bool {
        self.add_effect_from(target, effect, None)
    }

    pub(in crate::game) fn add_effect_from(
        &mut self,
        target: Living,
        effect: Effect,
        source_id: Option<i32>,
    ) -> bool {
        if target.health(self) <= 0.0 {
            return false;
        }
        let immunity = match effect.id.name() {
            "minecraft:infested" => Some(tags::entity_type::IMMUNE_TO_INFESTED),
            "minecraft:oozing" => Some(tags::entity_type::IMMUNE_TO_OOZING),
            "minecraft:freezing" => Some(tags::entity_type::IMMUNE_TO_FREEZING),
            "minecraft:poison" => Some(tags::entity_type::IMMUNE_TO_POISON),
            "minecraft:regeneration" => Some(tags::entity_type::IMMUNE_TO_REGENERATION),
            "minecraft:wither" => Some(tags::entity_type::IMMUNE_TO_WITHER),
            "minecraft:weakness" => Some(tags::entity_type::IMMUNE_TO_WEAKNESS),
            _ => None,
        };
        if immunity.is_some_and(|tag| tag.contains(target.entity_type(self).0)) {
            return false;
        }
        let entity_id = target.id(self);
        let Some(packet) = target.effects(self).add(entity_id, effect) else {
            return false;
        };
        self.status_packet(target, Change::Updated(packet));
        self.effect_metadata_changed(target, source_id);
        true
    }

    pub(in crate::game) fn clear_effects(
        &mut self,
        target: Living,
        effect: Option<EffectId>,
    ) -> bool {
        let removed = target.effects(self).clear(effect);
        for &id in &removed {
            self.status_packet(target, Change::Removed(id));
        }
        if !removed.is_empty() {
            self.effect_metadata_changed(target, None);
        }
        !removed.is_empty()
    }

    fn status_packet(&self, target: Living, change: Change) {
        // Vanilla sends effect packets to the affected player's own connection.
        // Other clients see the synced particle list and shared flags.
        if let Living::Player(index) = target {
            let player = &self.players[index];
            match change {
                Change::Updated(packet) => player.send(&packet),
                Change::Removed(id) => player.send(&play::RemoveMobEffect {
                    entity_id: player.entity_id,
                    effect_id: i32::from(id.0),
                }),
            }
        }
    }

    fn effect_metadata_changed(&mut self, target: Living, source_id: Option<i32>) {
        match target {
            Living::Player(index) => {
                self.players[index].send_effect_attributes();
                self.sync_player_effect_data(index);
                self.trigger(
                    index,
                    "minecraft:effects_changed",
                    super::advancements::Event {
                        source_id,
                        ..Default::default()
                    },
                );
            }
            Living::Mob(slot) => self.entities.mob_mut(slot).sync.mark_effects_changed(),
        }
    }

    pub(super) fn sync_player_effect_data(&self, index: usize) {
        let player = &self.players[index];
        let particles = player.effects.particles();
        self.broadcast(&play::SetEntityData {
            entity_id: player.entity_id,
            values: &[
                (
                    play::ENTITY_SHARED_FLAGS,
                    EntityData::Byte(player.shared_flags()),
                ),
                (
                    play::PLAYER_ABSORPTION,
                    EntityData::Float(player.effects.absorption()),
                ),
                (
                    play::LIVING_EFFECT_PARTICLES,
                    EntityData::EffectParticles(&particles),
                ),
                (
                    play::LIVING_EFFECT_AMBIENCE,
                    EntityData::Bool(player.effects.ambient_particles()),
                ),
            ],
        });
    }

    fn tick_effects(&mut self, target: Living, age: u64, undead: bool) {
        if target.health(self) <= 0.0 {
            return;
        }
        let actions: SmallVec<[Action; 4]> = target
            .effects(self)
            .iter()
            .filter(|effect| effect.duration == -1 || effect.duration > 0)
            .filter_map(|effect| effect.action(age, undead))
            .collect();
        for action in actions {
            self.apply_action(target, action, Default::default());
        }
        let entity_id = target.id(self);
        let changes = target.effects(self).tick(entity_id);
        if !changes.is_empty() {
            for change in changes {
                self.status_packet(target, change);
            }
            self.effect_metadata_changed(target, None);
        }
    }

    pub(super) fn apply_potion(
        &mut self,
        target: Living,
        effect: Effect,
        strength: f64,
        source: super::projectiles::HitSource,
    ) {
        if !effect.instant() {
            self.add_effect_from(target, effect, source.cause.map(|(id, _)| id));
            return;
        }
        let undead =
            tags::entity_type::INVERTED_HEALING_AND_HARM.contains(target.entity_type(self).0);
        let Some(action) = effect.action(0, undead) else {
            return;
        };
        let scaled = match action {
            Action::Heal(amount) => Action::Heal((f64::from(amount) * strength).round() as f32),
            Action::Hurt(kind, amount) => {
                Action::Hurt(kind, (f64::from(amount) * strength).round() as f32)
            }
            other => other,
        };
        self.apply_action(target, scaled, source);
    }

    pub(super) fn magic_damage(
        &mut self,
        target: Living,
        amount: f32,
        source: super::projectiles::HitSource,
    ) {
        let kind = DamageKind::IndirectMagic;
        match target {
            Living::Player(i) => {
                self.hurt_with_source(i, kind, amount, source);
            }
            Living::Mob(s) => {
                self.damage_mob_from(s, amount, kind.registry_name(), source, 0, false);
            }
        }
    }

    fn apply_action(
        &mut self,
        target: Living,
        action: Action,
        source: super::projectiles::HitSource,
    ) {
        match (target, action) {
            (Living::Player(index), Action::Heal(amount)) => {
                self.players[index].vitals.heal(amount)
            }
            (Living::Mob(slot), Action::Heal(amount)) => {
                let mob = self.entities.mob_mut(slot);
                if mob.health > 0.0 {
                    let cap =
                        mob.attribute("minecraft:max_health", f64::from(mob.ty.max_health)) as f32;
                    mob.health = (mob.health + amount).min(cap);
                    mob.sync.dirty = true;
                }
            }
            (Living::Player(index), Action::Exhaust(amount)) => {
                self.players[index].add_exhaustion(amount)
            }
            (Living::Player(index), Action::Saturate(amount)) => {
                let vitals = &mut self.players[index].vitals;
                vitals.eat(amount, 2.0 * amount as f32);
            }
            (_, Action::Hurt(kind, amount)) => {
                if source.direct.is_some() {
                    self.magic_damage(target, amount, source);
                } else {
                    self.effect_damage(target, kind, amount);
                }
            }
            (_, Action::Poison) if target.health(self) > 1.0 => {
                self.effect_damage(target, DamageKind::Magic, 1.0)
            }
            (_, Action::Freeze) if target.freezes(self) => {
                let ticks = self.frozen_ticks(target);
                self.set_frozen_ticks(target, ticks.saturating_add(1).min(FULLY_FROZEN));
            }
            _ => {}
        }
    }

    pub(super) fn effect_damage(&mut self, target: Living, kind: DamageKind, amount: f32) {
        match target {
            Living::Player(index) => self.hurt(index, kind, amount),
            Living::Mob(slot) => {
                self.damage_mob(slot, amount, kind.registry_name(), None, 0, false);
            }
        }
    }

    pub(super) fn tick_mob_effects(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.effects.iter().next().is_some() {
            let undead = tags::entity_type::INVERTED_HEALING_AND_HARM.contains(mob.type_id.0);
            self.tick_effects(Living::Mob(slot), u64::from(mob.ticks), undead);
        }
    }

    pub(super) fn tick_player_effects(&mut self, index: usize) {
        let target = Living::Player(index);
        if self.players[index].effects.iter().next().is_some() {
            self.tick_effects(target, self.ticks, false);
        }
        let powder = in_powder_snow(&self.world, self.players[index].hitbox());
        self.tick_freezing(target, powder, self.ticks);
        let player = &mut self.players[index];
        if player.vitals.is_dead() || player.game_mode.is_invulnerable() {
            return;
        }
        let eye = player.actor().eye_position();
        let submerged = physics::in_water(&self.world, eye)
            && crate::block::bubble::drag(self.world.block(crate::entity::mob::block_at(eye)))
                .is_none();
        let old_air = player.air;
        let mut drown = false;
        if submerged && !player.effects.breathes_underwater() {
            let oxygen = crate::enchantments::attribute_value(
                player.inventory.slot(5),
                crate::enchantments::HEAD,
                "minecraft:oxygen_bonus",
                0.0,
            );
            if oxygen > 0.0 && f64::from(self.rng.next_f32()) < oxygen / (oxygen + 1.0) {
                return;
            }
            player.air -= 1;
            if player.air <= -20 {
                player.air = 0;
                drown = true;
            }
        } else {
            player.air = (player.air + 4).min(300);
        }
        if player.air != old_air {
            player.send(&play::SetEntityData {
                entity_id: player.entity_id,
                values: &[(
                    play::ENTITY_AIR_SUPPLY,
                    EntityData::VarInt(i32::from(player.air)),
                )],
            });
        }
        if drown {
            self.hurt(index, DamageKind::Drown, 2.0);
        }
    }

    fn frozen_ticks(&self, target: Living) -> u8 {
        match target {
            Living::Player(index) => self.players[index].frozen_ticks,
            Living::Mob(slot) => self.entities.mob(slot).frozen_ticks,
        }
    }

    fn set_frozen_ticks(&mut self, target: Living, ticks: u8) {
        if self.frozen_ticks(target) == ticks {
            return;
        }
        let id = target.id(self);
        let packet = play::SetEntityData {
            entity_id: id,
            values: &[(
                play::ENTITY_TICKS_FROZEN,
                EntityData::VarInt(i32::from(ticks)),
            )],
        };
        match target {
            Living::Player(index) => {
                let player = &mut self.players[index];
                player.frozen_ticks = ticks;
                self.broadcast_in(self.dimension(), &packet);
                self.players[index].send_effect_attributes();
            }
            Living::Mob(slot) => {
                self.entities.mob_mut(slot).frozen_ticks = ticks;
                self.broadcast_entity(id, encode(&packet));
            }
        }
    }

    pub(super) fn tick_mob_freezing(&mut self, slot: Slot, powder: bool) {
        let mob = self.entities.mob(slot);
        self.tick_freezing(Living::Mob(slot), powder, u64::from(mob.ticks));
    }

    fn tick_freezing(&mut self, target: Living, powder: bool, age: u64) {
        if target.health(self) <= 0.0 {
            return;
        }
        let ticks = self.frozen_ticks(target);
        let effect = target.effects(self).level("minecraft:freezing") > 0;
        if !powder && ticks == 0 {
            return;
        }
        let susceptible = target.freezes(self);
        let next = if !susceptible || !powder && !effect {
            ticks.saturating_sub(2)
        } else if powder {
            ticks.saturating_add(1).min(FULLY_FROZEN)
        } else {
            ticks
        };
        self.set_frozen_ticks(target, next);
        if susceptible && next == FULLY_FROZEN && age.is_multiple_of(40) {
            self.effect_damage(target, DamageKind::Freeze, if effect { 1.5 } else { 1.0 });
        }
    }
}
