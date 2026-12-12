//! Ball projectiles on the game thread: flight, impacts and tracking.

use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId};
use glowberry_protocol::{
    encode,
    packets::{
        block::UseItem,
        play::{self, EntityData, GameMode},
    },
};
use uuid::Uuid;

use super::{
    Game, Player,
    explosion::{Explosion, Interaction, Source},
    items::position_sync,
    mobs::mob_damage,
    projectiles::{HitSource, Shot},
    ray::Ray,
};
use crate::{
    block::{BlockWorld, flags},
    entity::{
        ICE_BALLS, LARGE_FIREBALLS, Slot,
        fireball::{self, Fireball},
        intersects,
        projectile::{self, length_squared},
    },
    vitals::DamageKind,
    world::chunk::{ChunkPos, MIN_Y},
};

/// How far past its box a fireball still counts as touching something.
const SMALL_HIT_MARGIN: f64 = 0.3;
const LARGE_HIT_MARGIN: f64 = 0.15;
/// Tracked 64 blocks out, and refreshed every ten ticks: the client flies
/// it on its own in between.
const TRACKING_RANGE: f64 = 64.0;
const SYNC_INTERVAL: u64 = 10;

#[derive(Clone, Copy)]
enum Victim {
    Player(usize),
    Mob(Slot),
}

impl Game {
    pub(super) fn use_ice_ball(&mut self, index: usize, packet: UseItem, slot: usize) {
        self.acknowledge(index, packet.sequence);
        let player = &mut self.players[index];
        if player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || player.awaiting_teleport.is_some()
            || !packet.yaw.is_finite()
            || !packet.pitch.is_finite()
        {
            return;
        }
        player.yaw = packet.yaw % 360.0;
        player.pitch = packet.pitch.clamp(-90.0, 90.0);
        let (sy, cy) = player.yaw.to_radians().sin_cos();
        let (sp, cp) = player.pitch.to_radians().sin_cos();
        let mut position = player.actor().eye_position();
        position[1] -= f64::from(0.1_f32);
        let mut inherited = player.known_movement;
        if player.on_ground {
            inherited[1] = 0.0;
        }
        let ammunition = player.inventory.slot(slot).with_count(1);
        let shot = Shot {
            owner: (player.entity_id, player.uuid.as_u128()),
            position,
            direction: [-sy * cp, -sp, cy * cp].map(f64::from),
            inherited,
            speed: 1.5,
            spread: 1.0,
            base_damage: 0.0,
            critical: false,
            pickup: crate::entity::arrow::Pickup::Disallowed,
            ammunition: ammunition.clone(),
            weapon: ammunition,
        };
        let origin = player.position;
        if player.game_mode != GameMode::Creative {
            player.inventory.consume(
                packet.hand == glowberry_protocol::packets::block::Hand::Off,
                1,
            );
        }
        let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
        self.entity_sound_from("minecraft:entity.ice_ball.throw", origin, 0.5, pitch, 7);
        self.launch_projectile(&projectile::ICE_BALL, shot);
    }

    /// Sends a fireball from `position` along `direction`.
    pub(super) fn launch_small_fireball(
        &mut self,
        owner: (i32, u128),
        position: [f64; 3],
        direction: [f64; 3],
    ) {
        self.launch_fireball(owner, position, direction, None);
    }

    pub(super) fn launch_large_fireball(
        &mut self,
        owner: (i32, u128),
        position: [f64; 3],
        direction: [f64; 3],
        power: i8,
    ) {
        self.launch_fireball(owner, position, direction, Some(power));
    }

    fn launch_fireball(
        &mut self,
        owner: (i32, u128),
        position: [f64; 3],
        direction: [f64; 3],
        power: Option<i8>,
    ) {
        let mut fireball = Fireball::new(crate::host::uuid().as_u128(), position, direction);
        fireball.explosion_power = power;
        fireball.id = self.next_entity_id;
        self.next_entity_id += 1;
        (fireball.owner_id, fireball.owner) = owner;
        self.entities.add_fireball(fireball);
    }

