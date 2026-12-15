use super::*;
use crate::entity::{
    Fangs,
    mob::{
        hostile::Hostile,
        vanilla::illager::{self, Role},
    },
};
use crate::game::{effects::Living, ray::Ray};
use glowberry_nbt::Tag;
use std::f64::consts::{PI, TAU};

impl Game {
    pub(super) fn raider_goal(
        &mut self,
        slot: Slot,
        victim: Option<Living>,
        hostile: &Hostile,
    ) -> Option<Target> {
        let attack = self.entities.mob(slot).ty.hooks.attack?;
        if attack == AttackGoal::Raider(Role::Ravager) && self.ravager_busy(slot) {
            return Some(Target {
                feet: self.entities.mob(slot).pos,
                eyes: None,
                pursuit: Some(Pursuit::Hold),
            });
        }
        if attack == AttackGoal::Witch {
            return self.witch_goal(slot, victim);
        }
        if attack == AttackGoal::Raider(Role::Evoker) {
            return self.evoker_goal(slot, victim);
        }
        if attack == AttackGoal::Vex {
            return self.vex_goal(slot, victim);
        }
        let mob = self.entities.mob(slot);
        let Some(victim) = victim else {
            self.entities.mob_mut(slot).set_aggressive(false);
            return self.patrol_goal(slot);
        };
        let (mut target, eyes, _) = self.melee_target(victim);
        if let Some(ranged) = &hostile.ranged
            && let Some(hand) = ranged.hand(mob)
        {
            let [x, y, z] = mob.pos;
            let visible =
                !Ray::between([x, y + mob.dimensions()[2], z], eyes).hits_collision(&self.world);
            target.pursuit = None;
            return Some(self.ranged_goal(slot, victim, ranged, hand, visible, target));
        }
        let melee = hostile.melee.as_ref()?;
        Some(self.melee_goal(slot, victim, melee, mob.goals.hostile(), None))
    }

    pub(super) fn tick_vex_life(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let ticks = illager::life(mob);
        if ticks == 0 || mob.health <= 0. {
            return;
        }
        mob.state[..4].copy_from_slice(&(if ticks == 1 { 20 } else { ticks - 1 }).to_ne_bytes());
        if ticks == 1 {
            self.damage_mob(slot, 1., "minecraft:starve", None, 0, false);
        }
    }

    fn vex_goal(&mut self, slot: Slot, victim: Option<Living>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let mut charging = mob.state[4] != 0;
        let mut hit = false;
        let mut target = None;
        if let Some(victim) = victim {
            let (mut look, eyes, bounds) = self.melee_target(victim);
            look.pursuit = None;
            target = Some(look);
            hit = charging && crate::entity::intersects(&mob.bbox(), &bounds);
            charging = !hit
                && (charging || (distance_squared(mob.pos, eyes) > 4. && self.rng.below(7) == 0));
        } else {
            charging = false;
        }
        let mob = self.entities.mob_mut(slot);
        mob.sync.dirty |= mob.state[4] != u8::from(charging);
        mob.state[4] = u8::from(charging);
        if let Some(look) = target
            && charging
        {
            let mut to = look.feet;
            to[1] = look.eyes.unwrap();
            let d = distance_squared(to, mob.pos).sqrt().max(0.1);
            for ((v, x), y) in mob.vel.iter_mut().zip(to).zip(mob.pos) {
                *v += (x - y) * 0.05 / d;
            }
        } else if self.rng.below(7) == 0 {
            let centre = mob
                .extra
                .as_ref()
                .and_then(|data| data.int_array("bound_pos"))
                .and_then(|a| <[i32; 3]>::try_from(a).ok())
                .map_or(mob.pos, |p| p.map(f64::from));
            for ((v, x), y) in mob.vel.iter_mut().zip(centre).zip(mob.pos) {
                *v += (x - y).clamp(-1., 1.) * 0.05 + (self.rng.next_f64() - 0.5) * 0.12;
            }
        }
        if hit && let Some(victim) = victim {
            self.strike_living(slot, victim, 4.);
        }
        target
    }

