//! Melee attacks. A single swing samples the attacking stack and charge once,
//! even if several targets are hit or retaliation breaks a piece of equipment.
mod blocking;
mod spear;
#[cfg(test)]
mod tests;
pub(super) mod weapon;

pub(crate) use blocking::can_block;

use std::num::{NonZeroU8, NonZeroU64};

use glowberry_data::{
    Aabb, SoundEventId, StaticRegistry,
    enchantments::{Action, ValueKind},
    tags,
};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{Hand, Sound},
        play::{self, GameMode},
    },
};
use smallvec::SmallVec;

use super::{
    Game, Player,
    boats::VehicleHit,
    effects::Living,
    explosion::{Explosion, Interaction},
    fixtures::Force,
    mobs::{attack_charge, distance_squared, melee_attribute, scaled_damage},
    projectiles::HitSource,
};
use crate::{
    enchantments::{self, Context, MAIN},
    entity::{intersects, mob::Blow, physics},
    inventory::ARMOUR,
    loot,
    vitals::DamageKind,
};

#[derive(Default)]
pub(super) struct Combat {
    pub last_attacker: i32,
    pub attacker_type: u16,
    pub credit: u8,
    flags: u8,
    started: u32,
    // Checked every 20 ticks and expires after 300. Only the low bits matter.
    last_hit: u16,
    pub last_use_offhand: bool,
    /// One plus the tick of the last visible swing. A rejected swing still resets attack charge.
    last_whack: Option<NonZeroU64>,
    pub spin: Option<NonZeroU8>,
    spin_weapon: ItemStack,
}

/// Kill credit expires before the client leaves combat.
const IN_COMBAT: u8 = 1;
const HIT_MOTION: u8 = 2;
const BODY_GONE: u8 = 4;
const REJOINED_DEAD: u8 = 8;

enum Knockback {
    Direct(f64),
    Sweep,
    None,
}

const SPIN_TICKS: u8 = 20;

impl Player {
    pub(super) fn mark_rejoined_dead(&mut self) {
        self.combat.flags |= REJOINED_DEAD;
    }

    pub(super) fn rejoined_dead(&self) -> bool {
        self.combat.flags & REJOINED_DEAD != 0
    }

    pub(crate) fn body_gone(&self) -> bool {
        self.combat.flags & BODY_GONE != 0
    }

    pub(super) fn mark_body_gone(&mut self) {
        self.combat.flags |= BODY_GONE;
    }

    pub(super) fn mark_hit_motion(&mut self) {
        self.combat.flags |= HIT_MOTION;
        self.peer_impulse(false);
    }

    pub(super) fn has_hit_motion(&self) -> bool {
        self.combat.flags & HIT_MOTION != 0
    }

    pub(super) fn clear_hit_motion(&mut self) {
        self.combat.flags &= !HIT_MOTION;
    }

    pub(super) fn record_hit(&mut self, living_source: bool) {
        if self.combat.flags & IN_COMBAT != 0
            && (self.age as u16).wrapping_sub(self.combat.last_hit) > 300
        {
            self.end_combat();
        }
        if living_source && self.combat.flags & IN_COMBAT == 0 {
            self.combat.flags |= IN_COMBAT;
            self.combat.started = self.age;
            self.send(&play::PlayerCombatEnter);
        }
        self.combat.last_hit = self.age as u16;
    }

    pub(super) fn end_combat(&mut self) {
        if self.combat.flags & IN_COMBAT != 0 {
            self.combat.flags &= !IN_COMBAT;
            self.send(&play::PlayerCombatEnd(
                self.age.wrapping_sub(self.combat.started),
            ));
        }
    }

    // The hand flag changes on release. The pose and hitbox follow one tick later.
    pub(super) fn in_spin_pose(&self) -> bool {
        matches!(self.combat.spin, Some(ticks) if ticks.get() < SPIN_TICKS)
    }

    fn attack_speed(&self) -> f32 {
        let weapon = self.inventory.main_hand();
        self.combat_attribute("minecraft:attack_speed", || {
            f64::from(
                melee_attribute(
                    weapon,
                    "minecraft:attack_speed",
                    4.0,
                    weapon.item().melee().speed,
                    1024.0,
                ) * self.effects.attack_speed_multiplier(),
            )
        }) as f32
    }

    fn charge(&self, tick: u64) -> f32 {
        self.last_attack.map_or(1.0, |last| {
            attack_charge(tick.saturating_sub(last), self.attack_speed())
        })
    }

