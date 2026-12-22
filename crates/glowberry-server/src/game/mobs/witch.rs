use super::*;
use crate::{
    entity::arrow::Pickup,
    game::{effects::Living, projectiles::Shot, ray::Ray},
    potion,
};
use glowberry_data::ItemId;

pub(super) fn bottle(item: &str, contents: &str) -> ItemStack {
    let id = StaticRegistry::get("minecraft:potion")
        .unwrap()
        .id_of(contents)
        .unwrap();
    potion::bottle(ItemId::from_name(item).unwrap(), id as u16)
}

impl Game {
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
                self.mob_hand(slot, Hand::Main, ItemStack::default());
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
                self.mob_hand(slot, Hand::Main, bottle("minecraft:potion", name));
                if !silent {
                    let pitch = 0.8 + self.rng.next_f32() * 0.4;
                    self.entity_sound("minecraft:entity.witch.drink", [x, y, z], 1., pitch);
                }
            }
        }
        let victim = victim?;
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
        let fire = state.attack_cooldown == 1 && visible && distance <= 100. && mob.state[0] == 0;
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
            let name = if range >= 8. && effects.level("minecraft:slowness") == 0 {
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
            if !silent {
                let pitch = 0.8 + self.rng.next_f32() * 0.4;
                self.entity_sound("minecraft:entity.witch.throw", [x, y, z], 1., pitch);
            }
        }
        Some(target)
    }
}
