//! Resolve a block before armour. The raised stack survives until the next
//! use tick, even if an inventory operation has already replaced that slot.
use super::*;
use crate::entity::ARROWS;
use glowberry_data::SyncedRegistry;

impl Game {
    pub(in crate::game) fn blocked(
        &mut self,
        index: usize,
        kind: DamageKind,
        damage: f32,
        source: HitSource,
    ) -> bool {
        let player = &self.players[index];
        let Some(draw) = &player.draw else {
            return false;
        };
        let Some(block) = draw.stack.item().blocking() else {
            return false;
        };
        if self.ticks.saturating_sub(draw.start) < u64::from(block.delay)
            || enchantments::damage_tag(kind.registry_name(), tags::damage_type::BYPASSES_SHIELD)
            || source
                .direct
                .and_then(|id| self.entities.by_id(id))
                .is_some_and(|slot| slot.pool() == ARROWS && self.entities.arrow(slot).pierce > 0)
        {
            return false;
        }
        let pos = player.position;
        let direction = source
            .direction
            .or_else(|| source.cause.map(|(_, at)| [pos[0] - at[0], pos[2] - at[2]]));
        let Some([x, z]) = direction else {
            return false;
        };
        let [fx, fz] = player.forward();
        if fx * x + fz * z > 1.0e-7 {
            return false;
        }
        let id = player.entity_id;
        let hand = draw.hand;
        let shield = draw.stack.item();
        let mut broken = false;
        if damage >= block.threshold && draw.still_held(player) {
            let cost = (block.base + damage * block.factor).floor() as u16;
            self.damage_held_item(index, hand == Hand::Off, cost);
            let p = &mut self.players[index];
            let slot = super::super::bows::hand_slot(p, hand);
            let held = p.inventory.slot(slot);
            broken = held.is_empty();
            if let Some(draw) = &mut p.draw {
                draw.stack = held.clone();
            }
        }

        if !broken
            && matches!(
                kind,
                DamageKind::MobAttack
                    | DamageKind::PlayerAttack
                    | DamageKind::MaceSmash
                    | DamageKind::Spear
            )
            && let Some((attacker, _)) = source.cause
        {
            let disable = if let Some(p) = self.players.iter().find(|p| p.entity_id == attacker) {
                p.inventory.main_hand().item().melee().disable_ticks
            } else if let Some(slot) = self.entities.by_id(attacker).filter(|s| s.is_mob()) {
                let mob = self.entities.mob_mut(slot);
                let disable = mob.equipment("mainhand").item().melee().disable_ticks;
                mob.knockback(
                    [mob.pos[0] - pos[0], mob.pos[2] - pos[2]],
                    0.5,
                    &mut self.rng,
                );
                disable
            } else {
                0
            };
            if disable > 0 {
                let p = &mut self.players[index];
                p.combat.disabled = disable;
                p.send(&play::Cooldown {
                    item: shield,
                    ticks: i32::from(disable),
                });
                self.cancel_bow(index);
                self.entity_sound_from(block.disabled_sound, pos, 0.8, 0.9, 7);
            }
        }

        // A full block still opens an immunity window with zero damage.
        let vitals = &mut self.players[index].vitals;
        if vitals.invulnerable_ticks <= 10 {
            vitals.invulnerable_ticks = 20;
            vitals.last_hurt = 0.0;
            if broken {
                self.broadcast_in(
                    self.dimension(),
                    &play::DamageEvent {
                        entity_id: id,
                        source_type: SyncedRegistry::get("minecraft:damage_type")
                            .unwrap()
                            .id_of(kind.registry_name())
                            .unwrap() as i32,
                        source_cause_id: source.cause.map(|(id, _)| id),
                        source_direct_id: source.direct,
                        source_position: None,
                    },
                );
            } else {
                self.entity_sound_from(block.sound, pos, 1.0, 1.0, 7);
            }
            self.combat_sound_except(index, "minecraft:entity.player.hurt");
        }
        true
    }
}