    pub(super) fn attack_reaches(&self, bounds: Aabb) -> bool {
        let range = weapon::range(
            self.inventory.main_hand(),
            self.game_mode == GameMode::Creative,
        );
        let reach = range.map_or_else(|| self.entity_reach(), |r| r.max + r.margin + 3.);
        super::mobs::distance_to_box(self.actor().eye_position(), bounds) <= reach.powi(2)
    }

    fn ready_to_attack(&mut self, tick: u64) -> bool {
        let limit = weapon::minimum_charge(self.inventory.main_hand());
        if limit <= 0. {
            return true;
        }
        self.update_attack_item(tick);
        // The server allows five ticks of latency when admitting the attack.
        // Damage still uses the actual charge at half a tick.
        self.last_attack.is_none_or(|last| {
            let delay = (20. / f64::from(self.attack_speed())) as f32;
            (tick.saturating_sub(last) as f32 + 5.) / delay >= limit
        })
    }

    pub(super) fn forward(&self) -> [f64; 2] {
        let (sin, cos) = f64::from(self.yaw).to_radians().sin_cos();
        [-sin, cos]
    }

    fn can_attack(&self) -> bool {
        self.awaiting_teleport.is_none() && self.can_fight()
    }

    fn can_fight(&self) -> bool {
        !self.vitals.is_dead()
            && self.game_mode != GameMode::Spectator
            && !self.credits_pending
            && self.sleep.bed.is_none()
    }

    pub(super) fn knockback_scale(&self) -> f64 {
        let worn = || {
            let steady = |slot| {
                super::mobs::armour_steadiness(&self.sent_equipment[10 - slot], 12 - slot as i32)
            };
            ARMOUR.into_iter().map(steady).sum::<f64>().min(1.0)
        };
        1.0 - self.combat_attribute("minecraft:knockback_resistance", worn)
    }
}

impl Living {
    pub(super) fn position(self, game: &Game) -> [f64; 3] {
        match self {
            Self::Mob(slot) => game.entities.mob(slot).pos,
            Self::Stand(slot) => game.entities.stand(slot).pos,
            Self::Player(index) => game.players[index].position,
        }
    }

    pub(super) fn bounds(self, game: &Game) -> Aabb {
        match self {
            Self::Mob(slot) => game.entities.mob(slot).bbox(),
            Self::Stand(slot) => game.entities.stand(slot).bounds(),
            Self::Player(index) => game.players[index].hitbox(),
        }
    }

    fn melee_context(self, game: &Game) -> Context {
        Context {
            event: self.enchantment_context(game).event,
            ..Context::melee(self.entity_type(game).name())
        }
    }

    fn grounded(self, game: &Game) -> bool {
        match self {
            Self::Mob(slot) => game.entities.mob(slot).on_ground,
            Self::Stand(slot) => game.entities.stand(slot).grounded(),
            Self::Player(index) => game.players[index].on_ground,
        }
    }

    pub(super) fn resistance_scale(self, game: &Game) -> f64 {
        match self {
            Self::Mob(slot) => game.entities.mob(slot).knockback_scale(),
            Self::Stand(slot) => game.entities.stand(slot).knockback_scale(),
            Self::Player(index) => game.players[index].knockback_scale(),
        }
    }
}

/// The most powerful blast a pack's enchantment can set off with a hit.
const MAX_BLAST: f32 = 16.;

impl Game {
    pub(super) fn pvp_allowed(&self, attacker: &Player, target: &Player) -> bool {
        self.world.game_rules().get_bool("minecraft:pvp", true)
            && !self.team_protects(attacker, target)
    }

    fn team_protects(&self, attacker: &Player, target: &Player) -> bool {
        self.world.board().team(&attacker.name).is_some_and(|t| {
            self.world.board().in_team(&target.name, t)
                && !t.data.bool("AllowFriendlyFire").unwrap_or(true)
        })
    }

    pub(super) fn start_spin(&mut self, index: usize, weapon: ItemStack, strength: f32) {
        let player = &mut self.players[index];
        let yaw = f64::from(player.yaw.to_radians());
        let pitch = f64::from(-player.pitch.to_radians());
        let flat = crate::block::table_cos(pitch);
        let aim = [
            -crate::block::table_sin(yaw) * flat,
            crate::block::table_sin(pitch),
            crate::block::table_cos(yaw) * flat,
        ];
        let length = aim.iter().map(|x| x * x).sum::<f32>().sqrt();
        // The client applies the launch itself. Sending another impulse doubles it.
        for (v, direction) in player.known_movement.iter_mut().zip(aim) {
            *v += f64::from(direction / length * strength);
        }
        if player.on_ground {
            let lift = physics::collide(
                &self.world,
                &player.hitbox(),
                [0.0, 1.199_999_928_474_426_3, 0.0],
            );
            player.position[1] += lift.delta[1];
            player.on_ground = false;
            player.moved = true;
        }
        let sound = enchantments::sound(
            &weapon,
            glowberry_data::enchantments::Sound::Spin,
            "minecraft:item.trident.throw",
        );
        player.combat.spin = NonZeroU8::new(SPIN_TICKS);
        player.combat.spin_weapon = weapon;
        if let Some(sound) = sound {
            self.combat_sound_except(index, sound);
        }
        self.sync_player_use(index);
    }

