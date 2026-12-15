//! Orbit above the highest visible player between dives. The two low bytes
//! count down to the next dive. A cat interrupts even a dive in progress.
use super::{Game, Slot, distance_squared, hostile::attackable};
use crate::game::{effects::Living, ray::Ray};
use glowberry_data::EntityTypeId;

impl Game {
    pub(super) fn fly_phantom(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.no_ai || mob.health <= 0. {
            return;
        }
        let pos = mob.pos;
        let previous = u16::from_ne_bytes([mob.state[0], mob.state[1]]);
        let mut wait = previous.saturating_sub(1);
        let mut target = self.players.iter().position(|p| {
            p.entity_id == mob.goal_target
                && attackable(p)
                && distance_squared(p.position, pos) < 4096.
        });
        if target.is_none() && wait == 0 && mob.ticks.is_multiple_of(60) {
            let mut search = mob.bbox();
            for (axis, margin) in [16., 64., 16.].into_iter().enumerate() {
                search.min[axis] -= margin;
                search.max[axis] += margin;
            }
            target = self
                .players
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    attackable(p)
                        && crate::entity::intersects(&search, &p.hitbox())
                        && !Ray::between(pos, p.actor().eye_position()).hits_collision(&self.world)
                })
                .max_by(|(_, a), (_, b)| a.position[1].total_cmp(&b.position[1]))
                .map(|(i, _)| i);
            wait = 10;
        }
        let angle = (f64::from(mob.ticks) + f64::from(mob.id)) * 0.04;
        let mut goal = [pos[0] + angle.cos() * 6., pos[1], pos[2] + angle.sin() * 6.];
        let mut hit = None;
        if let Some(index) = target {
            let player = &self.players[index];
            let [x, y, z] = player.position;
            if wait == 0 {
                let scared = EntityTypeId::from_name("minecraft:cat")
                    .and_then(|id| self.world.mob_registry().get(id))
                    .is_some_and(|ty| {
                        self.entities.of_type(ty).any(|(_, cat)| {
                            cat.health > 0. && distance_squared(cat.pos, pos) <= 256.
                        })
                    });
                goal = [x, (y + player.hitbox().max[1]) * 0.5, z];
                if mob.hurt_ticks > 0 {
                    wait = self.rng.between(8, 11) as u16 * 20;
                } else if scared || Ray::between(pos, goal).hits_collision(&self.world) {
                    target = None;
                    wait = 60;
                } else if distance_squared(pos, goal) < 1.5 {
                    hit = Some((index, 6. + f32::from(mob.variant)));
                    wait = self.rng.between(8, 11) as u16 * 20;
                }
            }
            if wait > 0 {
                goal = [x + angle.cos() * 8., y + 20., z + angle.sin() * 8.];
            }
        }
        if previous == 1 && target.is_some() && !mob.flags.silent() {
            self.entity_sound_from("minecraft:entity.phantom.swoop", pos, 10., 1., 5);
        }
        let mob = self.entities.mob_mut(slot);
        mob.goal_target = target.map_or(0, |i| self.players[i].entity_id);
        mob.state[..2].copy_from_slice(&wait.to_ne_bytes());
        let speed = if wait == 0 && target.is_some() {
            0.75
        } else {
            0.35
        };
        let distance = distance_squared(pos, goal).sqrt().max(1.);
        for axis in 0..3 {
            mob.vel[axis] += ((goal[axis] - pos[axis]) * speed / distance - mob.vel[axis]) * 0.25;
        }
        mob.yaw = (-mob.vel[0]).atan2(mob.vel[2]).to_degrees() as f32;
        mob.head_yaw = mob.yaw;
        mob.pitch = (-mob.vel[1])
            .atan2(mob.vel[0].hypot(mob.vel[2]))
            .to_degrees() as f32;
        if let Some((index, damage)) = hit
            && self.strike_living(slot, Living::Player(index), damage)
            && !self.entities.mob(slot).flags.silent()
        {
            self.entity_sound_from("minecraft:entity.phantom.bite", pos, 1., 1., 5);
        }
    }
}
