use super::*;
use crate::{
    effects::{Effect, EffectId},
    entity::mob::vanilla::guardian::WARMUP,
    game::effects::Living,
};

impl Game {
    pub(super) fn guardian_goal(
        &mut self,
        slot: Slot,
        elder: bool,
        victim: Option<Living>,
    ) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if elder && (mob.ticks.wrapping_add(1).wrapping_add(mob.id as u32)).is_multiple_of(1200) {
            self.guardian_curse(slot);
        }
        let victim = victim?;
        let (mut target, eyes, _) = self.melee_target(victim);
        let mob = self.entities.mob(slot);
        let duration = WARMUP + if elder { 60 } else { 80 };
        if mob.state[0] >= duration
            || (!elder && distance_squared(mob.pos, target.feet) <= 9.)
            || !hostile::sees(mob, eyes, &self.world)
        {
            let mob = self.entities.mob_mut(slot);
            mob.sync.dirty |= mob.state[0] >= WARMUP;
            mob.goal_target = 0;
            mob.state[0] = 0;
            return None;
        }
        target.pursuit = Some(Pursuit::Hold);
        let mob = self.entities.mob_mut(slot);
        let [x, y, z] = mob.pos;
        let dx = eyes[0] - x;
        let dy = eyes[1] - (y + mob.dimensions()[2]);
        let dz = eyes[2] - z;
        let yaw = crate::entity::mob::heading(dx, dz);
        mob.yaw = yaw;
        mob.head_yaw = yaw;
        mob.pitch = (-dy.atan2(dx.hypot(dz)).to_degrees() as f32).clamp(-40., 40.);
        mob.state[0] += 1;
        let id = mob.id;
        if mob.state[0] == WARMUP {
            mob.sync.dirty = true;
            if !mob.flags.silent() {
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 21,
                    }),
                );
            }
        } else if mob.state[0] == duration {
            // Both hits pass through the same damage cooldown.
            let source = Some((id, mob.pos));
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
            if self.add_effect_from(
                Living::Player(index),
                Effect::new(fatigue, 6000, 2, true),
                Some(id),
            ) {
                self.players[index].send(&play::GameEvent {
                    kind: play::GameEventKind::ElderGuardian,
                    param: if silent { 0. } else { 1. },
                });
            }
        }
    }
}