    fn tick_spin(&mut self, index: usize) {
        let player = &self.players[index];
        let Some(ticks) = player.combat.spin else {
            return;
        };
        if !player.can_fight() {
            self.players[index].combat.spin = None;
            self.players[index].combat.spin_weapon = ItemStack::EMPTY;
            self.sync_player_use(index);
            return;
        }
        let mut area = player.hitbox();
        for i in 0..3 {
            let delta = player.last_tick_position[i] - player.position[i];
            area.min[i] += delta.min(0.0);
            area.max[i] += delta.max(0.0);
        }
        // A pending teleport blocks attack packets, not an ongoing spin.
        let target = self.nearby(index, area).into_iter().next();
        if let Some(next) = NonZeroU8::new(ticks.get() - 1)
            && target.is_none()
        {
            self.players[index].combat.spin = Some(next);
            if ticks.get() == SPIN_TICKS {
                self.sync_player_use(index);
            }
            return;
        }
        self.players[index].combat.spin = None;
        let weapon = std::mem::take(&mut self.players[index].combat.spin_weapon);
        if let Some(target) = target {
            // PvP protection can prevent damage, but the collision still ends the spin.
            self.attack_living(index, target, 0, Some(weapon));
            let player = &mut self.players[index];
            player.known_movement = player.known_movement.map(|v| v * -0.2);
        }
        self.sync_player_use(index);
    }

    // A tracked hit sends the final velocity to the victim and observers,
    // in addition to the ordinary movement update when velocity changed.
    pub(super) fn sync_hit_motion(&mut self, index: usize) {
        let p = &mut self.players[index];
        if !p.has_hit_motion() {
            return;
        }
        p.clear_hit_motion();
        let packet = play::SetEntityMotion {
            entity_id: p.entity_id,
            velocity: p.tracked_velocity(),
        };
        self.broadcast_player(packet.entity_id, encode(&packet));
    }

    pub(super) fn tick_combat(&mut self, index: usize) {
        self.tick_spin(index);
        let player = &mut self.players[index];
        let state = &mut player.combat;
        state.credit = state.credit.saturating_sub(1);
        if state.flags & IN_COMBAT != 0
            && player.age.is_multiple_of(20)
            && (player.age as u16).wrapping_sub(state.last_hit) > 300
        {
            player.end_combat();
        }
    }

    // Each player's spear and health update run together, in join order, so
    // a hit on a player who joined later shows this tick and a hit on one who
    // joined earlier shows the next, as in vanilla. Wear shows at the next
    // inventory update.
    pub(super) fn finish_combat_tick(&mut self) {
        for i in 0..self.players.len() {
            self.tick_spear(i);
            let player = &mut self.players[i];
            let previous = player.sent_vitals;
            player.sync_vitals();
            // Food and saturation are private. Health also drives the body other players see.
            if previous.is_none_or(|(health, _, _)| health != player.vitals.health) {
                let id = player.entity_id;
                let health = player.vitals.health;
                self.broadcast_player(
                    id,
                    encode(&play::SetEntityData {
                        entity_id: id,
                        values: &[(play::LIVING_HEALTH, play::EntityData::Float(health))],
                    }),
                );
            }
        }
    }

    pub(super) fn set_sprinting(&mut self, index: usize, sprinting: bool) {
        if self.players[index].sprinting != sprinting {
            self.players[index].sprinting = sprinting;
            self.sync_player_use(index);
            self.send_attribute(Living::Player(index), "minecraft:movement_speed");
        }
    }

