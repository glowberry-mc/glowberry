use super::*;
use crate::{
    entity::arrow::Pickup,
    game::{effects::Living, projectiles::Shot, ray::Ray},
    potion,
};
use glowberry_data::{ItemId, game_event};

pub(super) fn bottle(item: &str, contents: &str) -> ItemStack {
    let id = StaticRegistry::get("minecraft:potion")
        .unwrap()
        .id_of(contents)
        .unwrap();
    potion::bottle(ItemId::from_name(item).unwrap(), id as u16)
}

impl Game {
    /// A witch in a raid can support even an unaffiliated raider. The
    /// hundred tick interval starts when it chooses one, before the throw.
    pub(super) fn witch_patient(&mut self, slot: Slot) -> Option<Slot> {
        // Even after defeat the witch alternates between helping and celebrating.
        let raid = self.raid_of(slot)?;
        if self.world.raids.list[raid].status == crate::world::raids::Status::Victory {
            return None;
        }
        let witch = self.entities.mob_mut(slot);
        witch.state[3] = witch.state[3].saturating_sub(1);
        let witch = self.entities.mob(slot);
        let reach = witch.follow_range();
        let candidate = |other: Slot| {
            if !other.is_mob() {
                return None;
            }
            let patient = self.entities.mob(other);
            let distance = distance_squared(witch.pos, patient.pos);
            (patient.health > 0.
                && distance <= reach * reach
                && tags::entity_type::RAIDERS.contains(patient.type_id.0)
                && patient.ty.hooks.attack != Some(AttackGoal::Witch))
            .then_some(distance)
        };
        if let Some(other) = self.entities.by_id(witch.goal_target)
            && candidate(other).is_some()
        {
            return Some(other);
        }
        if witch.state[3] != 0 || !witch.goal_update() || self.rng.below(2) != 0 {
            return None;
        }
        let mut best = f64::INFINITY;
        let mut nearest = None;
        let area = Aabb {
            min: witch.pos.map(|n| n - reach),
            max: witch.pos.map(|n| n + reach),
        };
        self.entities.visit_sections(&area, |other| {
            if let Some(distance) = candidate(other)
                && distance < best
                && super::hostile::sees(
                    witch,
                    super::hostile::mob_eyes(self.entities.mob(other)),
                    &self.world,
                )
            {
                best = distance;
                nearest = Some(other);
            }
        });
        if nearest.is_some() {
            self.entities.mob_mut(slot).state[3] = 100;
        }
        nearest
    }

