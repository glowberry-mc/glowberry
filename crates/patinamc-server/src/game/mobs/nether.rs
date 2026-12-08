use patinamc_data::Aabb;

use super::{Game, Mob, Player, Slot, hostile::attackable};
use crate::{
    entity::mob::nether::{ZOMBIFIED, anger, clear_anger, renew_anger, set_anger},
    game::ray::Ray,
    rng::Rng,
};

pub(super) fn may_target(mob: &Mob, player: &Player, now: i64) -> bool {
    mob.type_id.name() != ZOMBIFIED
        || anger(mob).is_some_and(|(who, until)| who == player.uuid.as_u128() && until > now)
}

impl Game {
    pub(super) fn anger_from_hit(&mut self, slot: Slot, player: usize) {
        if self.entities.mob(slot).type_id.name() != ZOMBIFIED || !attackable(&self.players[player])
        {
            return;
        }

        self.start_zombified_anger(slot, player);
        self.alert_zombified_neighbours(slot, player);
    }

    pub(super) fn tick_neutral_anger(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.type_id.name() != ZOMBIFIED {
            return;
        }
        let Some((who, until)) = anger(mob) else {
            return;
        };
        let now = self.world.game_time();
        let player = self
            .players
            .iter()
            .position(|player| player.uuid.as_u128() == who);
        if until <= now
            || player.is_some_and(|index| {
                let player = &self.players[index];
                !attackable(player)
                    && (!player.vitals.is_dead()
                        || self
                            .world
                            .game_rules()
                            .get_bool("minecraft:forgive_dead_players", true))
            })
        {
            clear_anger(self.entities.mob_mut(slot));
            return;
        }
        let Some(index) = player.filter(|&index| self.players[index].entity_id == mob.goal_target)
        else {
            return;
        };
        let [x, y, z] = mob.pos;
        let origin = [x, y + mob.dimensions()[2], z];
        let mob = self.entities.mob_mut(slot);
        // While a player remains the target, vanilla pushes the expiry back.
        renew_anger(mob, anger_expiry(now, &mut self.rng));
        if mob.state[1] != 0 {
            mob.state[1] -= 1;
            if mob.state[1] == 0 && !mob.flags.silent() {
                self.entity_sound(
                    "minecraft:entity.zombified_piglin.angry",
                    [x, y, z],
                    0.6,
                    1.8,
                );
            }
        }
        let mob = self.entities.mob_mut(slot);
        mob.state[0] = mob.state[0].saturating_sub(1);
        if mob.state[0] == 0 {
            mob.state[0] = alert_delay(&mut self.rng);
            if !Ray::between(origin, self.players[index].actor().eye_position())
                .hits_collision(&self.world)
            {
                self.alert_zombified_neighbours(slot, index);
            }
        }
    }

    fn start_zombified_anger(&mut self, slot: Slot, index: usize) {
        let mob = self.entities.mob_mut(slot);
        let player = &self.players[index];
        let until = anger_expiry(self.world.game_time(), &mut self.rng);
        if mob.goal_target != player.entity_id {
            mob.goal_target = player.entity_id;
            mob.reset_navigation();
            mob.goals
                .set_hostile(crate::entity::mob::hostile::HostileState {
                    idle_ticks: mob.goals.hostile().idle_ticks,
                    ..Default::default()
                });
            mob.state[0] = alert_delay(&mut self.rng);
            mob.state[1] = self.rng.below(21) as u8;
        }
        set_anger(mob, player.uuid.as_u128(), until);
    }

    fn alert_zombified_neighbours(&mut self, source: Slot, player: usize) {
        let mob = self.entities.mob(source);
        let [x, y, z] = mob.pos;
        let radius = mob.follow_range();
        let bounds = Aabb {
            min: [x - radius, y - 10.0, z - radius],
            max: [x + 1.0 + radius, y + 11.0, z + 1.0 + radius],
        };
        for index in 0..self.entities.len() {
            let slot = self.entities.at(index);
            if slot != source && slot.is_mob() {
                let neighbour = self.entities.mob(slot);
                if neighbour.type_id.name() == ZOMBIFIED
                    && !neighbour.no_ai
                    && neighbour.health > 0.0
                    && neighbour.goal_target == 0
                    && crate::entity::intersects(&bounds, &neighbour.bbox())
                {
                    self.start_zombified_anger(slot, player);
                }
            }
        }
    }
}