    pub(super) fn swing(&mut self, index: usize, hand: Hand) {
        let player = &mut self.players[index];
        let mut swing = play::HandSwing::whack(player.entity_id, hand);
        if let Some(spear) = player.inventory.main_hand().item().spear() {
            swing.animation = play::HandSwing::STAB;
            swing.duration = spear.duration;
            player.combat.last_whack = None;
        } else {
            let now = self.ticks + 1;
            if let Some(last) = player.combat.last_whack {
                let age = now - last.get();
                // Same-tick punches all show. Later punches wait past the halfway point.
                let haste = player.effects.level("minecraft:haste");
                let duration = if haste > 0 {
                    6_u16.saturating_sub(haste)
                } else {
                    6 + 2 * player.effects.level("minecraft:mining_fatigue")
                };
                if age != 0 && age <= u64::from(duration / 2) {
                    return;
                }
            }
            player.combat.last_whack = NonZeroU64::new(now);
        }
        let body = encode(&swing);
        for other in self
            .players
            .iter()
            .filter(|p| p.peers.contains(&swing.entity_id))
        {
            other.send_bytes(body.clone());
        }
    }

    /// A player's hit that did nothing.
    pub(super) fn dull_thud(&mut self, pos: [f64; 3]) {
        self.entity_sound_from("minecraft:entity.player.attack.nodamage", pos, 1.0, 1.0, 7);
    }

    pub(super) fn swat_bullet(&mut self, index: usize, slot: crate::entity::Slot) {
        let player = &mut self.players[index];
        player.update_attack_item(self.ticks);
        let sound = if player.charge(self.ticks) > 0.9 {
            "minecraft:entity.player.attack.strong"
        } else {
            "minecraft:entity.player.attack.weak"
        };
        player.last_attack = Some(self.ticks);
        let pos = player.position;
        self.break_guided(slot, true);
        self.entity_sound_from(sound, pos, 1., 1., 7);
    }

    pub(super) fn attack(&mut self, index: usize, id: i32) {
        let player = &mut self.players[index];
        if !player.can_attack()
            || player.entity_id == id
            || weapon::jab(player.inventory.main_hand()).is_some()
            || !player.ready_to_attack(self.ticks)
        {
            return;
        }
        let creative = player.game_mode == GameMode::Creative;
        if player.tracking.contains(&id)
            && let Some(slot) = self.entities.by_id(id)
            && matches!(
                slot.pool(),
                crate::entity::CRYSTALS
                    | crate::entity::FRAMES
                    | crate::entity::PAINTINGS
                    | crate::entity::CUSHIONS
            )
            && let Some(bounds) = self.entities.bounds(slot)
            && player.attack_reaches(bounds)
        {
            player.update_attack_item(self.ticks);
            player.last_attack = Some(self.ticks);
            let attacker = player.entity_id;
            if slot.is_fixture() {
                // An adventurer can empty a frame but not take a seat away.
                let spared =
                    slot.pool() == crate::entity::CUSHIONS && !player.game_mode.may_build();
                let pos = player.position;
                let blow = self.blow_by(Some(attacker), Force::Hit);
                if spared || !self.knock(slot, blow) {
                    self.dull_thud(pos);
                }
            } else {
                self.hit_crystal(slot, Some(attacker), creative);
            }
            return;
        }
        if self.hit_prop(index, id) {
            return;
        }
        if let Some(slot) = self.reachable_vehicle(index, id, true) {
            let player = &mut self.players[index];
            player.update_attack_item(self.ticks);
            let charge = player.charge(self.ticks);
            player.last_attack = Some(self.ticks);
            let damage =
                attack_damage(player, player.inventory.main_hand()) * (0.2 + 0.8 * charge * charge);
            let hit = if creative {
                VehicleHit::Creative
            } else {
                VehicleHit::Normal
            };
            if slot.pool() == crate::entity::BOATS {
                self.hurt_boat(slot, damage, hit);
            } else {
                self.hurt_cart(slot, damage, hit, false);
            }
            return;
        }
        if self.deflect_fireball(index, id) {
            return;
        }
        let player = &self.players[index];
        let mut part = 0;
        let target = if let Some(other) = self
            .players
            .iter()
            .position(|p| p.entity_id == id && p.game_mode != GameMode::Spectator)
        {
            Living::Player(other)
        } else if player.tracking.contains(&id)
            && let Some(slot) = self.entities.by_id(id).filter(|s| s.is_mob())
        {
            Living::Mob(slot)
        } else if player.tracking.contains(&id)
            && let Some(slot) = self
                .entities
                .by_id(id)
                .filter(|s| s.pool() == crate::entity::STANDS)
        {
            Living::Stand(slot)
        } else if let Some((slot, struck)) = self.entities.by_part(id)
            && let mob = self.entities.mob(slot)
            && player.tracking.contains(&mob.id)
        {
            part = struck;
            Living::Mob(slot)
        } else {
            return;
        };
        if target.health(self) <= 0. || !player.attack_reaches(self.struck(target, part)) {
            return;
        }

        self.attack_living(index, target, part, None);
    }

