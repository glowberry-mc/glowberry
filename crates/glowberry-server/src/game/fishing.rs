//! Casting, hooking and reeling on the game thread. Network ids never
//! repeat, so a reused pool slot cannot inherit another entity's line.

use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, StaticRegistry, enchantments::ValueKind};
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, Hand, UseItem},
        play::{self, EntityData, GameMode},
    },
};
use uuid::Uuid;

use super::{Game, Player, effects::Living, items::position_sync, ray::Ray};
use crate::game::tables::{Cast, Stage, Who};
use crate::{
    block::Precipitation,
    enchantments,
    entity::{
        ITEMS, Slot,
        bobber::{self, Bobber, Ripple},
        mob::block_at,
        projectile::{angles, length_squared},
    },
    loot,
    world::{chunk::ChunkPos, vibrations::centre},
};

/// Where a hook is heard to land, and the block it struck if it was one.
enum Landing {
    Body([f64; 3]),
    Block(BlockPos, f64),
}

const ROD: &str = "minecraft:fishing_rod";

impl Player {
    fn holds_rod(&self) -> bool {
        self.inventory.main_hand().item().name() == ROD
            || self.inventory.off_hand().item().name() == ROD
    }
}

impl Game {
    pub(super) fn cut_line(&mut self, index: usize) {
        if let Some(id) = self.players[index].bobber.take()
            && let Some(slot) = self.entities.by_id(id.get())
        {
            self.entities.bobber_mut(slot).removed = true;
        }
    }

    pub(super) fn use_rod(&mut self, index: usize, packet: UseItem, hand_slot: usize) {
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
        let pos = player.position;
        let pitch = 0.4 / (0.8 + self.rng.next_f32() * 0.4);
        if let Some(id) = player.bobber.take()
            && let Some(slot) = self.entities.by_id(id.get())
        {
            self.world.caused_event(
                &self.rules,
                glowberry_data::game_event::ITEM_INTERACT_FINISH,
                pos,
                player.sneaking,
                player.cause(),
            );
            let cost = self.reel(index, slot, hand_slot);
            self.entities.bobber_mut(slot).removed = true;
            self.damage_held_item(index, packet.hand == Hand::Off, cost);
            self.entity_sound("minecraft:entity.fishing_bobber.retrieve", pos, 1.0, pitch);
            return;
        }

        let context = player.enchantment_context(&self.world);
        player
            .statistics
            .used(player.inventory.slot(hand_slot).item());
        let rod = player.inventory.slot(hand_slot);
        let mut hook = Bobber::cast(
            self.next_entity_id,
            player.entity_id,
            player.actor().eye_position(),
            player.yaw,
            player.pitch,
            &mut self.rng,
        );
        let mut bonus = |kind| {
            enchantments::modify(
                rod,
                enchantments::ANY,
                kind,
                0.0,
                context,
                Some(&mut self.rng),
            )
        };
        hook.lure = (bonus(ValueKind::FishingTimeReduction) * 20.0).max(0.0) as i32;
        hook.luck = bonus(ValueKind::FishingLuckBonus).max(0.0).floor();
        player.bobber = std::num::NonZeroI32::new(hook.id);
        self.next_entity_id += 1;
        self.entities.add_bobber(hook);
        self.world.caused_event(
            &self.rules,
            glowberry_data::game_event::ITEM_INTERACT_START,
            pos,
            player.sneaking,
            player.cause(),
        );
        self.entity_sound("minecraft:entity.fishing_bobber.throw", pos, 0.5, pitch);
    }