fn anger_expiry(now: i64, rng: &mut Rng) -> i64 {
    now.saturating_add(rng.between(400, 780))
}

fn alert_delay(rng: &mut Rng) -> u8 {
    rng.between(80, 120) as u8
}

use super::{Pursuit, Target, hostile::mob_damage};
use crate::{
    effects::{Effect, EffectId},
    entity::mob::{
        BABY_AGE, block_at,
        nether::{HOGLIN, ZOGLIN, conversion_time, immune_to_conversion, set_conversion_time},
    },
    vitals::DamageKind,
};
use patinamc_data::{EntityTypeId, tag};
use patinamc_protocol::{
    encode,
    packets::{block::BlockPos, play},
};
use uuid::Uuid;

pub(super) fn is_tusked(mob: &Mob) -> bool {
    matches!(mob.type_id.name(), HOGLIN | ZOGLIN)
}

pub(super) fn hoglin_pacified(mob: &Mob) -> bool {
    mob.type_id.name() == HOGLIN && mob.state[3] != 0
}

impl Game {
    pub(super) fn tick_zombification(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        if mob.type_id.name() != HOGLIN || mob.health <= 0.0 || mob.no_ai {
            return false;
        }
        if !self.world.piglins_zombify() || immune_to_conversion(mob) {
            set_conversion_time(mob, 0);
            return false;
        }
        let elapsed = conversion_time(mob) + 1;
        set_conversion_time(mob, elapsed);
        if elapsed <= 300 {
            return false;
        }
        self.zombify(
            slot,
            ZOGLIN,
            "minecraft:entity.hoglin.converted_to_zombified",
        );
        true
    }

    fn zombify(&mut self, slot: Slot, kind: &str, sound: &str) {
        let registry = self.world.mob_registry();
        let ty = registry
            .get(EntityTypeId::from_name(kind).unwrap())
            .unwrap();
        let mob = self.entities.mob_mut(slot);
        let mut replacement = Mob::new(ty, Uuid::new_v4().as_u128(), mob.pos);
        replacement.id = self.next_entity_id;
        self.next_entity_id += 1;
        replacement.vel = mob.vel;
        replacement.yaw = mob.yaw;
        replacement.pitch = mob.pitch;
        replacement.head_yaw = mob.head_yaw;
        replacement.sync.set_on_ground(mob.on_ground);
        replacement.on_ground = mob.on_ground;
        replacement.fall = mob.fall;
        replacement.hurt_ticks = mob.hurt_ticks;
        replacement.flags = mob.flags;
        replacement.set_aggressive(false);
        replacement.no_gravity = mob.no_gravity;
        replacement.player_damage_ticks = mob.player_damage_ticks;
        replacement.effects = std::mem::take(&mut mob.effects);
        replacement.effects.add(
            replacement.id,
            Effect::new(EffectId::named("minecraft:nausea").unwrap(), 200, 0, true),
        );
        replacement.age = if mob.age < 0 { BABY_AGE } else { 0 };
        if let Some(data) = &mob.extra {
            let mut kept = patinamc_nbt::Compound::new();
            for key in [
                "CustomName",
                "CustomNameVisible",
                "PersistenceRequired",
                "Tags",
                "custom_data",
                "LeftHanded",
                "PortalCooldown",
                "equipment",
                "drop_chances",
            ] {
                if let Some(value) = data.get(key) {
                    kept.insert(key, value.clone());
                }
            }
            if !kept.is_empty() {
                replacement.extra = Some(std::sync::Arc::new(kept));
            }
        }
        let (source, silent) = (mob.pos, mob.flags.silent());
        mob.health = 0.0;
        mob.death_ticks = 20;
        self.entities.add_mob(replacement, registry);
        if !silent {
            self.entity_sound_from(sound, source, 1.0, 1.0, 5);
        }
    }