    /// What a blow at `target` lands on, which is one part of a body that
    /// has them.
    fn struck(&self, target: Living, part: u8) -> Aabb {
        if let (Living::Mob(slot), 1..) = (target, part)
            && let mob = self.entities.mob(slot)
            && let Some(parts) = mob.ty.hooks.parts
        {
            return (parts.boxes)(mob)[usize::from(part) - 1];
        }
        target.bounds(self)
    }

    /// Hits somebody, or a part of their body. A part feels the damage and
    /// little else that a blow brings.
    fn attack_living(&mut self, index: usize, target: Living, part: u8, spin: Option<ItemStack>) {
        let whole = part == 0;
        let bounds = self.struck(target, part);
        let player = &mut self.players[index];
        player.update_attack_item(self.ticks);
        let charge = player.charge(self.ticks);
        player.last_attack = Some(self.ticks);
        let spinning = spin.is_some();
        let weapon = spin.unwrap_or_else(|| player.inventory.main_hand().clone());
        let full = charge > 0.9;
        let sprint = full && player.sprinting;
        let fall = player.vitals.fall_distance as f32;
        let smash = !player.flying && smashes(&weapon, fall);
        let critical = whole
            && full
            && !player.on_ground
            && !player.flying
            && !sprint
            && fall > 0.0
            && player.effects.level("minecraft:blindness") == 0
            && !physics::in_water(&self.world, player.position);
        let [dx, _, dz] = player.known_movement;
        let sweep = full
            && player.on_ground
            && !sprint
            && !critical
            && dx.hypot(dz) < f64::from(player.walk_speed) * 2.5
            && tags::item::SWORDS.contains(weapon.item().0);
        let pos = player.position;
        let facing = player.forward();
        let context = target.melee_context(self);
        let base = if spinning {
            8.0
        } else {
            attack_damage(&self.players[index], &weapon)
        };
        let bonus =
            enchantments::modify(&weapon, MAIN, ValueKind::Damage, base, context, None) - base;
        let mut damage = scaled_damage(base, charge, false);
        let kind = if smash {
            damage += smash_damage(&weapon, fall, context);
            DamageKind::MaceSmash
        } else {
            weapon::damage_kind(&weapon, DamageKind::PlayerAttack)
        };
        if critical {
            damage *= 1.5;
        }
        damage += bonus * charge;
        if damage <= 0.0 {
            return;
        }
        if sprint {
            self.entity_sound_from("minecraft:entity.player.attack.knockback", pos, 1.0, 1.0, 7);
        }
        let knockback = f64::from(enchantments::modify(
            &weapon,
            MAIN,
            ValueKind::Knockback,
            self.players[index].combat_attribute("minecraft:attack_knockback", || 0.) as f32,
            context,
            None,
        )) * 0.5
            + if sprint { 0.5 } else { 0.0 };
        self.swing(index, Hand::Main);
        let health = target.health(self);
        let extra = if whole { knockback } else { 0. };
        if !self.melee_hit(
            index,
            target,
            part,
            kind,
            damage,
            Knockback::Direct(extra),
            &weapon,
        ) {
            self.dull_thud(pos);
            return;
        }
        if knockback > 0.0 {
            let [x, _, z] = &mut self.players[index].motion.velocity;
            *x *= 0.6;
            *z *= 0.6;
            self.set_sprinting(index, false);
        }
        let sound = if critical {
            "minecraft:entity.player.attack.crit"
        } else if sweep {
            "minecraft:entity.player.attack.sweep"
        } else if full {
            "minecraft:entity.player.attack.strong"
        } else {
            "minecraft:entity.player.attack.weak"
        };
        self.entity_sound_from(sound, pos, 1.0, 1.0, 7);
        if sweep {
            let ratio =
                self.players[index].combat_attribute("minecraft:sweeping_damage_ratio", || {
                    enchantments::attribute_value(
                        &weapon,
                        MAIN,
                        "minecraft:sweeping_damage_ratio",
                        0.0,
                    )
                });
            let sweep_base = 1.0 + ratio as f32 * scaled_damage(base, charge, false);
            let area = inflate(bounds, [1.0, 0.25, 1.0]);
            for other in self.nearby(index, area) {
                if other == target
                    || distance_squared(pos, other.position(self)) >= 9.0
                    || matches!(other, Living::Player(i) if self.team_protects(&self.players[index], &self.players[i]))
                {
                    continue;
                }
                let context = other.melee_context(self);
                let collateral = charge
                    * enchantments::modify(
                        &weapon,
                        MAIN,
                        ValueKind::Damage,
                        sweep_base,
                        context,
                        None,
                    );
                if self.melee_hit(index, other, 0, kind, collateral, Knockback::Sweep, &weapon) {
                    self.melee_thorns(index, other);
                    self.weapon_effects(other, &weapon, other.melee_context(self), true);
                }
            }
            self.attack_particles(
                "minecraft:sweep_attack",
                [pos[0] + facing[0], pos[1] + 0.9, pos[2] + facing[1]],
                [facing[0] as f32, 0., facing[1] as f32],
                0,
            );
        }
        let id = target.id(self);
        for (show, action) in [
            (critical, play::EntityAnimation::CriticalHit),
            (bonus > 0.0, play::EntityAnimation::MagicCriticalHit),
        ] {
            if show {
                let body = encode(&play::Animate {
                    entity_id: id,
                    action,
                });
                for viewer in &self.players {
                    if viewer.entity_id != id
                        && (matches!(target, Living::Player(_)) || viewer.tracking.contains(&id))
                    {
                        viewer.send_bytes(body.clone());
                    }
                }
            }
        }
        if smash {
            self.smash(Living::Player(index), target, bounds, fall);
        }
        // The enchantment includes its lower bound. The smash itself needs
        // a longer fall and has already reset the distance by this point.
        if !self.players[index].flying {
            self.wind_burst(&weapon, pos, fall);
        }
        self.after_attack(index, target, whole, &weapon, health, Hand::Main);
    }