    fn reel(&mut self, index: usize, slot: Slot, hand_slot: usize) -> u16 {
        let hook = self.entities.bobber(slot);
        let player = &self.players[index];
        let [x, y, z] = player.position;
        if hook.removed || !hook.in_range(player.position) {
            return 0;
        }
        let pos = hook.pos;
        let mut pull = [x - pos[0], y - pos[1], z - pos[2]].map(|v| v * 0.1);
        let grounded = hook.grounded();
        let cost = if let Some(target) = hook.target() {
            let id = hook.id;
            let cost = self.pull_target(target, pull);
            if cost != 0 {
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 31,
                    }),
                );
            }
            cost
        } else if hook.biting() {
            let at = block_at(pos);
            let biome = self.world.biome([at.x, at.y, at.z]);
            let stacks = loot::catch(
                &mut self.world,
                player.inventory.slot(hand_slot),
                hook.luck + player.luck(),
                hook.open,
                biome,
                Stage::when(|| {
                    let cast = Cast::around(&self.players, &self.entities);
                    Stage::new(cast.by(Who::Slot(&self.entities, slot)))
                        .at(pos)
                        .with(player.inventory.slot(hand_slot))
                }),
            )
            .unwrap_or_else(loot::Stock::take);
            let distance = length_squared([x - pos[0], y - pos[1], z - pos[2]]).sqrt();
            pull[1] += 0.08 * distance.sqrt();
            for stack in stacks {
                self.trigger(
                    index,
                    "minecraft:fishing_rod_hooked",
                    super::advancements::Event {
                        item: Some(&stack),
                        ..Default::default()
                    },
                );
                if glowberry_data::tags::item::FISHES.contains(stack.item().0) {
                    self.players[index]
                        .statistics
                        .custom(glowberry_data::custom_stat::FISH_CAUGHT);
                }
                self.spawn_item(pos, pull, stack, 0, None);
                let xp = self.entities.bobber_mut(slot).random.between(1, 6);
                self.add_experience_orb([x, y + 0.5, z + 0.5], xp);
            }
            1
        } else {
            0
        };
        // Contact with the bottom changes the wear even on a successful catch.
        if grounded { 2 } else { cost }
    }

    fn pull_target(&mut self, id: i32, pull: [f64; 3]) -> u16 {
        if self
            .players
            .iter()
            .any(|p| p.entity_id == id && hookable(p))
        {
            // The hooked player's client applies the pull on bobber event 31.
            // Sending a motion packet as well would pull them twice.
            return 5;
        }
        let Some(slot) = self
            .entities
            .by_id(id)
            .filter(|&s| self.entities.bounds(s).is_some())
        else {
            return 0;
        };
        if slot.pool() == crate::entity::STANDS {
            self.entities.stand_mut(slot).push(pull);
            return 5;
        }
        let (velocity, cost) = if slot.is_mob() {
            let mob = self.entities.mob_mut(slot);
            mob.sync.mark_urgent();
            (&mut mob.vel, 5)
        } else if slot.pool() == ITEMS {
            let item = self.entities.item_mut(slot);
            item.sync.urgent = true;
            (&mut item.vel, 3)
        } else if slot.pool() == crate::entity::FRAMES {
            (&mut self.entities.frame_mut(slot).velocity, 5)
        } else if slot.pool() == crate::entity::PAINTINGS {
            (&mut self.entities.painting_mut(slot).velocity, 5)
        } else {
            // The rod wears even if what it caught stays put.
            return if slot.is_fixture() { 5 } else { 0 };
        };
        for (speed, delta) in velocity.iter_mut().zip(pull) {
            *speed += delta;
        }
        cost
    }

    pub(super) fn tick_bobber(&mut self, slot: Slot) {
        let hook = self.entities.bobber(slot);
        if hook.removed {
            return;
        }
        let before = hook.pos;
        let id = hook.id;
        let old = (hook.target(), hook.biting());
        let Some(owner) = self.players.iter().position(|p| {
            p.entity_id == hook.owner && p.bobber.is_some_and(|line| line.get() == id)
        }) else {
            self.entities.bobber_mut(slot).removed = true;
            return;
        };
        let player = &self.players[owner];
        if hook.expired()
            || !hookable(player)
            || !player.holds_rod()
            || !hook.in_range(player.position)
            || !self
                .world
                .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            self.cut_line(owner);
            return;
        }
        if hook.ticks == 0 {
            self.shot_event(player.uuid.as_u128(), before);
        }
        let hook = self.entities.bobber(slot);
        if let Some(target) = hook.target() {
            let attach = |bounds: Aabb| {
                std::array::from_fn(|i| {
                    bounds.min[i] + (bounds.max[i] - bounds.min[i]) * if i == 1 { 0.8 } else { 0.5 }
                })
            };
            let point = self
                .entities
                .by_id(target)
                .and_then(|at| {
                    let mut point = attach(self.entities.bounds(at)?);
                    // Hanging entities use their nominal half-block height above the anchor.
                    if matches!(at.pool(), crate::entity::FRAMES | crate::entity::PAINTINGS) {
                        point[1] = self.entities.identity(at).2[1] + 0.4;
                    }
                    Some(point)
                })
                .or_else(|| {
                    self.players
                        .iter()
                        .find(|p| p.entity_id == target && hookable(p))
                        .map(|player| attach(player.hitbox()))
                });
            self.entities.bobber_mut(slot).follow(point);
        } else {
            let at = block_at(before);
            let above = BlockPos::new(at.x, at.y + 1, at.z);
            // Water catches the hook before anything it might touch.
            let (mut target, mut landing) =
                if hook.flying() && !self.world.block(at).data().fluid.is_water() {
                    self.hook_target(hook)
                } else {
                    (None, None)
                };
            let deflector = target
                .and_then(|id| self.entities.by_id(id))
                .filter(|slot| slot.is_mob())
                .map(Living::Mob)
                .filter(|&mob| self.deflects(mob));
            if deflector.is_some() {
                (target, landing) = (None, None);
                self.entities.bobber_mut(slot).bounce();
            }
            if let Some(Landing::Block(_, fraction)) = &landing {
                // Even a hook already touching the face travels a thousandth
                // of its path for the squared distance used as its speed.
                let fraction = fraction.max(0.001);
                let velocity = &mut self.entities.bobber_mut(slot).velocity;
                let scale = length_squared(*velocity).sqrt() * fraction * fraction;
                *velocity = velocity.map(|v| v * scale);
            }
            let rain = self.world.rains_at(above)
                && self.world.precipitation_at_surface(at) == Some(Precipitation::Rain);
            let sky = self.world.sees_sky(above);
            let (ripple, surfaces) =
                self.entities
                    .bobber_mut(slot)
                    .step(&self.world, target, rain, sky);
            self.bubble_particles(surfaces);
            if let Some(ripple) = ripple {
                self.fishing_ripple(id, before, ripple);
            }
            if let Some(landing) = landing {
                let (at, struck) = match landing {
                    Landing::Body(point) => (point, None),
                    Landing::Block(pos, _) => (centre(pos), Some(self.world.block(pos))),
                };
                let event = glowberry_data::game_event::PROJECTILE_LAND;
                self.world.game_event(&self.rules, event, at, false, struck);
            }
            if let Some(mob) = deflector {
                self.deflect_sound(mob);
                let motion = encode(&play::SetEntityMotion {
                    entity_id: id,
                    velocity: self.entities.bobber(slot).velocity,
                });
                self.broadcast_entity(id, motion);
            }
        }
        self.entities.refile(slot, before);
        self.body_came_down(slot, before, self.entities.bobber(slot).grounded());
        let hook = self.entities.bobber(slot);
        if old != (hook.target(), hook.biting()) {
            self.broadcast_entity(id, metadata(hook));
        }
    }

    /// Clip against blocks first, then pick the closest body along the remaining segment.
    /// The second value is where anyone listening hears it land, and on which block.
    fn hook_target(&self, hook: &Bobber) -> (Option<i32>, Option<Landing>) {
        let end = std::array::from_fn(|i| hook.pos[i] + hook.velocity[i]);
        let ray = Ray::between(hook.pos, end);
        // One that has come to rest touches what it lies on without landing again.
        let wall = (hook.velocity != [0.0; 3])
            .then(|| ray.projectile_face(&self.world, hook.fall))
            .flatten();
        let mut stop = wall.map_or(1.0, |(_, _, t)| t);
        let landing = wall.map(|(at, _, fraction)| Landing::Block(at, fraction));
        let mut result = (None, landing);
        // The third flight tick is the first with extra reach. Only completed ticks count here.
        let margin = f64::from((f32::from(hook.ticks.saturating_sub(1)) / 20.0).min(0.3));
        let mut consider = |id: i32, bounds: Aabb| {
            if id == hook.owner && !hook.returning {
                return;
            }
            let area = Aabb {
                min: bounds.min.map(|v| v - margin),
                max: bounds.max.map(|v| v + margin),
            };
            if let Some(t) = ray.entry(&area)
                && t <= stop
            {
                stop = t;
                result = (Some(id), Some(Landing::Body(ray.point(t))));
            }
        };
        for player in self.players.iter().filter(|p| hookable(p)) {
            consider(player.entity_id, player.hitbox());
        }
        let area = Aabb {
            min: std::array::from_fn(|i| hook.pos[i].min(end[i]) - 1.0),
            max: std::array::from_fn(|i| hook.pos[i].max(end[i]) + 1.0),
        };
        self.entities.visit_sections(&area, |slot| {
            if (slot.is_mob()
                || slot.pool() == ITEMS
                || slot.is_fixture()
                || slot.pool() == crate::entity::STANDS && !self.entities.intangible(slot))
                && let Some(bounds) = self.entities.bounds(slot)
            {
                consider(self.entities.identity(slot).0, bounds);
            }
        });
        result
    }

    fn fishing_ripple(&mut self, id: i32, pos: [f64; 3], ripple: Ripple) {
        if let Ripple::Bite(pitch) = ripple {
            self.entity_sound("minecraft:entity.fishing_bobber.splash", pos, 0.25, pitch);
        }
        let send = |name, position, delta, count, speed| {
            let particle_id = StaticRegistry::get("minecraft:particle_type")
                .unwrap()
                .id_of(name)
                .unwrap() as i32;
            self.broadcast_entity(
                id,
                encode(&play::LevelParticles {
                    particle_id,
                    override_limiter: false,
                    always_show: false,
                    uniform: false,
                    position,
                    delta,
                    speed,
                    count,
                }),
            );
        };
        match ripple {
            Ripple::Splash(point, count) => {
                send("minecraft:splash", point, [0.1, 0.0, 0.1], count, 0.0)
            }
            Ripple::Wake {
                pos: point,
                direction: [dx, dz],
                bubble,
            } => {
                if bubble {
                    let [x, y, z] = point;
                    send("minecraft:bubble", [x, y - 0.1, z], [dx, 0.1, dz], 1, 0.0);
                }
                // A zero count gives one particle a velocity instead of a random spread.
                for side in [0.04, -0.04] {
                    send(
                        "minecraft:fishing",
                        point,
                        [dz * side, 0.01, -dx * side],
                        0,
                        1.0,
                    );
                }
            }
            Ripple::Bite(_) => {
                let [x, y, z] = pos;
                for name in ["minecraft:bubble", "minecraft:fishing"] {
                    send(name, [x, y + 0.5, z], [0.25, 0.0, 0.25], 6, 0.2);
                }
            }
        }
    }

    pub(super) fn sync_bobber(&self, slot: Slot, viewers: bool) {
        let hook = self.entities.bobber(slot);
        if viewers && !hook.removed && hook.target().is_none() && hook.ticks.is_multiple_of(5) {
            self.broadcast_entity(
                hook.id,
                position_sync(hook.id, hook.pos, angles(hook.velocity), hook.grounded()),
            );
            self.broadcast_entity(
                hook.id,
                encode(&play::SetEntityMotion {
                    entity_id: hook.id,
                    velocity: hook.velocity,
                }),
            );
        }
    }
}

fn hookable(player: &Player) -> bool {
    !player.vitals.is_dead() && player.game_mode != GameMode::Spectator
}

fn metadata(hook: &Bobber) -> Bytes {
    encode(&play::SetEntityData {
        entity_id: hook.id,
        values: &[
            (
                play::BOBBER_TARGET,
                EntityData::VarInt(hook.target().map_or(0, |id| id + 1)),
            ),
            (play::BOBBER_BITING, EntityData::Bool(hook.biting())),
        ],
    })
}

pub(super) fn pairing(hook: &Bobber) -> [Bytes; 2] {
    let [yaw, pitch] = angles(hook.velocity);
    let add = encode(&play::AddEntity {
        entity_id: hook.id,
        uuid: Uuid::from_u128(hook.uuid),
        kind: i32::from(EntityTypeId::from_name(bobber::NAME).unwrap().0),
        position: hook.pos,
        yaw,
        pitch,
        head_yaw: yaw,
        data: hook.owner,
        velocity: hook.velocity,
    });
    [add, metadata(hook)]
}

#[cfg(test)]
mod tests;