    pub(super) fn witch_goal(&mut self, slot: Slot, victim: Option<Living>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let [x, y, z] = mob.pos;
        let eyes = [x, y + mob.dimensions()[2], z];
        let silent = mob.flags.silent();
        let owner = (mob.id, mob.uuid.as_u128());
        let far = matches!(victim, Some(Living::Player(i)) if distance_squared(mob.pos, self.players[i].position) > 121.);
        if mob.state[0] != 0 {
            mob.state[0] -= 1;
            if mob.state[0] == 0 {
                let held = mob.equipment("mainhand");
                self.mob_takes(slot, Hand::Main, ItemStack::default());
                self.mob_event(slot, game_event::DRINK, [x, y, z]);
                for effect in potion::scaled(&held) {
                    self.apply_potion(Living::Mob(slot), effect, 1., HitSource::default());
                }
            }
        } else {
            let drink = if physics::eyes_in_water(&self.world, eyes)
                && mob.effects.level("minecraft:water_breathing") == 0
                && self.rng.next_f32() < 0.15
            {
                Some("minecraft:water_breathing")
            } else if mob.fire > 0
                && mob.effects.level("minecraft:fire_resistance") == 0
                && self.rng.next_f32() < 0.15
            {
                Some("minecraft:fire_resistance")
            } else if mob.health < mob.max_health() && self.rng.next_f32() < 0.05 {
                Some("minecraft:healing")
            } else if far && mob.effects.level("minecraft:speed") == 0 && self.rng.next_f32() < 0.5
            {
                Some("minecraft:swiftness")
            } else {
                None
            };
            if let Some(name) = drink {
                mob.state[0] = 33;
                self.mob_takes(slot, Hand::Main, bottle("minecraft:potion", name));
                if !silent {
                    let pitch = 0.8 + self.rng.next_f32() * 0.4;
                    self.entity_sound("minecraft:entity.witch.drink", [x, y, z], 1., pitch);
                }
            }
        }
        let victim = victim?;
        let helping = matches!(victim, Living::Mob(s) if tags::entity_type::RAIDERS.contains(self.entities.mob(s).type_id.0));
        let (mut target, to, _) = self.melee_target(victim);
        let visible = !Ray::between(eyes, to).hits_collision(&self.world);
        let mob = self.entities.mob_mut(slot);
        let distance = distance_squared(mob.pos, target.feet);
        mob.state[1] = if visible {
            mob.state[1].saturating_add(1)
        } else {
            0
        };
        target.pursuit = Some(if distance <= 100. && mob.state[1] >= 5 {
            Pursuit::Hold
        } else {
            Pursuit::Walk { speed: 1. }
        });
        let mut state = mob.goals.hostile();
        if helping {
            state.unseen = if visible { 0 } else { state.unseen + 1 };
            if state.unseen > 60 && mob.goal_update() {
                mob.goal_target = 0;
                state.unseen = 0;
                mob.goals.set_hostile(state);
                mob.reset_navigation();
                return None;
            }
        }
        let fire = state.attack_cooldown == 1
            && visible
            && (helping || distance <= 100.)
            && mob.state[0] == 0;
        state.attack_cooldown = if state.attack_cooldown <= 1 {
            60
        } else {
            state.attack_cooldown - 1
        };
        mob.goals.set_hostile(state);
        if fire {
            let (velocity, effects) = match victim {
                Living::Player(i) => (self.players[i].motion.velocity(), &self.players[i].effects),
                Living::Mob(s) => (self.entities.mob(s).vel, &self.entities.mob(s).effects),
                Living::Stand(s) => (self.entities.stand(s).vel, &self.entities.stand(s).effects),
            };
            let [vx, _, vz] = velocity;
            let [tx, _, tz] = target.feet;
            let dx = tx + vx - x;
            let dz = tz + vz - z;
            let range = dx.hypot(dz);
            let name = if helping {
                if victim.health(self) <= 4. {
                    "minecraft:healing"
                } else {
                    "minecraft:regeneration"
                }
            } else if range >= 8. && effects.level("minecraft:slowness") == 0 {
                "minecraft:slowness"
            } else if victim.health(self) >= 8. && effects.level("minecraft:poison") == 0 {
                "minecraft:poison"
            } else if range <= 3.
                && effects.level("minecraft:weakness") == 0
                && self.rng.next_f32() < 0.25
            {
                "minecraft:weakness"
            } else {
                "minecraft:harming"
            };
            let position = [x, eyes[1] - 0.1, z];
            self.launch_projectile(
                &projectile::SPLASH,
                Shot {
                    owner,
                    position,
                    direction: [dx, to[1] - 1.1 - y + range * 0.2, dz],
                    inherited: [0.; 3],
                    speed: if range <= 2. { 0.45 } else { 0.75 },
                    // The measured sideways spread is the same on Easy, Normal and Hard.
                    spread: 8.,
                    base_damage: 0.,
                    critical: false,
                    pickup: Pickup::Disallowed,
                    ammunition: bottle("minecraft:splash_potion", name),
                    weapon: ItemStack::default(),
                },
            );
            if helping {
                self.entities.mob_mut(slot).goal_target = 0;
            }
            if !silent {
                let pitch = 0.8 + self.rng.next_f32() * 0.4;
                self.entity_sound("minecraft:entity.witch.throw", [x, y, z], 1., pitch);
            }
        }
        Some(target)
    }
}