    pub(super) fn nearby(&self, index: usize, area: Aabb) -> SmallVec<[Living; 8]> {
        let mut targets = SmallVec::new();
        for (other, player) in self.players.iter().enumerate() {
            if other != index
                && player.game_mode != GameMode::Spectator
                && !player.vitals.is_dead()
                && intersects(&area, &player.hitbox())
            {
                targets.push(Living::Player(other));
            }
        }
        self.entities.visit_sections(&area, |slot| {
            if slot.is_mob() {
                let mob = self.entities.mob(slot);
                if mob.health > 0.0 && intersects(&area, &mob.bbox()) {
                    targets.push(Living::Mob(slot));
                }
            } else if slot.pool() == crate::entity::STANDS
                && !self.entities.intangible(slot)
                && self
                    .entities
                    .bounds(slot)
                    .is_some_and(|bounds| intersects(&area, &bounds))
            {
                targets.push(Living::Stand(slot));
            }
        });
        targets
    }

    #[expect(clippy::too_many_arguments)]
    fn melee_hit(
        &mut self,
        index: usize,
        target: Living,
        part: u8,
        kind: DamageKind,
        damage: f32,
        knockback: Knockback,
        weapon: &ItemStack,
    ) -> bool {
        let player = &self.players[index];
        let mut hit = HitSource::melee(Some((player.entity_id, player.position)));
        hit.part = part;
        hit.melee_knockback = match knockback {
            Knockback::Direct(extra) => extra,
            Knockback::Sweep => 0.4,
            Knockback::None => 0.,
        };
        hit.direct_melee = matches!(knockback, Knockback::Direct(_));
        hit.thrust = Some(player.forward());
        self.apply_melee_hit(target, kind, damage, hit, weapon)
    }

    // The main target retaliates after the swing, including its sweep.
    fn melee_thorns(&mut self, index: usize, target: Living) {
        match target {
            Living::Stand(slot) => self.stand_thorns(slot, index),
            Living::Player(i) => self.player_thorns(i, self.players[index].entity_id),
            Living::Mob(slot) => self.mob_thorns(slot, index, target.melee_context(self)),
        }
    }