    // The cast locks movement for longer than the wind-up. The two spells
    // have independent cooldowns, so fangs can follow a summon immediately.
    fn evoker_goal(&mut self, slot: Slot, victim: Option<Living>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let (pos, owner) = (mob.pos, mob.uuid.as_u128());
        let [mut lock, mut spell, a, b, mut fangs] = mob.state;
        let mut summon = u16::from_ne_bytes([a, b]);
        summon = summon.saturating_sub(1);
        fangs = fangs.saturating_sub(1);
        lock = lock.saturating_sub(1);
        if lock == 0 {
            spell = 0;
            if victim.is_some() {
                let mut count = 0;
                if summon == 0 {
                    self.entities.visit_sections(
                        &Aabb {
                            min: pos.map(|p| p - 16.),
                            max: pos.map(|p| p + 16.),
                        },
                        |s| {
                            if s.is_mob() && self.entities.mob(s).type_id.name() == illager::VEX {
                                count += 1;
                            }
                        },
                    );
                }
                if summon == 0 && count <= self.rng.below(8) {
                    spell = 2;
                    lock = 100;
                    summon = 340;
                } else if fangs == 0 {
                    spell = 1;
                    lock = 40;
                    fangs = 100;
                }
                if spell != 0 && !mob.flags.silent() {
                    self.entity_sound(
                        if spell == 1 {
                            "minecraft:entity.evoker.prepare_attack"
                        } else {
                            "minecraft:entity.evoker.prepare_summon"
                        },
                        pos,
                        1.,
                        1.,
                    );
                }
            }
        }
        let cast = matches!((spell, lock), (1, 22) | (2, 82));
        let [a, b] = summon.to_ne_bytes();
        let mob = self.entities.mob_mut(slot);
        mob.sync.dirty |= mob.state[1] != spell;
        mob.state = [lock, spell, a, b, fangs];
        let victim = victim?;
        let (mut target, _, _) = self.melee_target(victim);
        target.pursuit = Some(Pursuit::Hold);
        if cast {
            if !self.entities.mob(slot).flags.silent() {
                self.entity_sound("minecraft:entity.evoker.cast_spell", pos, 1., 1.);
            }
            if spell == 2 {
                for _ in 0..3 {
                    let [x, y, z] = pos.map(|n| n.floor() as i32);
                    let bound = [
                        x + self.rng.below(5) as i32 - 2,
                        y + 1,
                        z + self.rng.below(5) as i32 - 2,
                    ];
                    let data = Compound::new()
                        .with("owner", Tag::int_array(saved::uuid_words(owner)))
                        .with("bound_pos", Tag::int_array(bound))
                        .with("life_ticks", 20 * (30 + self.rng.below(90) as i32));
                    let [x, y, z] = bound;
                    let _ = self.summon(
                        illager::VEX,
                        [x as f64 + 0.5, y as f64, z as f64 + 0.5],
                        data,
                    );
                }
            } else if spell == 1 {
                self.cast_fangs(owner, pos, target.feet);
            }
        }
        Some(target)
    }

    fn cast_fangs(&mut self, owner: u128, pos: [f64; 3], target: [f64; 3]) {
        let angle = (target[2] - pos[2]).atan2(target[0] - pos[0]);
        let low = pos[1].min(target[1]).floor() as i32 - 1;
        let high = pos[1].max(target[1]).floor() as i32 + 1;
        let mut place = |radius: f64, yaw: f64, warmup: i32| {
            let x = pos[0] + yaw.cos() * radius;
            let z = pos[2] + yaw.sin() * radius;
            for y in (low..=high).rev() {
                let boxes = |y| {
                    self.world
                        .block(BlockPos::new(x.floor() as i32, y, z.floor() as i32))
                        .data()
                        .collision
                        .boxes()
                };
                if !boxes(y - 1).iter().any(|b| b.max[1] == 1.) {
                    continue;
                }
                let height = boxes(y).iter().map(|b| b.max[1]).fold(0., f64::max);
                self.entities.add_fangs(Fangs {
                    id: self.next_entity_id,
                    uuid: crate::host::uuid().as_u128(),
                    pos: [x, y as f64 + height, z],
                    yaw: yaw.to_degrees() as f32,
                    owner,
                    warmup,
                    saved: Default::default(),
                });
                self.next_entity_id += 1;
                break;
            }
        };
        if distance_squared(pos, target) < 9. {
            for i in 0..5 {
                place(1.5, angle + TAU * i as f64 / 5., 0);
            }
            for i in 0..8 {
                place(2.5, angle + TAU * i as f64 / 8. + PI * 0.4, 3);
            }
        } else {
            for i in 0..16 {
                place(1.25 * f64::from(i + 1), angle, i);
            }
        }
    }