    pub(super) fn deflect_fireball(&mut self, index: usize, id: i32) -> bool {
        let Some(slot) = self
            .entities
            .by_id(id)
            .filter(|slot| slot.pool() == LARGE_FIREBALLS)
        else {
            return false;
        };
        let player = &self.players[index];
        let fireball = self.entities.fireball_mut(slot);
        if player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || fireball.removed
            || !player.tracking.contains(&id)
            || super::mobs::distance_to_box(player.actor().eye_position(), fireball.hitbox())
                >= 36.0
        {
            return true;
        }
        let (sy, cy) = f64::from(player.yaw).to_radians().sin_cos();
        let (sp, cp) = f64::from(player.pitch).to_radians().sin_cos();
        fireball.velocity = [-sy * cp, -sp, cy * cp];
        fireball.rotation = projectile::angles(fireball.velocity);
        fireball.power = fireball::DEFAULT_POWER;
        fireball.owner = player.uuid.as_u128();
        fireball.owner_id = player.entity_id;
        // Start outside the new owner's hit checks until the ball has left their reach.
        fireball.left_owner = false;
        let motion = encode(&play::SetEntityMotion {
            entity_id: id,
            velocity: fireball.velocity,
        });
        let position = position_sync(id, fireball.pos, fireball.rotation, false);
        self.broadcast_entity(id, motion);
        self.broadcast_entity(id, position);
        true
    }

    pub(super) fn tick_fireball(&mut self, slot: Slot) {
        let fireball = self.entities.fireball(slot);
        let before = fireball.pos;
        if fireball.removed {
            return;
        }
        // Vanilla drops a fireball whose chunk is not there.
        if !self
            .world
            .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            self.entities.fireball_mut(slot).removed = true;
            return;
        }
        let wet = projectile::touches_water(&self.world, fireball.hitbox());
        let fireball = self.entities.fireball_mut(slot);
        fireball.accelerate(wet);
        let end: [f64; 3] = std::array::from_fn(|axis| before[axis] + fireball.velocity[axis]);

        let ray = Ray::between(before, end);
        let block = ray.collision_face(&self.world);
        let stop = block.map_or(end, |(_, _, time)| ray.point(time));
        let path = Ray::between(before, stop);
        let bounds = fireball.hitbox();
        let area = Aabb {
            min: std::array::from_fn(|axis| {
                bounds.min[axis] + (end[axis] - before[axis]).min(0.0) - 1.0
            }),
            max: std::array::from_fn(|axis| {
                bounds.max[axis] + (end[axis] - before[axis]).max(0.0) + 1.0
            }),
        };
        let (owner, left_owner) = (fireball.owner, fireball.left_owner);
        let large = fireball.explosion_power.is_some();
        let ice = fireball.ice_ball;
        let margin = if ice {
            f64::from((f32::from(fireball.flight_ticks.saturating_sub(2)) / 20.0).min(0.3))
        } else if large {
            LARGE_HIT_MARGIN
        } else {
            SMALL_HIT_MARGIN
        };
        let mut hit: Option<(Victim, f64, f64)> = None;
        let mut consider = |victim, uuid: u128, position: [f64; 3], bounds: Aabb| {
            if (!left_owner && uuid == owner) || !intersects(&area, &bounds) {
                return;
            }
            let distance =
                length_squared(std::array::from_fn(|axis| position[axis] - before[axis]));
            let inflated = Aabb {
                min: bounds.min.map(|v| v - margin),
                max: bounds.max.map(|v| v + margin),
            };
            let inside = (0..3)
                .all(|axis| before[axis] > inflated.min[axis] && before[axis] < inflated.max[axis]);
            if let Some(time) = (!ice && inside)
                .then_some(0.0)
                .or_else(|| path.entry(&inflated))
            {
                let order = if large || ice { time } else { distance };
                if hit.is_none_or(|(_, _, best)| order < best) {
                    hit = Some((victim, time, order));
                }
            }
        };
        for (index, player) in self.players.iter().enumerate() {
            if !player.vitals.is_dead() && player.game_mode != GameMode::Spectator {
                consider(
                    Victim::Player(index),
                    player.uuid.as_u128(),
                    player.position,
                    player.hitbox(),
                );
            }
        }
        self.entities.visit_sections(&area, |other| {
            if other.is_mob() {
                let mob = self.entities.mob(other);
                if mob.health > 0.0 && mob.death_ticks < 20 {
                    consider(Victim::Mob(other), mob.uuid.as_u128(), mob.pos, mob.bbox());
                }
            }
        });