    pub(super) fn apply_melee_hit<'a>(
        &mut self,
        target: Living,
        kind: DamageKind,
        damage: f32,
        mut hit: HitSource<'a>,
        weapon: &'a ItemStack,
    ) -> bool {
        hit.melee_weapon = Some(weapon);
        // Even a finite kinetic multiplier can overflow when scaled by speed.
        // Reject that hit before armour wear or a zero resistance factor sees it.
        if !damage.is_finite() {
            return false;
        }
        match target {
            Living::Player(i) => self.hurt_with_source(i, kind, damage, hit),
            Living::Mob(slot) => {
                let looting = loot::enchantment_level(weapon, "minecraft:looting");
                if !self.damage_mob_from(slot, damage, kind.registry_name(), hit, looting, false) {
                    return false;
                }
                if hit.melee_knockback > 0.
                    && let Some(facing) = hit.thrust
                {
                    let strength = hit.melee_knockback * target.resistance_scale(self);
                    // When damage supplies no impulse, this is the whole
                    // blow along the thrust, not a second, weaker push.
                    let primary = kind.has(tags::damage_type::NO_KNOCKBACK);
                    let blow = Blow {
                        source: HitSource {
                            direction: Some(facing),
                            ..hit
                        },
                        damage,
                        extra: if primary { 0. } else { hit.melee_knockback },
                    };
                    if strength > 0. && !self.launch_mob(slot, &blow) {
                        self.entities
                            .mob_mut(slot)
                            .knockback(facing, strength, &mut self.rng);
                    }
                }
                true
            }
            Living::Stand(slot) => {
                if !self.damage_stand(slot, damage, kind, hit) {
                    return false;
                }
                if let Some(facing) = hit.thrust {
                    let strength = hit.melee_knockback * target.resistance_scale(self);
                    self.entities.stand_mut(slot).knockback(facing, strength);
                }
                true
            }
        }
    }

    pub(super) fn weapon_effects(
        &mut self,
        target: Living,
        weapon: &ItemStack,
        context: Context,
        whole: bool,
    ) {
        let flame = (enchantments::burn_seconds(weapon, context) * 20.0) as i16;
        // A dying mob still shows its fire flag while it falls.
        if whole && flame > 0 {
            match target {
                Living::Mob(slot) => self.entities.mob_mut(slot).ignite(flame),
                Living::Player(i) if target.health(self) > 0. => self.set_player_alight(i, flame),
                Living::Stand(slot) if self.entities.stand(slot).health > 0. => {
                    self.entities.stand_mut(slot).ignite(flame)
                }
                _ => {}
            }
        }
        for effect in enchantments::inflicted(weapon, context, &mut self.rng) {
            self.add_effect(target, effect);
        }
    }

    fn after_attack(
        &mut self,
        index: usize,
        target: Living,
        whole: bool,
        weapon: &ItemStack,
        previous: f32,
        hand: Hand,
    ) {
        self.melee_thorns(index, target);
        self.weapon_effects(target, weapon, target.melee_context(self), whole);
        let wear = weapon.item().melee().durability;
        let slot = super::bows::hand_slot(&self.players[index], hand);
        if wear > 0 && self.players[index].inventory.slot(slot).item() == weapon.item() {
            self.players[index].statistics.used(weapon.item());
            self.damage_held_item(index, hand == Hand::Off, u16::from(wear));
        }
        self.players[index].add_exhaustion(0.1);
        if !whole {
            return;
        }
        let loss = previous - target.health(self);
        self.players[index]
            .statistics
            .damage(glowberry_data::custom_stat::DAMAGE_DEALT, loss);
        if loss > 2.0 {
            let mut pos = target.position(self);
            let bounds = target.bounds(self);
            pos[1] += (bounds.max[1] - bounds.min[1]) * 0.5;
            self.attack_particles(
                "minecraft:damage_indicator",
                pos,
                [0.1; 3],
                (loss * 0.5) as i32,
            );
        }
    }

    fn attack_particles(&self, name: &str, pos: [f64; 3], delta: [f32; 3], count: i32) {
        let speed = if count == 0 { 0.0 } else { 0.2 };
        self.send_particles(name, pos, delta, speed, count);
    }

    pub(super) fn send_particles(
        &self,
        name: &str,
        pos: [f64; 3],
        delta: [f32; 3],
        speed: f32,
        count: i32,
    ) {
        let id = StaticRegistry::get("minecraft:particle_type")
            .and_then(|r| r.id_of(name))
            .expect("attack particle");
        let body = encode(&play::LevelParticles {
            particle_id: id as i32,
            override_limiter: false,
            always_show: false,
            uniform: false,
            position: pos,
            delta,
            speed,
            count,
        });
        for player in &self.players {
            if distance_squared(pos, player.position) < 1024.0 {
                player.send_bytes(body.clone());
            }
        }
    }

    pub(super) fn wind_burst(&mut self, weapon: &ItemStack, pos: [f64; 3], fall: f32) {
        for (level, effect) in enchantments::effects(weapon, MAIN) {
            if let Action::WindBurst {
                min_fall,
                radius,
                knockback,
            } = effect.action
                && fall >= min_fall
            {
                self.explode(Explosion {
                    centre: pos,
                    power: radius.value(level).clamp(0., MAX_BLAST),
                    fire: false,
                    interaction: Interaction::WindBurst(knockback.value(level).clamp(-256., 256.)),
                    source: None,
                });
            }
        }
    }

    pub(super) fn smash(&mut self, attacker: Living, target: Living, bounds: Aabb, fall: f32) {
        let heavy = fall > 5.0;
        let sound = if !target.grounded(self) {
            "minecraft:item.mace.smash_air"
        } else if heavy {
            "minecraft:item.mace.smash_ground_heavy"
        } else {
            "minecraft:item.mace.smash_ground"
        };
        let index = match attacker {
            Living::Player(index) => {
                let player = &mut self.players[index];
                player.vitals.fall_distance = 0.0;
                player.wind_origin = Some(super::survival::WindOrigin::Smash(player.position[1]));
                player.wind_grace = 40;
                player.set_motion([0., 0.01, 0.]);
                index
            }
            Living::Mob(slot) => {
                let mob = self.entities.mob_mut(slot);
                mob.fall = 0.;
                mob.vel[1] = 0.01;
                mob.sync.mark_urgent();
                usize::MAX
            }
            Living::Stand(_) => unreachable!(),
        };
        let centre = super::projectiles::foot(&bounds);
        self.entity_sound_from(sound, centre, 1.0, 1.0, 7);
        let mut pos = crate::entity::mob::block_at(centre);
        pos.y -= 1;
        self.apply_effects([crate::block::Effect::Event {
            except: None,
            event: glowberry_protocol::packets::block::LevelEvent {
                event: 2013,
                pos,
                data: 750,
                global: false,
            },
        }]);
        for other in self.nearby(index, inflate(bounds, [3.5; 3])) {
            if other == target
                || other == attacker
                || matches!((attacker, other), (Living::Player(a), Living::Player(i)) if self.team_protects(&self.players[a], &self.players[i]))
            {
                continue;
            }
            let pos = other.position(self);
            let distance = distance_squared(pos, centre).sqrt();
            if distance >= 3.5 || distance < 1.0e-6 {
                continue;
            }
            let force =
                (3.5 - distance) * if heavy { 1.4 } else { 0.7 } * other.resistance_scale(self);
            if force <= 0.0 {
                continue;
            }
            let impulse = [
                (pos[0] - centre[0]) * force / distance,
                0.7,
                (pos[2] - centre[2]) * force / distance,
            ];
            match other {
                Living::Player(i) => self.players[i].set_motion(impulse),
                Living::Mob(slot) => {
                    let mob = self.entities.mob_mut(slot);
                    for (v, dv) in mob.vel.iter_mut().zip(impulse) {
                        *v += dv;
                    }
                    mob.sync.mark_urgent();
                }
                Living::Stand(slot) => self.entities.stand_mut(slot).push(impulse),
            }
        }
    }

    pub(super) fn bundle_sound(&mut self, index: usize, sound: &str) {
        let pos = self.players[index].position;
        let pitch = 0.8 + self.rng.next_f32() * 0.4;
        if sound == "minecraft:item.bundle.drop_contents" {
            self.entity_sound_from(sound, pos.map(|x| x.floor() + 0.5), 0.8, pitch, 7);
        } else {
            self.player_sound_except(index, sound, 0.8, pitch);
        }
    }

    pub(super) fn combat_sound_except(&mut self, index: usize, sound: &str) {
        self.player_sound_except(index, sound, 1., 1.);
    }

    fn player_sound_except(&mut self, index: usize, sound: &str, volume: f32, pitch: f32) {
        let pos = self.players[index].position;
        let Some(sound) = SoundEventId::from_name(sound) else {
            return;
        };
        self.broadcast_entity_sound(pos, 16., Some(index), |seed| {
            encode(&Sound {
                sound,
                source: 7,
                position: pos,
                volume,
                pitch,
                seed,
            })
        });
    }
}

pub(super) fn smashes(weapon: &ItemStack, fall: f32) -> bool {
    fall > 1.5 && tags::item::ENCHANTABLE_MACE.contains(weapon.item().0)
}

pub(super) fn smash_damage(weapon: &ItemStack, fall: f32, context: Context) -> f32 {
    let density = enchantments::modify(weapon, MAIN, ValueKind::SmashDamage, 0.0, context, None);
    fall.min(3.0) * 4.0
        + (fall - 3.0).clamp(0.0, 5.0) * 2.0
        + (fall - 8.0).max(0.0)
        + density * fall
}

fn attack_damage(player: &Player, weapon: &ItemStack) -> f32 {
    let usual = || {
        let weapon = melee_attribute(
            weapon,
            "minecraft:attack_damage",
            1.0,
            weapon.item().melee().damage,
            2048.0,
        );
        f64::from((weapon + player.effects.attack_modifier()).max(0.0))
    };
    player.combat_attribute("minecraft:attack_damage", usual) as f32
}

fn inflate(mut bounds: Aabb, margin: [f64; 3]) -> Aabb {
    for (axis, extra) in margin.into_iter().enumerate() {
        bounds.min[axis] -= extra;
        bounds.max[axis] += extra;
    }
    bounds
}
