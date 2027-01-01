//! Applies status effects to living entities on the game thread.

use glowberry_data::{Aabb, EntityTypeId, StaticRegistry, block, tags};
use glowberry_protocol::packets::play::{self, AttributeModifier, EntityData, SoundSource};
use glowberry_protocol::{encode, packets::block::BlockPos};
use smallvec::SmallVec;

use super::{Game, Player};
use crate::{
    effects::{Action, Change, Effect, EffectId, Effects, FULLY_FROZEN, freezing_slowdown},
    entity::{Slot, attributes, physics},
    vitals::DamageKind,
    world::World,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Living {
    Player(usize),
    Mob(Slot),
    Stand(Slot),
}

impl Living {
    pub(super) fn id(self, game: &Game) -> i32 {
        match self {
            Self::Player(index) => game.players[index].entity_id,
            Self::Mob(slot) => game.entities.mob(slot).id,
            Self::Stand(slot) => game.entities.stand(slot).id,
        }
    }

    pub(super) fn effects(self, game: &mut Game) -> &mut Effects {
        match self {
            Self::Player(index) => &mut game.players[index].effects,
            Self::Mob(slot) => &mut game.entities.mob_mut(slot).effects,
            Self::Stand(slot) => {
                let stand = game.entities.stand_mut(slot);
                stand.wake();
                &mut stand.effects
            }
        }
    }

    pub(super) fn health(self, game: &Game) -> f32 {
        match self {
            Self::Player(index) => game.players[index].vitals.health,
            Self::Mob(slot) => game.entities.mob(slot).health,
            Self::Stand(slot) if game.entities.removed(slot) => 0.0,
            Self::Stand(slot) => game.entities.stand(slot).health,
        }
    }

    pub(super) fn entity_type(self, game: &Game) -> EntityTypeId {
        match self {
            Self::Player(_) => EntityTypeId::from_name("minecraft:player").unwrap(),
            Self::Mob(slot) => game.entities.mob(slot).type_id,
            Self::Stand(_) => EntityTypeId::from_name(crate::entity::stand::NAME).unwrap(),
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
            Self::Stand(slot) => {
                let stand = game.entities.stand(slot);
                stand.fire <= 0
                    && !stand.gear().any(|(slot, stack)| {
                        slot >= crate::entity::stand::FEET
                            && tags::item::FREEZE_IMMUNE_WEARABLES.contains(stack.item().0)
                    })
            }
        }
    }
}

pub(super) fn in_powder_snow(world: &World, bounds: Aabb) -> bool {
    physics::touches_block(world, bounds, block::POWDER_SNOW)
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

#[derive(Clone, Copy)]
pub(super) enum AttributeUpdate {
    Join,
    Effect(EffectId),
    Pair,
}

impl Player {
    pub(super) fn send_effects_on_join(&self) {
        self.changed_attributes(|body| self.send_bytes(body));
        if self.game_mode == play::GameMode::Creative
            || self.frozen_ticks > 0
            || self.effects.iter().next().is_some()
        {
            self.effect_attributes(AttributeUpdate::Join, |body| self.send_bytes(body));
            for effect in self.effects.iter() {
                self.send(&effect.packet(self.entity_id, false));
            }
        }
    }

    pub(super) fn effect_attributes(
        &self,
        changed: AttributeUpdate,
        mut send: impl FnMut(bytes::Bytes),
    ) {
        let registry = StaticRegistry::get("minecraft:attribute").unwrap();
        let mut updates = if matches!(changed, AttributeUpdate::Pair)
            || matches!(changed, AttributeUpdate::Join)
                && self.game_mode == play::GameMode::Creative
        {
            let mut attributes = self.paired_attributes;
            attributes.insert("minecraft:block_interaction_range");
            attributes.insert("minecraft:entity_interaction_range");
            attributes
        } else {
            Default::default()
        };
        if matches!(changed, AttributeUpdate::Pair)
            || matches!(changed, AttributeUpdate::Join) && self.frozen_ticks > 0
        {
            updates.insert("minecraft:movement_speed");
        }
        for row in glowberry_data::EFFECT_MODIFIERS {
            let relevant = match changed {
                AttributeUpdate::Join | AttributeUpdate::Pair => {
                    self.effects.modifiers(row.attribute).next().is_some()
                }
                AttributeUpdate::Effect(id) => id.0 == row.effect,
            };
            if relevant {
                updates.insert(registry.entries[usize::from(row.attribute)]);
            }
        }
        for name in updates.names() {
            // Pairing and login already sent every saved attribute.
            if (matches!(changed, AttributeUpdate::Effect(_))
                || attributes::entry(self.attributes.as_deref(), name).is_none())
                && let Some(body) = self.attribute_packet(name)
            {
                send(body);
            }
        }
    }
}

impl crate::entity::mob::Mob {
    pub(super) fn effect_attributes(
        &self,
        changed: AttributeUpdate,
        mut send: impl FnMut(bytes::Bytes),
    ) {
        if matches!(changed, AttributeUpdate::Join)
            && self.effects.iter().next().is_none()
            && self.frozen_ticks == 0
        {
            return;
        }
        send_attributes(
            &self.effects,
            self.id,
            changed,
            |name, modifiers| {
                if !matches!(
                    name,
                    "minecraft:movement_speed"
                        | "minecraft:max_health"
                        | "minecraft:max_absorption"
                        | "minecraft:safe_fall_distance"
                ) {
                    return None;
                }
                let base = self.default_attribute(name)?;
                let (base, saved) = self.saved_attribute(name, base);
                modifiers.extend(saved);
                Some(base)
            },
            self.frozen_ticks,
            false,
            |packet| send(encode(packet)),
        );
    }
}

// Only send attributes the client predicts. A removal still sends the
// base and any surviving modifiers, including sprint and powder snow.
fn send_attributes<'a>(
    effects: &Effects,
    entity_id: i32,
    changed: AttributeUpdate,
    base: impl Fn(&str, &mut SmallVec<[AttributeModifier<'a>; 4]>) -> Option<f64>,
    frozen_ticks: u8,
    sprinting: bool,
    mut send: impl FnMut(&play::UpdateAttributes<'_>),
) {
    let registry = StaticRegistry::get("minecraft:attribute").unwrap();
    let mut ids = SmallVec::<[u16; 6]>::new();
    for row in glowberry_data::EFFECT_MODIFIERS {
        let relevant = match changed {
            AttributeUpdate::Join | AttributeUpdate::Pair => {
                effects.modifiers(row.attribute).next().is_some()
            }
            AttributeUpdate::Effect(id) => id.0 == row.effect,
        };
        if relevant && !ids.contains(&row.attribute) {
            ids.push(row.attribute);
        }
    }
    if matches!(changed, AttributeUpdate::Pair)
        || matches!(changed, AttributeUpdate::Join) && frozen_ticks > 0
    {
        let speed = glowberry_data::attribute::MOVEMENT_SPEED;
        if !ids.contains(&speed) {
            ids.push(speed);
        }
    }
    for id in ids {
        let name = registry.entries[usize::from(id)];
        let mut modifiers: SmallVec<[AttributeModifier; 4]> = effects.modifiers(id).collect();
        let Some(value) = base(name, &mut modifiers) else {
            continue;
        };
        if name == "minecraft:movement_speed" {
            if frozen_ticks > 0 {
                modifiers.push(AttributeModifier {
                    id: "minecraft:powder_snow",
                    amount: freezing_slowdown(frozen_ticks),
                    operation: 0,
                });
            }
            if sprinting {
                modifiers.push(AttributeModifier {
                    id: "minecraft:sprinting",
                    amount: f64::from(0.3_f32),
                    operation: 2,
                });
            }
        }
        send(&play::UpdateAttributes {
            entity_id,
            attributes: &[(i32::from(id), value, &modifiers)],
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
        if let Living::Mob(slot) = target
            && self.entities.mob(slot).ty.hooks.shakes_off_effects
        {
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
        // An omen is heard as it starts, whatever brings it.
        let sound = match effect.id.name() {
            "minecraft:bad_omen" => Some("minecraft:event.mob_effect.bad_omen"),
            "minecraft:raid_omen" => Some("minecraft:event.mob_effect.raid_omen"),
            "minecraft:trial_omen" => Some("minecraft:event.mob_effect.trial_omen"),
            _ => None,
        }
        .filter(|_| target.effects(self).level(effect.id.name()) == 0);
        let entity_id = target.id(self);
        // Icon-only water breathing still fires the advancement criterion
        // on each refresh. Only replacing visible swirls affects viewers.
        let private_breath = matches!(target, Living::Player(_))
            && effect.id.name() == "minecraft:water_breathing"
            && !effect.visible()
            && !target
                .effects(self)
                .iter()
                .any(|old| old.id == effect.id && old.visible());
        let Some(packet) = target.effects(self).add(entity_id, effect) else {
            return false;
        };
        self.status_packet(target, Change::Updated(packet));
        if let (Some(sound), Living::Player(index)) = (sound, target) {
            let at = self.players[index].position;
            self.entity_sound_from(sound, at, 1., 1., SoundSource::Players as i32);
        }
        self.effect_metadata_changed(target, source_id, !private_breath);
        true
    }

    pub(in crate::game) fn clear_effects(
        &mut self,
        target: Living,
        effect: Option<EffectId>,
    ) -> bool {
        let removed = target.effects(self).clear(effect);
        for &(id, modifier) in &removed {
            self.status_packet(target, Change::Removed { id, modifier });
        }
        if !removed.is_empty() {
            self.fit_vitals(target);
            self.effect_metadata_changed(target, None, true);
        }
        !removed.is_empty()
    }

    fn status_packet(&self, target: Living, change: Change) {
        // Vanilla sends effect packets to the affected player's own connection.
        // Other clients see the synced particle list and shared flags.
        let changed = match &change {
            Change::Resend(_) => None,
            Change::Updated(packet) => Some(EffectId(packet.effect_id as u8)),
            Change::Removed { id, modifier } => modifier.then_some(*id),
        };
        let absorption = changed.is_some_and(|id| id.name() == "minecraft:absorption");
        if absorption {
            self.send_attribute(target, "minecraft:max_absorption");
        }
        if let (Living::Mob(slot), Some(id)) = (target, changed)
            && !absorption
        {
            let mob = self.entities.mob(slot);
            mob.effect_attributes(AttributeUpdate::Effect(id), |body| {
                self.broadcast_entity(mob.id, body)
            });
        } else if let Living::Player(index) = target {
            let player = &self.players[index];
            if let Some(id) = changed
                && !absorption
            {
                player.effect_attributes(AttributeUpdate::Effect(id), |body| {
                    self.broadcast_player(player.entity_id, body)
                });
            }
            match change {
                Change::Updated(packet) | Change::Resend(packet) => player.send(&packet),
                Change::Removed { id, .. } => player.send(&play::RemoveMobEffect {
                    entity_id: player.entity_id,
                    effect_id: i32::from(id.0),
                }),
            }
        }
    }

    fn effect_metadata_changed(&mut self, target: Living, source_id: Option<i32>, sync: bool) {
        match target {
            Living::Player(index) => {
                if sync {
                    self.sync_player_effect_data(index);
                }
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
            Living::Stand(slot) => {
                let stand = self.entities.stand_mut(slot);
                stand.freeze_changed = true;
            }
        }
    }

    /// An effect that ends takes the health and absorption it made room for.
    /// One that starts leaves a maximum lowered this tick to the next turn.
    fn fit_vitals(&mut self, target: Living) {
        self.fit_health(target);
        let most = match target {
            Living::Player(index) => self.players[index].max_absorption(),
            Living::Mob(slot) => self.entities.mob(slot).max_absorption(),
            Living::Stand(slot) => self.entities.stand(slot).max_absorption(),
        };
        target.effects(self).limit_absorption(most);
    }

    /// Nothing keeps more health than its maximum when that falls.
    pub(super) fn fit_health(&mut self, target: Living) {
        match target {
            Living::Player(index) => {
                let player = &mut self.players[index];
                player.vitals.health = player.vitals.health.min(player.max_health());
            }
            Living::Mob(slot) => {
                let mob = self.entities.mob_mut(slot);
                mob.health = mob.health.min(mob.max_health());
                mob.sync.dirty = true;
            }
            Living::Stand(slot) => {
                let stand = self.entities.stand_mut(slot);
                stand.health = stand.health.min(stand.max_health());
                stand.set(crate::entity::stand::Flags::DIRTY, true);
            }
        }
    }

    /// Follows up on a maximum changed since the entity's last turn.
    pub(super) fn refit_health(&mut self, target: Living, id: i32) {
        if !self.entities.refitted.is_empty() && self.entities.refitted.remove(&id) {
            self.fit_vitals(target);
        }
    }

    pub(super) fn sync_player_effect_data(&mut self, index: usize) {
        self.players[index].statistics.scores_changed = true;
        let player = &self.players[index];
        let particles = player.effects.particles();
        self.broadcast_player(
            player.entity_id,
            encode(&play::SetEntityData {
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
            }),
        );
    }

    pub(super) fn tick_effects(&mut self, target: Living, age: u64, undead: bool) {
        if target.health(self) > 0.0 {
            let actions: SmallVec<[Action; 4]> = target
                .effects(self)
                .iter()
                .filter(|effect| effect.duration == -1 || effect.duration > 0)
                .filter_map(|effect| effect.action(age, undead))
                .collect();
            for action in actions {
                self.apply_action(target, action, Default::default());
            }
        }
        let entity_id = target.id(self);
        let changes = target.effects(self).tick(entity_id);
        let mut changed = false;
        for change in changes {
            changed |= !matches!(change, Change::Resend(_));
            self.status_packet(target, change);
        }
        if changed {
            self.fit_vitals(target);
            self.effect_metadata_changed(target, None, true);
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
            Living::Stand(s) => {
                self.damage_stand(s, amount, kind, source);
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
                let player = &mut self.players[index];
                let most = player.max_health();
                player.vitals.heal(amount, most);
            }
            (Living::Mob(slot), Action::Heal(amount)) => {
                let mob = self.entities.mob_mut(slot);
                if mob.health > 0.0 {
                    let cap = mob.max_health();
                    mob.health = (mob.health + amount).min(cap);
                    mob.sync.dirty = true;
                }
            }
            (Living::Stand(slot), Action::Heal(amount)) => {
                let stand = self.entities.stand_mut(slot);
                stand.health = (stand.health + amount).min(stand.max_health());
                stand.set(crate::entity::stand::Flags::DIRTY, true);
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
            Living::Stand(slot) => {
                self.damage_stand(slot, amount, kind, Default::default());
            }
        }
    }

    pub(super) fn tick_mob_effects(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let (alive, ticks) = (mob.death_ticks < 19, u64::from(mob.ticks));
        let undead = tags::entity_type::INVERTED_HEALING_AND_HARM.contains(mob.type_id.0);
        // Removal on tick 20 precedes the final countdown.
        if alive && mob.effects.iter().next().is_some() {
            self.tick_effects(Living::Mob(slot), ticks, undead);
        }
        // An instant effect meets the health from before the limit.
        self.refit_health(Living::Mob(slot), self.entities.mob(slot).id);
    }

    pub(super) fn tick_player_effects(&mut self, index: usize) {
        if self.players[index].vitals.is_dead() {
            let player = &mut self.players[index];
            player.death_ticks = player.death_ticks.wrapping_add(1);
            if player.body_gone() {
                return;
            }
            if player.death_ticks == 20 {
                player.mark_body_gone();
                self.release_effects(Living::Player(index));
                self.players[index].effects = Effects::default();
                self.sync_player_effect_data(index);
                self.remove_body(index);
                self.views_changed = true;
            } else {
                self.tick_effects(Living::Player(index), self.ticks, false);
            }
            return;
        }
        let target = Living::Player(index);
        if self.players[index].effects.iter().next().is_some() && !self.tick_omens(index) {
            self.tick_effects(target, self.ticks, false);
        }
        self.refit_health(target, self.players[index].entity_id);
        let powder = in_powder_snow(&self.world, self.players[index].hitbox());
        self.tick_freezing(target, powder, self.ticks);
        let player = &self.players[index];
        let eye = player.actor().eye_position();
        let wet = physics::eyes_in_water(&self.world, eye);
        if !wet
            && self.rules.item_action(player.inventory.slot(5).item())
                == Some(crate::block::ItemAction::StoreBreath)
        {
            self.add_effect(
                target,
                Effect::icon_only("minecraft:water_breathing", 200, 0),
            );
        }
        let player = &mut self.players[index];
        if player.vitals.is_dead() || player.game_mode.is_invulnerable() {
            return;
        }
        let submerged = wet
            && crate::block::bubble::drag(self.world.block(crate::entity::mob::block_at(eye)))
                .is_none();
        let old_air = player.air;
        let mut drown = false;
        if submerged && !player.effects.breathes_underwater() {
            if player.effects.level("minecraft:breath_of_the_nautilus") > 0 {
                return;
            }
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
            if let Some(stream) = &mut player.stream {
                stream.metadata_changed();
            }
            player.statistics.scores_changed = true;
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
            Living::Stand(slot) => self.entities.stand(slot).frozen_ticks,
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
                self.broadcast_player(id, encode(&packet));
                self.send_attribute(target, "minecraft:movement_speed");
            }
            Living::Mob(slot) => {
                self.entities.mob_mut(slot).frozen_ticks = ticks;
                self.broadcast_entity(id, encode(&packet));
            }
            Living::Stand(slot) => {
                let stand = self.entities.stand_mut(slot);
                stand.frozen_ticks = ticks;
                stand.wake();
                stand.set(crate::entity::stand::Flags::DIRTY, true);
            }
        }
    }

    pub(super) fn tick_mob_freezing(&mut self, slot: Slot, powder: bool) {
        let mob = self.entities.mob(slot);
        self.tick_freezing(Living::Mob(slot), powder, u64::from(mob.ticks));
    }

    pub(super) fn tick_stand_freezing(&mut self, slot: Slot, powder: bool) {
        let ticks = self.entities.stand(slot).ticks;
        self.tick_freezing(Living::Stand(slot), powder, ticks.into());
    }

    fn tick_freezing(&mut self, target: Living, powder: bool, age: u64) {
        let dead = target.health(self) <= 0.0;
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
        if !dead && susceptible && next == FULLY_FROZEN && age.is_multiple_of(40) {
            self.effect_damage(target, DamageKind::Freeze, if effect { 1.5 } else { 1.0 });
        }
    }
}

impl Game {
    pub(super) fn infested_hit(&mut self, target: Living) {
        if target.effects(self).level("minecraft:infested") == 0 || self.rng.next_f32() >= 0.1 {
            return;
        }
        let bounds = target.bounds(self);
        let centre = std::array::from_fn(|i| (bounds.min[i] + bounds.max[i]) * 0.5);
        for _ in 0..=self.rng.below(2) {
            self.spawn_reaction_mob("minecraft:silverfish", centre);
        }
    }

    // Death reactions run at body removal. Discarding, unloading and
    // saving an entity must never release its effects.
    pub(super) fn release_effects(&mut self, target: Living) {
        let effects = target.effects(self);
        let oozing = effects.level("minecraft:oozing") > 0;
        let weaving = effects.level("minecraft:weaving") > 0;
        let charged = effects.level("minecraft:wind_charged") > 0;
        if !oozing && !weaving && !charged {
            return;
        }
        let bounds = target.bounds(self);
        let [x, y, z] = std::array::from_fn(|i| (bounds.min[i] + bounds.max[i]) * 0.5);
        if oozing {
            let limit = self
                .world
                .game_rules()
                .get_int("minecraft:max_entity_cramming", 24);
            let mut count = 2;
            if limit > 0 {
                let area = Aabb {
                    min: bounds.min.map(|v| v - 2.),
                    max: bounds.max.map(|v| v + 2.),
                };
                let mut nearby = 0;
                self.entities.visit_sections(&area, |slot| {
                    if slot.is_mob() {
                        let mob = self.entities.mob(slot);
                        if mob.type_id.name() == "minecraft:slime"
                            && crate::entity::intersects(&area, &mob.bbox())
                        {
                            nearby += 1;
                        }
                    }
                });
                count = count.min(limit - nearby);
            }
            for _ in 0..count {
                self.spawn_reaction_mob("minecraft:slime", [x, bounds.min[1] + 0.5, z]);
            }
        }
        if weaving
            && (matches!(target, Living::Player(_))
                || self
                    .world
                    .game_rules()
                    .get_bool("minecraft:mob_griefing", true))
        {
            self.weave(crate::entity::mob::block_at([x, bounds.min[1], z]));
        }
        if charged {
            let power = 3. + 2. * self.rng.next_f32();
            self.explode(super::explosion::Explosion {
                centre: [x, y, z],
                power,
                fire: false,
                interaction: super::explosion::Interaction::Charged,
                source: None,
            });
        }
    }

    fn spawn_reaction_mob(&mut self, name: &str, pos: [f64; 3]) {
        use crate::entity::mob::{Mob, vanilla::cube};
        let Some(ty) =
            EntityTypeId::from_name(name).and_then(|id| self.world.mob_registry().get(id))
        else {
            return;
        };
        let mut mob = Mob::new(ty, crate::host::uuid().as_u128(), pos);
        mob.yaw = self.rng.next_f32() * 360.;
        mob.head_yaw = mob.yaw;
        if name == "minecraft:slime" {
            cube::set_size(&mut mob, 2);
        } else {
            let angle = f64::from(self.rng.next_f32()) * std::f64::consts::TAU;
            mob.vel = [-angle.sin() * 0.3, 0., angle.cos() * 0.3];
        }
        mob.sync.velocity = mob.vel;
        mob.id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.add_mob(mob, self.world.mob_registry());
    }

    fn weave(&mut self, centre: BlockPos) {
        use crate::block::{Support, flags};
        use glowberry_data::property::Direction;
        let mut sites = SmallVec::<[BlockPos; 9]>::new();
        for x in centre.x - 1..=centre.x + 1 {
            for z in centre.z - 1..=centre.z + 1 {
                for y in centre.y - 1..=centre.y + 1 {
                    let pos = BlockPos::new(x, y, z);
                    let below = self.world.block(BlockPos::new(x, y - 1, z));
                    if self.world.block(pos).data().is_replaceable()
                        && self
                            .rules
                            .face_supports(below, Direction::Up, Support::Full)
                    {
                        sites.push(pos);
                    }
                }
            }
        }
        let mut level = blocks!(self);
        for _ in 0..(2 + self.rng.below(2)).min(sites.len() as u32) {
            let index = self.rng.below(sites.len() as u32) as usize;
            level.set_block(sites.swap_remove(index), block::COBWEB, flags::DEFAULT);
        }
        let effects = level.effects;
        self.apply_effects(effects);
    }
}

#[cfg(test)]
mod tests;