        let fireball = self.entities.fireball_mut(slot);
        fireball.has_been_shot = true;
        if let Some((victim, time, _)) = hit {
            fireball.pos = path.point(time);
            if ice {
                self.ice_ball_hits(slot, victim);
                self.break_ice_ball(slot);
            } else {
                self.fireball_hits(slot, victim);
            }
        } else if let Some((pos, face, _)) = block {
            fireball.pos = stop;
            if slot.pool() == ICE_BALLS {
                self.hit_target_block(pos, stop, 8);
                self.break_ice_ball(slot);
            } else if slot.pool() == LARGE_FIREBALLS {
                let cause = self.fireball_shooter(owner).map(|(id, _)| id);
                self.explode_fireball(slot, cause);
            } else {
                self.fireball_lights(slot, crate::block::relative(pos, face));
            }
        } else {
            fireball.pos = end;
        }
        let fireball = self.entities.fireball_mut(slot);
        fireball.rotation = projectile::angles(fireball.velocity);
        fireball.removed |= fireball.pos[1] < f64::from(MIN_Y - 64);
        if !fireball.removed && !fireball.left_owner {
            self.update_left_owner(slot);
        }
        self.entities.refile(slot, before);
    }

    fn ice_ball_hits(&mut self, slot: Slot, victim: Victim) {
        let ball = self.entities.fireball(slot);
        let damage = ball.ice_damage();
        let from_mob = self.entities.find_mob_by_uuid(ball.owner).is_some();
        let source = HitSource {
            cause: self.fireball_shooter(ball.owner),
            direct: Some(ball.id),
            direction: Some([ball.velocity[0], ball.velocity[2]]),
            ..HitSource::default()
        };
        match victim {
            Victim::Player(index) => {
                let damage = if from_mob {
                    mob_damage(damage, self.world.difficulty())
                } else {
                    damage
                };
                self.hurt_with_source(index, DamageKind::Thrown, damage, source);
            }
            Victim::Mob(target) => {
                self.damage_mob_from(
                    target,
                    damage,
                    DamageKind::Thrown.registry_name(),
                    source,
                    0,
                    false,
                );
            }
        }
    }

    fn break_ice_ball(&mut self, slot: Slot) {
        let ball = self.entities.fireball_mut(slot);
        ball.removed = true;
        let (id, pos) = (ball.id, ball.pos);
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 3,
            }),
        );
        let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
        self.entity_sound_from("minecraft:entity.ice_ball.break", pos, 0.5, pitch, 8);
    }

    /// Whether the shooter has moved out of reach of the fireball, after
    /// which it can hit them like anyone else.
    fn update_left_owner(&mut self, slot: Slot) {
        let fireball = self.entities.fireball(slot);
        let bounds = fireball.hitbox();
        let area = Aabb {
            min: std::array::from_fn(|axis| {
                bounds.min[axis] + fireball.velocity[axis].min(0.0) - 1.0
            }),
            max: std::array::from_fn(|axis| {
                bounds.max[axis] + fireball.velocity[axis].max(0.0) + 1.0
            }),
        };
        let owner = fireball.owner;
        let owner_area = self
            .entities
            .find_mob_by_uuid(owner)
            .map(|slot| self.entities.mob(slot).bbox())
            .or_else(|| {
                self.players
                    .iter()
                    .find(|player| player.uuid.as_u128() == owner)
                    .map(Player::hitbox)
            });
        self.entities.fireball_mut(slot).left_owner =
            owner_area.is_none_or(|bounds| !intersects(&area, &bounds));
    }

    /// Sets the target alight and hurts it. A fireball that does neither
    /// leaves the fire as it was.
    fn fireball_hits(&mut self, slot: Slot, victim: Victim) {
        let fireball = self.entities.fireball_mut(slot);
        fireball.removed = true;
        let (id, velocity, owner) = (fireball.id, fireball.velocity, fireball.owner);
        let large = fireball.explosion_power.is_some();
        let direct_damage = if large { 6.0 } else { fireball::DAMAGE };
        let shooter = self.fireball_shooter(owner);
        let source = HitSource {
            cause: shooter,
            direct: Some(id),
            direction: Some([velocity[0], velocity[2]]),
            push: [0.0; 3],
        };
        match victim {
            Victim::Mob(target) => {
                let mob = self.entities.mob_mut(target);
                let previous = mob.fire;
                if !large {
                    mob.ignite(fireball::BURN_TICKS);
                }
                let name = if shooter.is_some() {
                    "minecraft:fireball"
                } else {
                    "minecraft:unattributed_fireball"
                };
                if !self.damage_mob_from(target, direct_damage, name, source, 0, false) {
                    self.entities.mob_mut(target).fire = previous;
                }
            }
            Victim::Player(index) => {
                let kind = if shooter.is_some() {
                    DamageKind::Fireball
                } else {
                    DamageKind::UnattributedFireball
                };
                let previous = self.players[index].projectile_fire;
                if !large {
                    self.set_player_alight(index, fireball::BURN_TICKS);
                }
                // Only a mob's shots scale with difficulty.
                let damage = if self.entities.find_mob_by_uuid(owner).is_some() {
                    mob_damage(direct_damage, self.world.difficulty())
                } else {
                    direct_damage
                };
                if self.hurt_with_source(index, kind, damage, source) {
                    self.sync_player_use(index);
                } else {
                    self.players[index].projectile_fire = previous;
                }
            }
        }
        if large {
            self.explode_fireball(slot, shooter.map(|(id, _)| id));
        }
    }

    fn fireball_shooter(&self, owner: u128) -> Option<(i32, [f64; 3])> {
        self.entities
            .find_mob_by_uuid(owner)
            .map(|slot| {
                let mob = self.entities.mob(slot);
                (mob.id, mob.pos)
            })
            .or_else(|| {
                self.players
                    .iter()
                    .find(|player| player.uuid.as_u128() == owner)
                    .map(|player| (player.entity_id, player.position))
            })
    }

    fn explode_fireball(&mut self, slot: Slot, cause_id: Option<i32>) {
        let fireball = self.entities.fireball_mut(slot);
        fireball.removed = true;
        let blast = Explosion {
            centre: fireball.pos,
            power: f32::from(fireball.explosion_power.unwrap()),
            fire: self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true),
            interaction: Interaction::Mob,
            source: Some(Source {
                entity_id: fireball.id,
                cause_id,
                silent: false,
            }),
        };
        self.explode(blast);
    }

    /// Lights the block next to the one it struck, if it is empty. A mob's
    /// fireball only does so while mobs may change the world.
    fn fireball_lights(&mut self, slot: Slot, at: glowberry_protocol::packets::block::BlockPos) {
        let fireball = self.entities.fireball_mut(slot);
        fireball.removed = true;
        let owner = fireball.owner;
        let by_mob = self.entities.find_mob_by_uuid(owner).is_some();
        if by_mob
            && !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        if !self.world.block(at).data().is_air() {
            return;
        }
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        let Some(fire) = crate::block::burning_at(&level, at) else {
            return;
        };
        level.set_block(at, fire, flags::DEFAULT);
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(super) fn sync_fireball(&mut self, slot: Slot, viewers: bool) {
        let fireball = self.entities.fireball(slot);
        if !viewers
            || fireball.removed
            || !(self.ticks + u64::from(fireball.id.unsigned_abs())).is_multiple_of(SYNC_INTERVAL)
        {
            return;
        }
        let id = fireball.id;
        let motion = encode(&play::SetEntityMotion {
            entity_id: id,
            velocity: fireball.velocity,
        });
        let position = position_sync(id, fireball.pos, fireball.rotation, false);
        self.broadcast_entity(id, motion);
        self.broadcast_entity(id, position);
    }
}

