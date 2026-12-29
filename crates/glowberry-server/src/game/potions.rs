//! Potion impacts and lingering clouds share the same living targets and attribution.
use bytes::Bytes;
use glowberry_data::{
    Aabb, EntityTypeId, block,
    property::{Direction, LIT},
    tags,
};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    packets::play::{self, EntityData, GameMode},
};
use smallvec::SmallVec;

use super::{Game, effects::Living, fireballs::Impact, projectiles::HitSource};
use crate::{
    block::{flags, relative},
    effects::Effect,
    entity::{
        Slot,
        cloud::{self, Cloud},
        intersects,
        mob::block_at,
        projectile::Thrown,
    },
    potion,
};

/// A splash measures the gap between the projectile and victim boxes.
fn strength(bounds: Aabb, target: Aabb) -> f64 {
    let distance = (0..3)
        .map(|i| {
            (bounds.min[i] - target.max[i])
                .max(target.min[i] - bounds.max[i])
                .max(0.0)
                .powi(2)
        })
        .sum::<f64>()
        .sqrt();
    (1.0 - distance / 4.0).max(0.0)
}

fn splash_effect(mut effect: Effect, scale: f32, strength: f64) -> Option<Effect> {
    if !effect.instant() && effect.duration != -1 {
        effect.duration = (f64::from(effect.duration) * f64::from(scale) * strength).round() as i32;
        if effect.duration <= 20 {
            return None;
        }
    }
    Some(effect)
}

impl Game {
    pub(super) fn living_targets(&self, bounds: Aabb) -> SmallVec<[(Living, [f64; 3], Aabb); 4]> {
        let mut targets = SmallVec::new();
        for (i, player) in self.players.iter().enumerate() {
            if player.game_mode != GameMode::Spectator
                && !player.vitals.is_dead()
                && intersects(&bounds, &player.hitbox())
            {
                targets.push((Living::Player(i), player.position, player.hitbox()));
            }
        }
        self.entities.visit_sections(&bounds, |slot| {
            if slot.is_mob() {
                let mob = self.entities.mob(slot);
                if mob.health > 0.0 && mob.death_ticks < 20 && intersects(&bounds, &mob.bbox()) {
                    targets.push((Living::Mob(slot), mob.pos, mob.bbox()));
                }
            }
        });
        targets
    }

    pub(super) fn shatter_potion(&mut self, slot: Slot, kind: Thrown, impact: Impact) {
        let ball = self.entities.fireball_mut(slot);
        ball.removed = true;
        let margin = ball.hit_margin();
        let (pos, owner, id, bounds, stack) = (
            ball.pos,
            ball.owner,
            ball.id,
            ball.hitbox(),
            ball.stack(kind),
        );
        let source = HitSource {
            direct: Some(id),
            cause: self.fireball_shooter(owner),
            ..Default::default()
        };
        let dose = potion::effects(&stack);
        let water = potion::is_water(&stack) && dose.is_empty();
        let colour = potion::colour(&stack).unwrap_or(potion::WATER_COLOUR);
        let mut level = blocks!(self);
        if water && let Impact::Block(at, face) = impact {
            let origin = relative(at, face);
            for pos in [
                origin,
                at,
                relative(origin, Direction::North),
                relative(origin, Direction::East),
                relative(origin, Direction::South),
                relative(origin, Direction::West),
            ] {
                let state = level.block(pos);
                let id = state.block().0;
                if tags::block::FIRE.contains(id) {
                    level.set_block(pos, block::AIR, flags::DEFAULT);
                } else if state.get(LIT) == Some(true)
                    && (tags::block::CANDLES.contains(id)
                        || tags::block::CANDLE_CAKES.contains(id)
                        || tags::block::CAMPFIRES.contains(id))
                {
                    crate::block::interactions::douse(&mut level, pos, state, false);
                }
            }
        }
        let (splash, sound) = if dose.iter().any(Effect::instant) {
            (2007, 1054)
        } else {
            (2002, 1053)
        };
        level.level_event(None, splash, block_at(pos), colour);
        level.level_event(None, sound, block_at(pos), 0);
        let effects = level.effects;
        self.apply_effects(effects);
        if !water && dose.is_empty() {
            return;
        }
        if !water && kind == Thrown::Lingering {
            self.spawn_cloud(Cloud::new(crate::host::uuid().as_u128(), pos, owner, stack));
            return;
        }
        let area = Aabb {
            min: std::array::from_fn(|i| bounds.min[i] - [4.0, 2.0, 4.0][i]),
            max: std::array::from_fn(|i| bounds.max[i] + [4.0, 2.0, 4.0][i]),
        };
        let scale = potion::scale(&stack);
        if water {
            self.douse_stands(&area, pos);
        }
        // Flight widens the box used for the dose, but not the search area.
        let splash_bounds = Aabb {
            min: bounds.min.map(|v| v - margin),
            max: bounds.max.map(|v| v + margin),
        };
        for (target, feet, hitbox) in self.living_targets(area) {
            if water {
                // Water measures to the entity position, even on a direct hit.
                let offset = std::array::from_fn(|i| feet[i] - pos[i]);
                if crate::entity::projectile::length_squared(offset) >= 16.0 {
                    continue;
                }
                match target {
                    Living::Player(i) => {
                        self.players[i].projectile_fire = super::Player::FRESH_FIRE
                    }
                    Living::Mob(s) => {
                        let mob = self.entities.mob_mut(s);
                        if mob.fire > 0 {
                            mob.fire = 0;
                            mob.sync.dirty = true;
                        }
                        if mob.ty.hooks.water_sensitive {
                            self.magic_damage(target, 1.0, source);
                        }
                    }
                    Living::Stand(_) => {}
                }
                continue;
            }
            // Potions and their clouds leave stands alone.
            if matches!(target, Living::Stand(_)) {
                continue;
            }
            let power = if matches!(impact, Impact::Direct(hit) if hit == target) {
                1.0
            } else {
                strength(splash_bounds, hitbox)
            };
            if power <= 0.0 {
                continue;
            }
            for effect in dose
                .iter()
                .cloned()
                .filter_map(|e| splash_effect(e, scale, power))
            {
                self.apply_potion(target, effect, power, source);
            }
        }
    }