    pub(super) fn hoglin_avoidance(&mut self, slot: Slot) -> Option<Option<Target>> {
        let mob = self.entities.mob_mut(slot);
        if mob.type_id.name() != HOGLIN {
            return None;
        }
        mob.state[3] = mob.state[3].saturating_sub(1);
        // Stagger the repellent sensors when a group loads together.
        if mob.ticks == 0 || (mob.ticks.wrapping_add(mob.id as u32)).is_multiple_of(20) {
            mob.state[4] = 0;
            if let Some(repellent) = nearest_hoglin_repellent(&self.world, block_at(mob.pos)) {
                mob.state[3] = 200;
                let dx = mob.pos[0] - (f64::from(repellent.x) + 0.5);
                let dz = mob.pos[2] - (f64::from(repellent.z) + 0.5);
                mob.state[4] =
                    ((dz.atan2(dx).to_degrees() + 22.5).rem_euclid(360.0) / 45.0) as u8 + 1;
            }
        }
        if mob.state[3] == 0 && mob.goals.in_love() == 0 && mob.age >= 0 {
            return None;
        }
        mob.set_aggressive(false);
        if mob.state[4] == 0 {
            return Some(None);
        }
        mob.goal_target = 0;
        let angle = f64::from(mob.state[4] - 1) * std::f64::consts::FRAC_PI_4;
        Some(Some(Target {
            feet: [
                mob.pos[0] + 8.0 * angle.cos(),
                mob.pos[1],
                mob.pos[2] + 8.0 * angle.sin(),
            ],
            eyes: None,
            pursuit: Some(Pursuit::Walk),
        }))
    }

    pub(super) fn hoglin_attack(&mut self, slot: Slot, index: usize, adult_damage: f32) {
        let mob = self.entities.mob(slot);
        let adult = mob.age >= 0;
        let fallback = if adult { adult_damage } else { 0.5 };
        let base = mob.attribute("minecraft:attack_damage", f64::from(fallback)) as f32;
        let damage = if adult && base >= 1.0 {
            base * 0.5 + self.rng.below(base as u32) as f32
        } else {
            base
        };
        let attack = mob_damage(damage, self.world.difficulty());
        let source = (mob.id, mob.pos);
        let knockback = mob.attribute("minecraft:attack_knockback", 1.0);
        let sound = if mob.type_id.name() == HOGLIN {
            "minecraft:entity.hoglin.attack"
        } else {
            "minecraft:entity.zoglin.attack"
        };
        if !mob.flags.silent() {
            self.entity_sound_from(sound, source.1, 1.0, 1.0, 5);
        }
        self.broadcast_entity(
            source.0,
            encode(&play::EntityEvent {
                entity_id: source.0,
                event: 4,
            }),
        );
        if !self.hurt_with_source(
            index,
            DamageKind::MobAttack,
            attack,
            super::HitSource::melee(Some(source)),
        ) || !adult
        {
            return;
        }
        let player = &self.players[index];
        let resistance = crate::inventory::ARMOUR
            .map(|slot| {
                crate::enchantments::attribute_value(
                    player.inventory.slot(slot),
                    crate::enchantments::armour_mask(slot),
                    "minecraft:knockback_resistance",
                    0.0,
                )
            })
            .sum::<f64>();
        let power = knockback - resistance;
        if power <= 0.0 {
            return;
        }
        let [dx, dz] = [
            player.position[0] - source.1[0],
            player.position[2] - source.1[2],
        ];
        let angle = self.rng.between(-10, 10) as f64;
        let scale = power * f64::from(self.rng.next_f32() * 0.5 + 0.2) / dx.hypot(dz).max(1.0e-5);
        let (sin, cos) = angle.sin_cos();
        player.send(&play::SetEntityMotion {
            entity_id: player.entity_id,
            velocity: [
                (dx * cos + dz * sin) * scale,
                power * f64::from(self.rng.next_f32()) * 0.5,
                (dz * cos - dx * sin) * scale,
            ],
        });
    }
}

fn nearest_hoglin_repellent(world: &crate::world::World, origin: BlockPos) -> Option<BlockPos> {
    let repellents = tag("minecraft:block", "minecraft:hoglin_repellents")?;
    let mut best = 21;
    let mut found = None;
    for y in -4_i32..=4 {
        for z in -8_i32..=8 {
            for x in -8_i32..=8 {
                let distance = x.abs() + y.abs() + z.abs();
                if distance >= best {
                    continue;
                }
                let position = BlockPos {
                    x: origin.x + x,
                    y: origin.y + y,
                    z: origin.z + z,
                };
                if repellents
                    .binary_search(&u32::from(world.block(position).block().0))
                    .is_ok()
                {
                    best = distance;
                    found = Some(position);
                }
            }
        }
    }
    found
}
