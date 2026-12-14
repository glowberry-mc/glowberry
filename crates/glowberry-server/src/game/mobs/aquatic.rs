//! Decisions involving other entities run in the swimmer's own tick.

#[cfg(test)]
mod tests;

use super::*;
use crate::{
    effects::{Effect, EffectId},
    entity::{intersects, mob::heading},
    game::{effects::Living, ray::Ray},
};
use Species::*;

fn expanded(bounds: Aabb, distance: f64) -> Aabb {
    Aabb {
        min: bounds.min.map(|v| v - distance),
        max: bounds.max.map(|v| v + distance),
    }
}

fn swim_to(feet: [f64; 3], pursuit: Pursuit) -> Target {
    Target {
        feet,
        eyes: None,
        pursuit: Some(pursuit),
    }
}

impl Game {
    pub(super) fn swimmer_goal(
        &mut self,
        slot: Slot,
        kind: Species,
        target: Option<Target>,
    ) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if mob.health <= 0.0 {
            return None;
        }
        if kind == Glow && mob.state[1] > 0 {
            let mob = self.entities.mob_mut(slot);
            mob.state[1] -= 1;
            mob.sync.dirty = true;
        }
        if self.entities.mob(slot).no_ai {
            return None;
        }
        match kind {
            Puffer => self.inflate(slot),
            Axolotl => return self.axolotl_goal(slot, target),
            _ => {}
        }
        if let Some(size) = kind.school()
            && let Some(leader) = self.school_leader(slot, size)
        {
            return Some(leader);
        }
        let mob = self.entities.mob(slot);
        if (kind.fish() || kind == Tadpole)
            && let Some((_, near)) = self
                .players
                .iter()
                .filter(|p| hostile::attackable(p))
                .map(|p| (distance_squared(mob.pos, p.position), p.position))
                .filter(|(distance, _)| *distance < 64.)
                .min_by(|a, b| a.0.total_cmp(&b.0))
        {
            let [x, y, z] = mob.pos;
            return Some(swim_to(
                [2. * x - near[0], y, 2. * z - near[2]],
                Pursuit::Direct,
            ));
        }
        None
    }

    fn school_leader(&mut self, slot: Slot, size: u8) -> Option<Target> {
        let mob = self.entities.mob(slot);
        if mob.goal_target != 0 {
            if let Some(other) = self
                .entities
                .by_id(mob.goal_target)
                .filter(|s| s.pool() == slot.pool())
            {
                let leader = self.entities.mob(other);
                let distance = distance_squared(leader.pos, mob.pos);
                if leader.health > 0.0 && leader.goal_target == 0 && distance <= 121.0 {
                    let pursuit = if distance < 9.0 {
                        Pursuit::Hold
                    } else if Ray::between(mob.pos, leader.pos).hits_collision(&self.world) {
                        Pursuit::Walk { speed: 1.0 }
                    } else {
                        Pursuit::Direct
                    };
                    return Some(swim_to(leader.pos, pursuit));
                }
            }
            self.entities.mob_mut(slot).goal_target = 0;
            return None;
        }
        // Periodically gather loose fish, including after reloading a chunk.
        // The eight slots cover the largest vanilla school without a Vec.
        if !mob.ticks.wrapping_add(mob.id as u32).is_multiple_of(200) {
            return None;
        }
        let mut followers = 0;
        let mut loose = [None; 7];
        let mut count = 0;
        let area = expanded(mob.bbox(), 8.0);
        self.entities.visit_sections(&area, |other| {
            if slot == other || slot.pool() != other.pool() {
                return;
            }
            let fish = self.entities.mob(other);
            if fish.health <= 0.0 || !intersects(&area, &fish.bbox()) {
                return;
            }
            if fish.goal_target == mob.id {
                followers += 1;
            } else if fish.goal_target == 0
                && count < loose.len()
                && fish.id > mob.id
                && !fish.no_ai
            {
                loose[count] = Some(other);
                count += 1;
            }
        });
        let id = mob.id;
        let vacant = usize::from(size - 1).saturating_sub(followers);
        for fish in loose.into_iter().flatten().take(vacant) {
            self.entities.mob_mut(fish).goal_target = id;
        }
        None
    }

    fn inflate(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let area = expanded(mob.bbox(), 2.0);
        let mut threat = self
            .players
            .iter()
            .any(|p| hostile::attackable(p) && intersects(&area, &p.hitbox()));
        self.entities.visit_sections(&area, |other| {
            if threat || other == slot || !other.is_mob() {
                return;
            }
            let other = self.entities.mob(other);
            threat = other.health > 0.0
                && !tags::entity_type::NOT_SCARY_FOR_PUFFERFISH.contains(other.type_id.0)
                && intersects(&area, &other.bbox());
        });
        let mob = self.entities.mob_mut(slot);
        let previous = mob.state[1];
        let [_, stage, rising, falling, _] = &mut mob.state;
        if threat {
            *falling = 0;
            *rising = rising.saturating_add(1);
            if *rising >= 42 {
                *stage = 2;
            } else if *rising >= 2 {
                *stage = (*stage).max(1);
            }
        } else {
            *rising = 0;
            *falling = falling.saturating_add(1);
            if *falling >= 103 {
                *stage = 0;
            } else if *falling >= 63 {
                *stage = (*stage).min(1);
            }
        }
        if *stage != previous {
            mob.sync.dirty = true;
            let sound = if *stage > previous {
                "minecraft:entity.puffer_fish.blow_up"
            } else {
                "minecraft:entity.puffer_fish.blow_out"
            };
            if !mob.flags.silent() {
                let pos = mob.pos;
                self.entity_sound(sound, pos, 1.0, 1.0);
            }
        }
    }

    pub(super) fn sting_contacts(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let stage = mob.state[1];
        if mob.health <= 0.0 || stage == 0 {
            return;
        }
        let (pos, silent) = (mob.pos, mob.flags.silent());
        let area = expanded(mob.bbox(), 0.3);
        let mut victims = SmallVec::<[Living; 4]>::new();
        self.entities.visit_sections(&area, |other| {
            if other == slot || !other.is_mob() {
                return;
            }
            let target = self.entities.mob(other);
            if target.health > 0.0
                && !tags::entity_type::NOT_SCARY_FOR_PUFFERFISH.contains(target.type_id.0)
                && intersects(&area, &target.bbox())
            {
                victims.push(Living::Mob(other));
            }
        });
        for (i, player) in self.players.iter().enumerate() {
            if hostile::attackable(player) && hostile::melee_reach(player.hitbox(), mob.bbox(), 1.0)
            {
                victims.push(Living::Player(i));
            }
        }
        for target in victims {
            if self.strike_living(slot, target, f32::from(stage + 1)) {
                let poison = EffectId::named("minecraft:poison").unwrap();
                self.add_effect(target, Effect::new(poison, i32::from(stage) * 60, 0, true));
                if !silent {
                    self.entity_sound("minecraft:entity.puffer_fish.sting", pos, 1.0, 1.0);
                }
            }
        }
    }

    fn axolotl_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        // A kill starts the hunting memory on the following turn. While
        // playing dead the attack timer instead counts down to regeneration.
        const JUST_KILLED: u8 = u8::MAX;
        if mob.state[4] == JUST_KILLED {
            water::set_hunting_delay(mob, water::HUNTING_DELAY);
            mob.state[4] = 20;
        } else {
            let remaining = water::hunting_delay(mob).saturating_sub(1);
            water::set_hunting_delay(mob, remaining);
            mob.state[4] = mob.state[4].saturating_sub(1);
        }
        let cooldown = water::hunting_delay(mob);
        if mob.state[1] > 0 {
            mob.state[1] -= 1;
            mob.sync.dirty |= matches!(mob.state[1], 199 | 0);
            if mob.state[4] == 1 {
                let regen = EffectId::named("minecraft:regeneration").unwrap();
                self.add_effect(Living::Mob(slot), Effect::new(regen, 200, 0, true));
            }
            if water::playing_dead(self.entities.mob(slot)) {
                return None;
            }
        }
        let mob = self.entities.mob(slot);
        if mob.age < 0 || mob.goals.in_love() != 0 || target.is_some_and(|t| t.pursuit.is_some()) {
            return target;
        }
        let mut best = 64.0;
        let mut prey = None;
        self.entities
            .visit_sections(&expanded(mob.bbox(), 8.0), |other| {
                if !other.is_mob() {
                    return;
                }
                let other_mob = self.entities.mob(other);
                let id = other_mob.type_id.0;
                if other_mob.health <= 0.0
                    || !(tags::entity_type::AXOLOTL_ALWAYS_HOSTILES.contains(id)
                        || (cooldown == 0 && tags::entity_type::AXOLOTL_HUNT_TARGETS.contains(id)))
                {
                    return;
                }
                let distance = distance_squared(mob.pos, other_mob.pos);
                if distance < best
                    && physics::in_water(&self.world, other_mob.pos)
                    && !Ray::between(mob.pos, other_mob.pos).hits_collision(&self.world)
                {
                    prey = Some(other);
                    best = distance;
                }
            });
        let other = prey?;
        let other_mob = self.entities.mob(other);
        let feet = other_mob.pos;
        if hostile::melee_reach(mob.bbox(), other_mob.bbox(), 0.8) && mob.state[4] == 0 {
            let (pos, silent) = (mob.pos, mob.flags.silent());
            self.entities.mob_mut(slot).state[4] = 21;
            if self.strike_living(slot, Living::Mob(other), 2.0) {
                if !silent {
                    self.entity_sound("minecraft:entity.axolotl.attack", pos, 1.0, 1.0);
                }
                if self.entities.mob(other).health <= 0.0 {
                    self.entities.mob_mut(slot).state[4] = JUST_KILLED;
                    return None;
                }
            }
        }
        Some(swim_to(feet, Pursuit::Direct))
    }

    pub(super) fn hurt_swimmer(&mut self, slot: Slot, damage: f32, source: Option<[f64; 3]>) {
        let mob = self.entities.mob_mut(slot);
        let Some(kind) = mob.ty.hooks.swimmer else {
            return;
        };
        if kind == Glow {
            mob.state[1] = 100;
            mob.sync.dirty = true;
        }
        let Some(source) = source else {
            return;
        };
        if kind == Axolotl
            && !mob.no_ai
            && mob.health > 0.0
            && mob.state[1] == 0
            && physics::in_water(&self.world, mob.pos)
            && self.rng.below(3) == 0
            && (mob.health + damage < mob.ty.max_health / 2.0
                || (self.rng.below(3) as f32) < damage)
        {
            mob.state[1] = 200;
            // The first recovery update has a random phase within the next second.
            mob.state[4] = 3 + self.rng.below(20) as u8;
            mob.reset_navigation();
        }
        if !kind.squid() {
            return;
        }
        let glow = kind == Glow;
        let [x, y, z] = mob.pos;
        mob.yaw = heading(x - source[0], z - source[2]);
        mob.pitch = 0.0;
        let silent = mob.flags.silent();
        let sound = if glow {
            "minecraft:entity.glow_squid.squirt"
        } else {
            "minecraft:entity.squid.squirt"
        };
        let particle = if glow {
            "minecraft:glow_squid_ink"
        } else {
            "minecraft:squid_ink"
        };
        if !silent {
            self.entity_sound(sound, [x, y, z], 0.4, 1.0);
        }
        let particle_id = StaticRegistry::get("minecraft:particle_type")
            .unwrap()
            .id_of(particle)
            .unwrap() as i32;
        for _ in 0..30 {
            let body = encode(&play::LevelParticles {
                particle_id,
                override_limiter: false,
                always_show: false,
                position: [x, y + 0.5, z],
                delta: [self.rng.next_f32() - 0.5, -1.0, self.rng.next_f32() - 0.5],
                speed: 0.1 + self.rng.next_f32() * 0.2,
                count: 0,
            });
            for player in &self.players {
                if distance_squared([x, y, z], player.position) <= 1024.0 {
                    player.send_bytes(body.clone());
                }
            }
        }
    }

    pub(super) fn flop(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.flags.silent() {
            return;
        }
        let sound = match mob.ty.hooks.swimmer {
            Some(Cod) => "minecraft:entity.cod.flop",
            Some(Salmon) => "minecraft:entity.salmon.flop",
            Some(Puffer) => "minecraft:entity.puffer_fish.flop",
            Some(Tropical) => "minecraft:entity.tropical_fish.flop",
            Some(Tadpole) => "minecraft:entity.tadpole.flop",
            _ => return,
        };
        self.entity_sound(sound, mob.pos, 1.0, 1.0);
    }
}
