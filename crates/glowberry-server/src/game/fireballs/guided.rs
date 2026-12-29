//! A bullet aims along one axis at a time. Its course accelerates ahead of
//! its actual motion, so even a right angle becomes a sweeping turn.
use super::*;
use crate::{
    block::{DirectionExt, relative},
    effects::{Effect, EffectId},
    entity::{
        fireball::Guidance,
        mob::{block_at, vanilla::shulker::FACES},
    },
};
use glowberry_anvil::Difficulty;

fn axis(side: u8) -> usize {
    [1, 2, 0][usize::from(side / 2)]
}

impl Game {
    pub(in crate::game) fn fire_guided(
        &mut self,
        owner: (i32, u128),
        from: [f64; 3],
        target: u128,
        normal: u8,
    ) {
        let mut ball = Fireball::new(crate::host::uuid().as_u128(), from, [0.; 3]);
        ball.payload = fireball::Payload::Guided(Box::new(Guidance {
            target,
            ..Default::default()
        }));
        let slot = self.release(owner, ball);
        if let Some(to) = self.destination(target) {
            self.change_course(slot, to, Some(normal));
        }
    }

    fn destination(&self, uuid: u128) -> Option<[f64; 3]> {
        let body = if let Some(player) = self.players.iter().find(|p| p.uuid.as_u128() == uuid) {
            if player.game_mode == GameMode::Spectator || player.vitals.is_dead() {
                return None;
            }
            player.hitbox()
        } else {
            let mob = self.entities.mob(self.entities.find_mob_by_uuid(uuid)?);
            if mob.health <= 0. {
                return None;
            }
            mob.bbox()
        };
        Some(std::array::from_fn(|i| (body.min[i] + body.max[i]) * 0.5))
    }

    fn change_course(&mut self, slot: Slot, to: [f64; 3], avoid: Option<u8>) {
        let ball = self.entities.fireball_mut(slot);
        let at = block_at(ball.pos);
        let dest = to.map(|v| v.floor() + 0.5);
        let difference = std::array::from_fn(|i| dest[i] - ball.pos[i]);
        let distance = length_squared(difference).sqrt();
        let fireball::Payload::Guided(guide) = &mut ball.payload else {
            unreachable!()
        };
        guide.remaining = 10 * (1 + self.rng.below(5) as i32);
        if distance < 2. {
            guide.direction = None;
            guide.course = difference.map(|d| 0.15 * d / distance.max(1e-9));
            return;
        }
        let mut candidates = [0; 6];
        let mut count = 0;
        let clear = |d: u8| {
            self.world
                .block(relative(at, FACES[usize::from(d)]))
                .data()
                .is_air()
        };
        for d in 0..6u8 {
            let i = axis(d);
            let forward = if d % 2 == 0 { -1. } else { 1. };
            if Some(d / 2) != avoid
                && (dest[i] - (ball.pos[i].floor() + 0.5)) * forward > 0.
                && clear(d)
            {
                candidates[count] = d;
                count += 1;
            }
        }
        let side = if count == 0 {
            let mut fallback = self.rng.below(6) as u8;
            for _ in 0..5 {
                if clear(fallback) {
                    break;
                }
                fallback = self.rng.below(6) as u8;
            }
            fallback
        } else {
            candidates[self.rng.below(count as u32) as usize]
        };
        guide.direction = Some(side);
        guide.course = FACES[usize::from(side)].step().map(|v| 0.15 * f64::from(v));
    }

    pub(super) fn steer_guided(&mut self, slot: Slot) {
        let shot = self.entities.fireball(slot);
        let fireball::Payload::Guided(guide) = &shot.payload else {
            unreachable!()
        };
        let target = (guide.target != 0)
            .then(|| self.destination(guide.target))
            .flatten();
        let shot = self.entities.fireball_mut(slot);
        if self.world.difficulty() == Difficulty::Peaceful {
            shot.removed = true;
            return;
        }
        shot.flight_ticks = shot.flight_ticks.saturating_add(1);
        let fireball::Payload::Guided(guide) = &mut shot.payload else {
            unreachable!()
        };
        if let Some(to) = target {
            for (velocity, aim) in shot.velocity.iter_mut().zip(&mut guide.course) {
                *aim = (*aim * 1.025).clamp(-1., 1.);
                *velocity += (*aim - *velocity) * 0.2;
            }
            let next = std::array::from_fn(|i| shot.pos[i] + shot.velocity[i]);
            let side = guide.direction;
            // A saved zero has no timer, but an obstacle can still turn the shot.
            let timed = guide.remaining > 0;
            if timed {
                guide.remaining -= 1;
            }
            if timed && guide.remaining == 0
                || side.is_some_and(|d| {
                    next[axis(d)].floor() == to[axis(d)].floor()
                        || !self
                            .world
                            .block(relative(block_at(next), FACES[usize::from(d)]))
                            .data()
                            .collision
                            .boxes()
                            .is_empty()
                })
            {
                self.change_course(slot, to, side.map(|d| d / 2));
            }
        } else if !shot.no_gravity {
            shot.velocity[1] -= 0.04;
        }
    }

    /// Portal trips use the incoming angles before the shot turns.
    pub(in crate::game) fn turn_guided(&mut self, slot: Slot) {
        let shot = self.entities.fireball_mut(slot);
        let [mut yaw, mut pitch] = projectile::angles(shot.velocity);
        // A vertical bullet faces east. Its measured pitch stays just
        // below the quadrant boundary even on a straight descent.
        if shot.velocity[0] == 0. && shot.velocity[2] == 0. {
            yaw = 90.;
            pitch = pitch.clamp(-89.999985, 89.999985);
        }
        for (angle, target) in shot.rotation.iter_mut().zip([yaw, -pitch]) {
            // Adding 180 before wrapping loses the last step towards a cardinal heading.
            *angle += crate::game::commands::wrap_degrees(target - *angle) * 0.5;
        }
    }

    pub(in crate::game) fn break_guided(&mut self, slot: Slot, attacked: bool) {
        let shot = self.entities.fireball_mut(slot);
        shot.removed = true;
        let pos = shot.pos;
        if attacked {
            self.entity_sound_from("minecraft:entity.shulker_bullet.hurt", pos, 1., 1., 5);
            self.send_particles("minecraft:crit", pos, [0.2; 3], 0., 15);
        } else {
            self.send_particles("minecraft:explosion", pos, [0.2; 3], 0., 2);
            self.entity_sound_from("minecraft:entity.shulker_bullet.hit", pos, 1., 1., 5);
        }
    }

    pub(super) fn guided_hit(&mut self, slot: Slot, victim: Living, part: u8) {
        let shot = self.entities.fireball(slot);
        let cause = self.fireball_shooter(shot.owner);
        let source = HitSource {
            cause,
            direct: Some(shot.id),
            part,
            direction: Some([shot.velocity[0], shot.velocity[2]]),
            position: Some(shot.pos),
            ..Default::default()
        };
        let kind = DamageKind::named("minecraft:mob_projectile").unwrap();
        let hurt = match victim {
            Living::Mob(s) => self.damage_mob_from(s, 4., kind.registry_name(), source, 0, false),
            Living::Player(i) => self.hurt_with_source(i, kind, 4., source),
            Living::Stand(s) => self.damage_stand(s, 4., kind, source),
        };
        if hurt {
            self.add_effect_from(
                victim,
                Effect::new(
                    EffectId::named("minecraft:levitation").unwrap(),
                    200,
                    0,
                    true,
                ),
                cause.map(|(id, _)| id),
            );
        }
    }
}