    pub(super) fn spawn_cloud(&mut self, mut cloud: Cloud) -> i32 {
        let id = self.next_entity_id;
        cloud.id = id;
        self.next_entity_id += 1;
        self.entities.add_cloud(cloud);
        id
    }

    pub(super) fn creeper_cloud(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.effects.iter().next().is_none() {
            return;
        }
        let mut saved = Compound::new();
        mob.effects.save(&mut saved);
        let Some(active) = saved.remove("active_effects") else {
            return;
        };
        let Some(stack) =
            potion::cloud_contents(Compound::new().with("custom_effects", active), 0.25)
        else {
            return;
        };
        let mut cloud = Cloud::new(crate::host::uuid().as_u128(), mob.pos, 0, stack);
        cloud.radius = 2.5;
        cloud.duration = 300;
        cloud.shrink = -cloud.radius / cloud.duration as f32;
        self.spawn_cloud(cloud);
    }

    pub(super) fn tick_cloud(&mut self, slot: Slot) {
        let cloud = self.entities.cloud_mut(slot);
        if !cloud.advance() {
            return;
        }
        let dose = potion::scaled(&cloud.contents);
        if dose.is_empty() {
            return;
        }
        let (owner, id, bounds) = (cloud.owner, cloud.id, cloud.bounds());
        let source = HitSource {
            direct: Some(id),
            cause: self.fireball_shooter(owner),
            ..Default::default()
        };
        for (target, pos, _) in self.living_targets(bounds) {
            let recipient = target.id(self);
            if self.entities.cloud_mut(slot).dose(recipient, pos) {
                for effect in &dose {
                    self.apply_potion(target, effect.clone(), 0.5, source);
                }
            }
        }
    }

    pub(super) fn sync_cloud(&mut self, slot: Slot, viewers: bool) {
        let cloud = self.entities.cloud_mut(slot);
        if cloud.removed || cloud.waiting() && cloud.age != 1 {
            return;
        }
        // A cloud reports its turn with its next change of size or wait state.
        if cloud.age > 0 && std::mem::take(&mut cloud.turned) && viewers {
            let entity_id = cloud.id;
            let [yaw, pitch] = cloud.rotation;
            let on_ground = cloud.on_ground;
            self.broadcast_entity(
                entity_id,
                encode(&play::MoveEntityRot {
                    entity_id,
                    yaw,
                    pitch,
                    on_ground,
                }),
            );
        }
        if viewers {
            self.send_cloud_size(slot);
        }
    }

    pub(super) fn send_cloud_size(&self, slot: Slot) {
        let cloud = self.entities.cloud(slot);
        self.broadcast_entity(
            cloud.id,
            encode(&play::SetEntityData {
                entity_id: cloud.id,
                values: &[
                    (play::CLOUD_RADIUS, EntityData::Float(cloud.radius)),
                    (play::CLOUD_WAITING, EntityData::Bool(cloud.waiting())),
                ],
            }),
        );
    }
}

pub(super) fn pairing(cloud: &Cloud) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: cloud.id,
        uuid: uuid::Uuid::from_u128(cloud.uuid),
        kind: i32::from(EntityTypeId::from_name(cloud::NAME).unwrap().0),
        position: cloud.pos,
        yaw: cloud.rotation[0],
        pitch: cloud.rotation[1],
        head_yaw: 0.0,
        data: 0,
        velocity: cloud.saved.motion(),
    });
    let particle = if cloud.breath {
        EntityData::BreathParticle(1.)
    } else {
        let colour = potion::colour(&cloud.contents).unwrap_or(potion::WATER_COLOUR);
        EntityData::EffectParticle(colour as u32)
    };
    let data = encode(&play::SetEntityData {
        entity_id: cloud.id,
        values: &[
            (play::CLOUD_RADIUS, EntityData::Float(cloud.radius)),
            (play::CLOUD_WAITING, EntityData::Bool(cloud.waiting())),
            (play::CLOUD_PARTICLE, particle),
        ],
    });
    [add, data]
}

#[cfg(test)]
pub(super) mod tests;