    pub(super) fn tick_fangs(&mut self, slot: Slot) {
        let f = self.entities.fangs_mut(slot);
        f.warmup = f.warmup.saturating_sub(1);
        let id = f.id;
        if f.warmup == -1 {
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 4,
                }),
            );
        } else if f.warmup == -8 {
            let [x, y, z] = f.pos;
            let owner = f.owner;
            let source = HitSource {
                direct: Some(id),
                cause: self
                    .entities
                    .find_mob_by_uuid(owner)
                    .map(|s| (self.entities.mob(s).id, self.entities.mob(s).pos)),
                ..Default::default()
            };
            for (victim, _, _) in self.living_targets(Aabb {
                min: [x - 0.6, y, z - 0.6],
                max: [x + 0.6, y + 0.8, z + 0.6],
            }) {
                if let Living::Mob(s) = victim
                    && matches!(
                        self.entities.mob(s).ty.hooks.attack,
                        Some(AttackGoal::Raider(_) | AttackGoal::Vex)
                    )
                {
                    continue;
                }
                self.magic_damage(victim, 6., source);
            }
        }
    }

    pub(in crate::game) fn ravager_blocked(&mut self, id: i32) {
        let Some(s) = self.entities.by_id(id).filter(|s| s.is_mob()) else {
            return;
        };
        let mob = self.entities.mob_mut(s);
        if mob.ty.hooks.attack == Some(AttackGoal::Raider(Role::Ravager)) && self.rng.below(2) == 0
        {
            mob.state[1] = 40;
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 39,
                }),
            );
        }
    }

    fn ravager_busy(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        let [attack, stun, roar, ..] = mob.state;
        mob.state[0] = attack.saturating_sub(1);
        mob.state[1] = stun.saturating_sub(1);
        mob.state[2] = if stun == 1 {
            20
        } else {
            roar.saturating_sub(1)
        };
        let (id, pos) = (mob.id, mob.pos);
        if stun == 1 && !mob.flags.silent() {
            self.entity_sound("minecraft:entity.ravager.roar", pos, 1., 1.);
        }
        if roar == 11 {
            let bounds = self.entities.mob(slot).bbox();
            for (victim, at, _) in self.living_targets(Aabb {
                min: bounds.min.map(|p| p - 4.),
                max: bounds.max.map(|p| p + 4.),
            }) {
                let dx = at[0] - pos[0];
                let dz = at[2] - pos[2];
                let scale = 4. / (dx * dx + dz * dz).max(0.001);
                let push = [dx * scale, 0.2, dz * scale];
                match victim {
                    Living::Player(i) if super::hostile::attackable(&self.players[i]) => {
                        self.hurt_from(i, DamageKind::MobAttack, 6., Some((id, pos)));
                        self.players[i].add_motion(push);
                    }
                    Living::Mob(s) => {
                        let other = self.entities.mob_mut(s);
                        if other.ty.hooks.attack == Some(AttackGoal::Raider(Role::Ravager)) {
                            continue;
                        }
                        for (v, d) in other.vel.iter_mut().zip(push) {
                            *v += d;
                        }
                        other.sync.mark_urgent();
                        if !matches!(other.ty.hooks.attack, Some(AttackGoal::Raider(_))) {
                            self.damage_mob(
                                s,
                                6.,
                                "minecraft:mob_attack",
                                Some((id, pos)),
                                0,
                                false,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        stun > 0 || roar > 0
    }
}

pub(in crate::game) fn pair_fangs(f: &Fangs) -> Bytes {
    encode(&play::AddEntity {
        entity_id: f.id,
        uuid: uuid::Uuid::from_u128(f.uuid),
        kind: i32::from(EntityTypeId::from_name("minecraft:evoker_fangs").unwrap().0),
        position: f.pos,
        yaw: f.yaw,
        pitch: 0.,
        head_yaw: f.yaw,
        data: 0,
        velocity: [0.; 3],
    })
}

#[cfg(test)]
mod tests;