pub(super) fn visible(fireball: &Fireball, player: &Player, range: f64) -> bool {
    let [x, _, z] = fireball.pos;
    let [px, _, pz] = player.position;
    !fireball.removed
        && (x - px).abs() <= range.min(TRACKING_RANGE)
        && (z - pz).abs() <= range.min(TRACKING_RANGE)
}

pub(super) fn pairing(fireball: &Fireball) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: fireball.id,
        uuid: Uuid::from_u128(fireball.uuid),
        kind: i32::from(EntityTypeId::from_name(fireball.name()).unwrap().0),
        position: fireball.pos,
        pitch: fireball.rotation[1],
        yaw: fireball.rotation[0],
        head_yaw: 0.0,
        data: fireball.owner_id,
        velocity: fireball.velocity,
    });
    let stack;
    let value = if fireball.ice_ball {
        stack = fireball.ice_stack();
        (play::ICE_BALL_ITEM, EntityData::ItemStack(&stack))
    } else {
        (play::ENTITY_SHARED_FLAGS, EntityData::Byte(1))
    };
    let values = [value, (play::ENTITY_NO_GRAVITY, EntityData::Bool(true))];
    let metadata = encode(&play::SetEntityData {
        entity_id: fireball.id,
        values: &values[..1 + usize::from(fireball.no_gravity)],
    });
    [add, metadata]
}
