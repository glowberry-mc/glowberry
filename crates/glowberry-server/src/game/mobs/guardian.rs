use super::*;
use crate::{
    effects::{Effect, EffectId},
    entity::mob::vanilla::guardian::{self, WARMUP},
    game::effects::Living,
};

impl Game {
    pub(super) fn guardian_goal(
        &mut self,
        slot: Slot,
        elder: bool,
        victim: Option<Living>,
        update: bool,
    ) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if elder && (mob.ticks.wrapping_add(1).wrapping_add(mob.id as u32)).is_multiple_of(1200) {
            self.guardian_curse(slot);
        }
        let active = guardian::charge(self.entities.mob(slot)) > 0;
        let stop = |mob: &mut Mob| {
            guardian::set_charge(mob, 0);
            guardian::set_beam_id(mob, 0);
            mob.goal_target = 0;
            guardian::trigger_stroll(mob);
        };
        if active {
            if update {
                let keep = victim.is_some_and(|v| {
                    let (target, _, _) = self.melee_target(v);
                    elder || distance_squared(self.entities.mob(slot).pos, target.feet) > 9.
                });
                if !keep {
                    stop(self.entities.mob_mut(slot));
                    return None;
                }
            }
        } else {
            if !update {
                return None;
            }
            let v = victim?;
            let (target, _, _) = self.melee_target(v);
            if !elder && distance_squared(self.entities.mob(slot).pos, target.feet) <= 9. {
                self.entities.mob_mut(slot).goal_target = 0;
                return None;
            }
        }

        let Some(victim) = victim else {
            // Target was dropped on an earlier tick; stay still and keep the
            // beam showing until the next goal update stops the attack.
            let pos = self.entities.mob(slot).pos;
            return Some(Target {
                feet: pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        };
        let (mut target, eyes, _) = self.melee_target(victim);
        target.pursuit = Some(Pursuit::Hold);
        let mob = self.entities.mob(slot);
        if !hostile::sees(mob, eyes, &self.world) {
            self.entities.mob_mut(slot).goal_target = 0;
            return Some(target);
        }
        let duration = WARMUP + if elder { 60 } else { 80 };
        let mob = self.entities.mob_mut(slot);
        let [x, y, z] = mob.pos;
        let dx = eyes[0] - x;
        let dy = eyes[1] - (y + mob.dimensions()[2]);
        let dz = eyes[2] - z;
        let yaw = crate::entity::mob::heading(dx, dz);
        mob.yaw = yaw;
        mob.head_yaw = yaw;
        mob.pitch = (-dy.atan2(dx.hypot(dz)).to_degrees() as f32).clamp(-40., 40.);
        let charge = guardian::charge(mob);
        if charge >= duration {
            mob.goal_target = 0;
            return Some(target);
        }
        let charge = charge + 1;
        guardian::set_charge(mob, charge);
        let id = mob.id;
        let victim_id = match victim {
            Living::Player(index) => self.players[index].entity_id,
            Living::Mob(other) => self.entities.mob(other).id,
        };
        if charge == WARMUP {
            let mob = self.entities.mob_mut(slot);
            guardian::set_beam_id(mob, victim_id);
            if !mob.flags.silent() {
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 21,
                    }),
                );
            }
        } else if charge == duration {
            // Both hits pass through the same damage cooldown.
            let source = Some((id, self.entities.mob(slot).pos));
            let magic = 1.
                + if elder { 2. } else { 0. }
                + if self.world.difficulty() == glowberry_anvil::Difficulty::Hard {
                    2.
                } else {
                    0.
                };
            let name = "minecraft:indirect_magic";
            match victim {
                Living::Player(index) => {
                    self.hurt_from(index, DamageKind::named(name).unwrap(), magic, source);
                }
                Living::Mob(other) => {
                    self.damage_mob(other, magic, name, source, 0, false);
                }
            }
            self.strike_living(slot, victim, if elder { 8. } else { 6. });
            self.entities.mob_mut(slot).goal_target = 0;
        }
        Some(target)
    }

    fn guardian_curse(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
        let fatigue = EffectId::named("minecraft:mining_fatigue").unwrap();
        for index in 0..self.players.len() {
            let player = &self.players[index];
            if !hostile::attackable(player)
                || distance_squared(pos, player.position) >= 2500.
                || player.effects.iter().any(|effect| {
                    effect.id == fatigue
                        && effect.amplifier >= 2
                        && (effect.duration < 0 || effect.duration >= 1200)
                })
            {
                continue;
            }
            self.add_effect_from(
                Living::Player(index),
                Effect::new(fatigue, 6000, 2, true),
                Some(id),
            );
            self.players[index].send(&play::GameEvent {
                kind: play::GameEventKind::ElderGuardian,
                param: if silent { 0. } else { 1. },
            });
        }
    }
}
