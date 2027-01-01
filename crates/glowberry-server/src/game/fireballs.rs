//! Ball projectiles on the game thread: flight, impacts and tracking.

mod guided;

use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, tags};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{BlockPos, Hand, UseItem},
        play::{self, EntityData, GameMode},
    },
};
use uuid::Uuid;

use super::{
    Game, Player,
    effects::Living,
    explosion::{Explosion, Interaction, Source},
    fixtures::Force,
    pearls::Ticket,
    projectiles::{HitSource, Shot},
    ray::Ray,
};
use crate::{
    block::flags,
    entity::{
        BOATS, CARTS, FIREBALLS, ICE_BALLS, LARGE_FIREBALLS, Slot, WIND_CHARGES,
        current::Immersion,
        fireball::{self, Blast, Fireball},
        intersects,
        projectile::{self, RocketFlight, Thrown, length_squared},
    },
    vitals::DamageKind,
};

#[derive(Clone, Copy)]
enum Struck {
    /// With the part of its body that was hit.
    Living(Living, u8),
    /// A fixture, or anything else that isn't alive.
    Thing(Slot),
}

#[derive(Clone, Copy)]
pub(super) enum Impact {
    Direct(Living),
    /// A vehicle, frame, painting or cushion.
    Object,
    Block(
        glowberry_protocol::packets::block::BlockPos,
        glowberry_data::property::Direction,
    ),
    Air,
}

pub(super) fn rocket(
    stack: &glowberry_protocol::item::ItemStack,
    flight: RocketFlight,
    rng: &mut crate::rng::Rng,
) -> Thrown {
    use glowberry_protocol::item::{Component, ComponentValue};
    let duration = match crate::enchantments::component(stack, "minecraft:fireworks") {
        Some(Some(Component::Other(ComponentValue::Record(fields)))) => match fields.first() {
            Some(ComponentValue::VarInt(n)) => (*n).clamp(0, 255) as u16,
            _ => 0,
        },
        _ => 1,
    };
    Thrown::Rocket {
        flight,
        age: 0,
        lifetime: 10 * (duration + 1) + rng.below(6) as u16 + rng.below(7) as u16,
    }
}

impl Game {
    pub(super) fn use_rocket(&mut self, index: usize, hand: Hand, launch: Option<[f64; 3]>) {
        let player = &mut self.players[index];
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || player.awaiting_teleport.is_some()
        {
            return;
        }
        let stack = player
            .inventory
            .slot(super::bows::hand_slot(player, hand))
            .with_count(1);
        let mut ball = Fireball::new(
            crate::host::uuid().as_u128(),
            launch.unwrap_or(player.position),
            [0.; 3],
        );
        ball.id = self.next_entity_id;
        self.next_entity_id += 1;
        ball.owner = player.uuid.as_u128();
        ball.owner_id = player.entity_id;
        let flight = if launch.is_some() {
            RocketFlight::Rising
        } else {
            RocketFlight::Attached
        };
        ball.throw(rocket(&stack, flight, &mut self.rng));
        ball.carry(&stack);
        let mut drift = || (self.rng.next_f64() - self.rng.next_f64()) * 0.002297;
        ball.velocity = [drift(), 0.05, drift()];
        self.entities.add_fireball(ball);
        player.statistics.used(stack.item());
        player.inventory.consume(hand == Hand::Off, 1);
    }

    pub(super) fn use_throwable(
        &mut self,
        index: usize,
        packet: UseItem,
        slot: usize,
        kind: Thrown,
    ) {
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
        let stack = player.inventory.slot(slot).clone();
        let (group, ticks) = super::cooldowns::settings(&stack);
        player.yaw = packet.yaw % 360.0;
        player.pitch = packet.pitch.clamp(-90.0, 90.0);
        let (sy, cy) = player.yaw.to_radians().sin_cos();
        let cp = player.pitch.to_radians().cos();
        let bottle = matches!(kind, Thrown::Bottle | Thrown::Splash | Thrown::Lingering);
        let sp = (player.pitch - if bottle { 20.0 } else { 0.0 })
            .to_radians()
            .sin();
        let mut position = player.actor().eye_position();
        if kind != Thrown::Wind {
            position[1] -= f64::from(0.1_f32);
        }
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
            speed: match kind {
                Thrown::Bottle => 0.7,
                Thrown::Splash | Thrown::Lingering => 0.5,
                _ => 1.5,
            },
            spread: 1.0,
            base_damage: 0.0,
            critical: false,
            pickup: crate::entity::arrow::Pickup::Disallowed,
            ammunition: ammunition.clone(),
            weapon: ammunition,
        };
        player.statistics.used(shot.ammunition.item());
        let origin = player.position;
        if player.game_mode != GameMode::Creative {
            player.inventory.consume(
                packet.hand == glowberry_protocol::packets::block::Hand::Off,
                1,
            );
        }
        let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
        let sound = match kind {
            Thrown::Ice => "minecraft:entity.ice_ball.throw",
            Thrown::Spit => unreachable!("spit is not an item"),
            Thrown::Snow => "minecraft:entity.snowball.throw",
            Thrown::Egg(_) => "minecraft:entity.egg.throw",
            Thrown::Pearl => "minecraft:entity.ender_pearl.throw",
            Thrown::Bottle => "minecraft:entity.experience_bottle.throw",
            Thrown::Splash => "minecraft:entity.splash_potion.throw",
            Thrown::Lingering => "minecraft:entity.lingering_potion.throw",
            Thrown::Wind => "minecraft:entity.wind_charge.throw",
            Thrown::Gust => unreachable!("only a breeze shoots its charges"),
            Thrown::Rocket { .. } => unreachable!("rockets are not thrown by hand"),
        };
        let source = match kind {
            Thrown::Ice | Thrown::Egg(_) | Thrown::Splash => play::SoundSource::Players,
            _ => play::SoundSource::Neutral,
        };
        self.entity_sound_from(sound, origin, 0.5, pitch, source as i32);
        self.launch_projectile(kind.projectile(), shot);
        self.players[index].start_cooldown(group, ticks);
    }

    /// Whether shots bounce off `victim`, at half their speed.
    pub(super) fn deflects(&self, victim: Living) -> bool {
        tags::entity_type::DEFLECTS_PROJECTILES.contains(victim.entity_type(self).0)
    }

    pub(super) fn deflect_sound(&mut self, victim: Living) {
        if let Living::Mob(slot) = victim
            && !self.entities.mob(slot).flags.silent()
        {
            let hostile = play::SoundSource::Hostile as i32;
            self.attached_sound(slot, "minecraft:entity.breeze.deflect", hostile, 1., None);
        }
    }

    /// Sends a fireball from `position` along `direction`.
    pub(super) fn launch_small_fireball(
        &mut self,
        owner: (i32, u128),
        position: [f64; 3],
        direction: [f64; 3],
    ) -> Slot {
        self.launch_fireball(owner, position, direction, None)
    }

    pub(super) fn launch_large_fireball(
        &mut self,
        owner: (i32, u128),
        position: [f64; 3],
        direction: [f64; 3],
        power: i8,
    ) {
        self.launch_fireball(owner, position, direction, Some(Blast::Fireball(power)));
    }

    pub(super) fn launch_fireball(
        &mut self,
        owner: (i32, u128),
        position: [f64; 3],
        direction: [f64; 3],
        blast: Option<Blast>,
    ) -> Slot {
        let mut fireball = Fireball::new(crate::host::uuid().as_u128(), position, direction);
        fireball.payload = fireball::Payload::Ball {
            blast,
            show_item: false,
            power: fireball::DEFAULT_POWER,
        };
        self.release(owner, fireball)
    }

    pub(super) fn release(&mut self, owner: (i32, u128), mut fireball: Fireball) -> Slot {
        fireball.id = self.next_entity_id;
        self.next_entity_id += 1;
        (fireball.owner_id, fireball.owner) = owner;
        self.entities.add_fireball(fireball)
    }

    pub(super) fn deflect_fireball(&mut self, index: usize, id: i32) -> bool {
        let Some(slot) = self.entities.by_id(id).filter(|&slot| {
            slot.pool() == FIREBALLS
                || self.entities.is_guided(slot)
                || matches!(slot.pool(), LARGE_FIREBALLS | WIND_CHARGES)
                    && EntityTypeId::from_name(self.entities.fireball(slot).name())
                        .is_some_and(|ty| tags::entity_type::REDIRECTABLE_PROJECTILE.contains(ty.0))
        }) else {
            return false;
        };
        let player = &self.players[index];
        let fireball = self.entities.fireball_mut(slot);
        if player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || fireball.removed
            || !player.tracking.contains(&id)
            || !player.attack_reaches(fireball.hitbox())
        {
            return true;
        }
        let at = player.position;
        if fireball.guided() {
            self.swat_bullet(index, slot);
            return true;
        }
        if slot.pool() == FIREBALLS
            || fireball
                .thrown()
                .is_some_and(|kind| fireball.flight_ticks < kind.unturnable_ticks())
        {
            self.dull_thud(at);
            return true;
        }
        let (sy, cy) = f64::from(player.yaw).to_radians().sin_cos();
        let (sp, cp) = f64::from(player.pitch).to_radians().sin_cos();
        fireball.velocity = [-sy * cp, -sp, cy * cp];
        fireball.set_power(fireball::DEFAULT_POWER);
        fireball.owner = player.uuid.as_u128();
        fireball.owner_id = player.entity_id;
        // Redirecting a fireball changes its owner but preserves LeftOwner.
        if fireball.thrown().is_some() {
            fireball.left_owner = false;
        }
        // The next tracking pass includes the move since the last regular send.
        self.entities.tracking_mut(slot).urgent = true;
        self.dull_thud(at);
        true
    }

    /// Returns false when the shot has no turn, including while a pearl waits for terrain.
    pub(super) fn tick_fireball(&mut self, slot: Slot) -> bool {
        let fireball = self.entities.fireball(slot);
        let before = fireball.pos;
        if fireball.removed {
            return false;
        }
        if matches!(
            fireball.thrown(),
            Some(Thrown::Rocket {
                flight: RocketFlight::Attached,
                ..
            })
        ) {
            let Some(pilot) = self
                .players
                .iter_mut()
                .find(|p| p.entity_id == fireball.owner_id && !p.vitals.is_dead())
            else {
                self.entities.fireball_mut(slot).removed = true;
                return false;
            };
            let ball = self.entities.fireball_mut(slot);
            ball.velocity = pilot.boost_glider();
            ball.pos = pilot.position;
            if pilot.gliding() {
                // The rocket trails beside the glider's dominant arm.
                let side = match pilot.client.main_hand {
                    glowberry_protocol::packets::config::MainHand::Right => 1.,
                    glowberry_protocol::packets::config::MainHand::Left => -1.,
                };
                let angle = f64::from((10. - side * pilot.yaw).to_radians());
                ball.pos[0] -= f64::from(side * crate::block::table_cos(angle)) * 0.5;
                ball.pos[2] += f64::from(crate::block::table_sin(angle)) * 0.5;
            }
            let shot = std::mem::replace(&mut ball.has_been_shot, true);
            if !shot {
                let (owner, pos) = (ball.owner, ball.pos);
                self.shot_event(owner, pos);
            }
            self.tick_rocket(slot, false);
            self.entities.refile(slot, before);
            return true;
        }
        let ticket = fireball.player_pearl.then(|| Ticket::new(fireball));
        if let Some(ticket) = ticket
            && !ticket.prepare(&mut self.world)
        {
            return false;
        }
        if fireball.owner_id == 0
            && fireball.owner != 0
            && let Some((id, _)) = self.fireball_shooter(fireball.owner)
        {
            self.entities.fireball_mut(slot).owner_id = id;
        }
        let fireball = self.entities.fireball_mut(slot);
        let first = fireball.flight_ticks == 0;
        let guided = fireball.guided();
        let rocket = matches!(fireball.thrown(), Some(Thrown::Rocket { .. }));
        // Bullets turn towards their target after the current nudges them.
        if guided || rocket {
            Immersion::of(&self.world, fireball.hitbox()).carry(&mut fireball.velocity);
        }
        if guided {
            self.steer_guided(slot);
            if self.entities.fireball(slot).removed {
                return false;
            }
        }
        let fireball = self.entities.fireball_mut(slot);
        // Shots that check water after moving still use air drag on launch.
        let wet = (!first || fireball.looks_ahead())
            && projectile::touches_water(&self.world, fireball.hitbox());
        // Spit travels one full step before gravity and drag affect the next.
        let spit = fireball.thrown() == Some(Thrown::Spit);
        // Nothing splashes on its first turn. Spit and bullets only look before
        // they move, everything else once it has.
        let splashed = fireball.looks_ahead() && fireball.soaked.enters(wet) && !first;
        // A thrown item already in a column gets a push before its launch
        // step as well as the one where that step ends.
        if first && !rocket && !spit && fireball.thrown().is_some_and(|kind| !kind.is_wind()) {
            crate::entity::physics::BlockContact::columns(
                &self.world,
                fireball.body(),
                &mut fireball.velocity,
            );
        }
        if !spit && !guided {
            fireball.accelerate(wet);
        }
        if !guided && fireball.velocity != [0.; 3] && fireball.thrown().is_none_or(Thrown::is_wind)
        {
            // Whatever flies under its own power slowly turns its back.
            let back = fireball.velocity.map(|axis| -axis);
            projectile::turn_towards(&mut fireball.rotation, back);
        }
        if splashed {
            self.body_splashes(slot);
        }
        let fireball = self.entities.fireball(slot);
        let end: [f64; 3] = std::array::from_fn(|axis| before[axis] + fireball.velocity[axis]);

        let ray = Ray::between(before, end);
        let block = ray.projectile_face(&self.world, fireball.fall);
        let border = ray.border_exit(
            self.world.border().bounds(),
            block.map_or(1., |(_, _, time)| time),
        );
        let stop = border.unwrap_or_else(|| block.map_or(end, |(_, _, time)| ray.point(time)));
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
        let projectile = (crate::block::ProjectileKind::Other, fireball.name(), owner);
        let large = fireball.blast().is_some();
        let thrown = fireball.thrown();
        let is_thrown = thrown.is_some();
        let hits_objects = matches!(fireball.payload, fireball::Payload::Ball { .. });
        let owner_id = fireball.owner_id;
        let hits_vehicles = is_thrown && !rocket;
        let mount =
            if (hits_objects || hits_vehicles) && !left_owner && self.entities.links.any_riders() {
                self.projectile_mount(owner_id)
            } else {
                None
            };
        let margin = fireball.hit_margin();
        let turned_back = |victim| thrown.is_none_or(Thrown::bounces) && self.deflects(victim);
        let mut hit: Option<(Struck, f64, f64)> = None;
        let mut consider = |victim, uuid: u128, position: [f64; 3], bounds: Aabb| {
            if (!left_owner && uuid == owner) || !intersects(&area, &bounds) {
                return;
            }
            if let Some(root) = mount {
                let seat = match victim {
                    Struck::Living(Living::Player(index), _) => {
                        self.entities.by_id(self.players[index].controls.vehicle)
                    }
                    Struck::Living(Living::Mob(slot) | Living::Stand(slot), _)
                    | Struck::Thing(slot) => Some(slot),
                };
                if seat.is_some_and(|slot| self.entities.root(slot) == root) {
                    return;
                }
            }
            let distance =
                length_squared(std::array::from_fn(|axis| position[axis] - before[axis]));
            let inflated = Aabb {
                min: bounds.min.map(|v| v - margin),
                max: bounds.max.map(|v| v + margin),
            };
            // A fireball must enter the box, even when dispensed inside a mob.
            if let Some(time) = (guided
                && (0..3).all(|axis| {
                    before[axis] > inflated.min[axis] && before[axis] < inflated.max[axis]
                })
                && !matches!(victim, Struck::Living(it, _) if self.deflects(it)))
            .then_some(0.0)
            .or_else(|| {
                if hits_vehicles {
                    path.projectile_entry(&inflated)
                } else {
                    path.entry(&inflated)
                }
            }) {
                let order = if large || is_thrown { time } else { distance };
                if hit.is_none_or(|(_, _, best)| order < best) {
                    hit = Some((victim, time, order));
                }
            }
        };
        for (index, player) in self.players.iter().enumerate() {
            if !player.vitals.is_dead() && player.game_mode != GameMode::Spectator {
                consider(
                    Struck::Living(Living::Player(index), 0),
                    player.uuid.as_u128(),
                    player.position,
                    player.hitbox(),
                );
            }
        }
        // Thrown items never stop a projectile, and a farm files them by
        // the hundred in one section: pass whole runs of them by instead
        // of asking each one. Everything else is considered as before.
        let thrown_item = |other: Slot| matches!(other.pool(), ICE_BALLS..=WIND_CHARGES);
        let check = |other: Slot| {
            if other.is_mob() {
                let mob = self.entities.mob(other);
                if mob.health > 0.0 && mob.death_ticks < 20 && mob.ty.hooks.parts.is_none() {
                    let victim = Struck::Living(Living::Mob(other), 0);
                    consider(victim, mob.uuid.as_u128(), mob.pos, mob.bbox());
                }
            } else if other.pool() == crate::entity::STANDS && !self.entities.intangible(other) {
                let stand = self.entities.stand(other);
                let victim = Struck::Living(Living::Stand(other), 0);
                consider(victim, stand.uuid, stand.pos, stand.bounds());
            } else if (self.entities.is_hanging_target(other)
                || hits_objects && other.is_object()
                || hits_vehicles && matches!(other.pool(), BOATS | CARTS)
                || thrown.is_some_and(|kind| !kind.is_wind()) && self.entities.is_guided(other))
                && let Some(bounds) = self.entities.bounds(other)
            {
                let (_, uuid, pos) = self.entities.identity(other);
                consider(Struck::Thing(other), uuid, pos, bounds);
            }
        };
        self.entities
            .visit_sections_skipping(&area, thrown_item, check);
        self.entities.visit_parts(&area, |other, part, bounds| {
            let victim = Struck::Living(Living::Mob(other), part);
            let uuid = self.entities.mob(other).uuid.as_u128();
            consider(victim, uuid, super::projectiles::foot(&bounds), bounds);
        });

        let deflector = hit
            .and_then(|(struck, time, _)| match struck {
                Struck::Living(victim, _) => Some((victim, path.point(time))),
                Struck::Thing(_) => None,
            })
            .filter(|&(victim, _)| turned_back(victim));
        if !self.entities.fireball(slot).has_been_shot {
            // Spit, bullets and rockets are heard before they move.
            let early = spit || guided || rocket;
            let at = if early {
                before
            } else if hits_vehicles {
                hit.map_or(stop, |(_, time, _)| path.point(time))
            } else {
                stop
            };
            self.shot_event(owner, at);
        }
        let fireball = self.entities.fireball_mut(slot);
        fireball.has_been_shot = true;
        if spit {
            projectile::turn_towards(&mut fireball.rotation, fireball.velocity);
            fireball
                .accelerate(wet || crate::entity::physics::enclosed(&self.world, fireball.body()));
        }
        // Whether it has pressed what it is in, for those that fly on.
        let mut arrived = false;
        if let Some((victim, at)) = deflector {
            // Spit makes the sound but flies on.
            if spit {
                fireball.pos = end;
            } else {
                fireball.pos = at;
                fireball.velocity = fireball.velocity.map(|axis| axis * -0.5);
                fireball.set_power(fireball.power() * 0.5);
                arrived = true;
                self.ball_arrives(slot, first, before);
            }
            self.entities.tracking_mut(slot).urgent = true;
            self.deflect_sound(victim);
        } else if rocket {
            // Thrust survives the move even when the block shortens it.
            let wanted = fireball.snare.scale(fireball.velocity);
            let movement = crate::entity::physics::collide_body(
                &self.world,
                &bounds,
                wanted,
                fireball.fall,
                false,
            );
            fireball.pos = std::array::from_fn(|i| before[i] + movement.delta[i]);
            fireball.on_ground = movement.landed(wanted[1]);
            fireball.hit_wall = movement.collided[0] || movement.collided[2];
            fireball.fall = crate::entity::physics::fall_after(
                fireball.fall,
                movement.delta[1],
                fireball.on_ground,
            );
            let mut speed = fireball.velocity;
            let contact = crate::entity::physics::BlockContact::slides(
                &self.world,
                fireball.body(),
                [movement.delta, wanted],
                false,
                &mut speed,
            );
            fireball.snare = contact.snare;
            if !fireball.on_ground && contact.breaks_fall() {
                fireball.fall = (-movement.delta[1]).max(0.);
            }
            let hit_rocket = hit.is_some() || (block.is_some() && fireball.stars() != 0);
            self.entities.tracking_mut(slot).urgent |= hit.is_some() || block.is_some();
            arrived = true;
            self.ball_arrives(slot, first, before);
            if hit.is_none()
                && let Some((pos, face, _)) = block
            {
                self.hit_target_block((pos, face), stop, 8, false, projectile);
            }
            self.tick_rocket(slot, hit_rocket);
            // Without a star it carries on, and lands again every tick.
            if let Some((_, time, _)) = hit {
                self.ball_lands(path.point(time));
            } else if let Some((pos, ..)) = block {
                self.lands_on(pos);
            }
        } else if let Some((Struck::Thing(target), time, _)) = hit {
            self.entities.fireball_mut(slot).pos = if spit && self.entities.is_guided(target) {
                end
            } else {
                path.point(time)
            };
            self.ball_arrives(slot, first, before);
            self.strike_with(slot, target, before);
            if spit {
                self.entities.fireball_mut(slot).pos = end;
            }
        } else if let Some((Struck::Living(victim, part), time, _)) = hit {
            fireball.pos = if guided { end } else { path.point(time) };
            self.ball_arrives(slot, first, before);
            if let Some(kind) = thrown {
                if !matches!(kind, Thrown::Bottle | Thrown::Splash | Thrown::Lingering) {
                    self.thrown_hit(slot, victim, part, kind);
                }
                if spit {
                    self.ball_lands(path.point(time));
                    self.entities.fireball_mut(slot).pos = end;
                } else {
                    self.break_throwable(slot, kind, Impact::Direct(victim), before);
                }
            } else {
                self.fireball_hits(slot, victim, part);
            }
            if guided {
                // It flies on a little, but is heard where they met.
                self.ball_lands(path.point(time));
                self.world.game_event(
                    &self.rules,
                    glowberry_data::game_event::ENTITY_DAMAGE,
                    end,
                    false,
                    None,
                );
            }
        } else if border.is_some() {
            fireball.pos = stop;
            self.ball_arrives(slot, first, before);
            if let Some(kind) = thrown {
                self.break_throwable(slot, kind, Impact::Air, before);
            } else if large {
                let cause = self.fireball_shooter(owner).map(|(id, _)| id);
                self.explode_fireball(slot, cause);
            } else {
                self.entities.fireball_mut(slot).removed = true;
            }
        } else if let Some((pos, face, _)) = block {
            fireball.pos = stop;
            self.ball_arrives(slot, first, before);
            if let Some(kind) = thrown {
                // Struck block reacts first (targets, chorus flowers, pots),
                // then the projectile bursts or splashes. Only wind charges
                // defer the struck block's drops so their burst does not
                // fling the item just broken loose, while an egg hatching on
                // a chorus flower still spawns the drop before the chick.
                let mut deferred_drops = Vec::new();
                let score = if kind.is_wind() {
                    self.hit_target_block_deferring_drops(
                        (pos, face),
                        stop,
                        8,
                        false,
                        projectile,
                        &mut deferred_drops,
                    )
                } else {
                    self.hit_target_block((pos, face), stop, 8, false, projectile)
                };
                if let Some(score) = score {
                    self.target_criteria(slot, stop, score);
                }
                self.break_throwable(slot, kind, Impact::Block(pos, face), before);
                if !deferred_drops.is_empty() {
                    self.apply_effects(deferred_drops);
                }
            } else {
                let small = !guided && slot.pool() != LARGE_FIREBALLS;
                if let Some(score) = self.hit_target_block((pos, face), stop, 8, small, projectile)
                {
                    self.target_criteria(slot, stop, score);
                }
                if small {
                    self.fireball_lights(slot, crate::block::relative(pos, face));
                }
                self.lands_on(pos);
                if guided {
                    self.break_guided(slot, false);
                } else if slot.pool() == LARGE_FIREBALLS {
                    let cause = self.fireball_shooter(owner).map(|(id, _)| id);
                    self.explode_fireball(slot, cause);
                }
            }
        } else {
            fireball.pos = end;
        }
        let fireball = self.entities.fireball_mut(slot);
        if !spit && thrown.is_some_and(|kind| !kind.is_wind()) {
            projectile::turn_towards(&mut fireball.rotation, fireball.velocity);
        }
        fireball.removed |= fireball.pos[1] < f64::from(self.world.min_y() - 64);
        if !fireball.removed
            && let Some(kind) = fireball.thrown().filter(|kind| kind.is_wind())
            && fireball.pos[1] > f64::from(self.world.max_y() + 30)
        {
            self.break_throwable(slot, kind, Impact::Air, before);
        }
        let fireball = self.entities.fireball_mut(slot);
        if !fireball.removed && !rocket && !guided {
            let immersion = Immersion::of(&self.world, fireball.hitbox());
            immersion.carry(&mut fireball.velocity);
            if immersion.water().is_some() {
                fireball.fall = 0.;
            }
        }
        let fireball = self.entities.fireball(slot);
        if !arrived && !spit && !fireball.removed {
            self.ball_arrives(slot, first, before);
        }
        let fireball = self.entities.fireball_mut(slot);
        if let Some(ticket) = ticket {
            self.views_changed |= fireball.removed || ticket.advance(fireball);
        }
        if !fireball.removed && !fireball.left_owner {
            self.update_left_owner(slot, mount);
        }
        self.entities.refile(slot, before);
        true
    }

    /// Splashes in and presses what is where it has got to, which comes before
    /// whatever it hits there. Spit passes plates by.
    fn ball_arrives(&mut self, slot: Slot, first: bool, before: [f64; 3]) {
        if !self.entities.fireball(slot).checks_contacts() {
            return;
        }
        self.press_in_flight(slot, before);
        let fireball = self.entities.fireball_mut(slot);
        if !matches!(fireball.thrown(), Some(Thrown::Rocket { .. })) {
            let delta = std::array::from_fn(|i| fireball.pos[i] - before[i]);
            let contact = crate::entity::physics::BlockContact::flight(
                &self.world,
                fireball.body(),
                delta,
                &mut fireball.velocity,
            );
            fireball.fall = contact.after_flight(fireball.fall, delta[1]);
            self.entities.tracking_mut(slot).powder = contact.powder;
            self.bubble_particles(contact.surfaces);
        }
        let fireball = self.entities.fireball_mut(slot);
        // A small fireball starts burning after its first move.
        if !first && slot.pool() == FIREBALLS {
            let owner = fireball.owner;
            let (bounds, pos) = (fireball.body(), fireball.pos);
            self.douse_shot(owner, bounds, before, pos);
        }
        let fireball = self.entities.fireball_mut(slot);
        if fireball.looks_ahead() {
            if fireball.fall > 0. && projectile::touches_water(&self.world, fireball.body()) {
                fireball.fall = 0.;
            }
            return;
        }
        let wet = projectile::touches_water(&self.world, fireball.body());
        if wet {
            fireball.fall = 0.;
        }
        if fireball.soaked.enters(wet) && !first {
            self.body_splashes(slot);
        }
    }

    /// A solid object stops the shot. Spit carries on through fixtures.
    fn strike_with(&mut self, slot: Slot, target: Slot, before: [f64; 3]) {
        let ball = self.entities.fireball(slot);
        let (kind, blast) = (ball.thrown(), ball.blast());
        let owner = self.fireball_shooter(ball.owner).map(|(id, _)| id);
        let harmless = match kind {
            Some(Thrown::Bottle | Thrown::Splash | Thrown::Lingering) => true,
            Some(Thrown::Spit) => owner.is_none(),
            _ => ball.spares_objects(),
        };
        if let Some(kind) = kind
            && matches!(target.pool(), BOATS | CARTS)
        {
            match kind {
                Thrown::Bottle | Thrown::Splash | Thrown::Lingering => {}
                Thrown::Spit => {
                    self.vehicle_shot(target, slot, 1., DamageKind::Spit, owner);
                    self.ball_lands(self.entities.fireball(slot).pos);
                    return;
                }
                _ => {
                    let (damage, source) = if kind.is_wind() {
                        (1., DamageKind::WindCharge)
                    } else if kind == Thrown::Ice {
                        (ball.ice_damage(), DamageKind::Thrown)
                    } else {
                        (0., DamageKind::Thrown)
                    };
                    self.vehicle_shot(target, slot, damage, source, owner);
                }
            }
            return self.break_throwable(slot, kind, Impact::Object, before);
        }
        if !harmless && target.is_object() {
            let skull = matches!(blast, Some(Blast::Skull { .. }));
            let damage = match blast {
                Some(Blast::Skull { .. }) if owner.is_some() => 8.,
                Some(Blast::Skull { .. }) => 5.,
                Some(Blast::Fireball(_)) => 6.,
                None => fireball::DAMAGE,
                Some(Blast::Breath) => unreachable!(),
            };
            match target.pool() {
                crate::entity::BOATS => {
                    self.hurt_boat(target, damage, super::boats::VehicleHit::Normal);
                }
                crate::entity::CARTS => {
                    self.hurt_cart(target, damage, super::boats::VehicleHit::Normal, !skull);
                }
                // Fire damage leaves the crystal to the blast. A skull
                // sets it off before the skull itself explodes.
                crate::entity::CRYSTALS if skull => {
                    self.hit_crystal(target, owner, false);
                }
                _ => {}
            }
        } else if !harmless && self.entities.is_guided(target) {
            self.break_guided(target, true);
        } else if !harmless {
            // Without an owner, only a fireball answers for itself.
            let own = kind.is_none() && !matches!(blast, Some(Blast::Skull { .. }));
            let blow = self.blow_by(owner.or(own.then_some(ball.id)), Force::Hit);
            self.knock(target, blow);
        }
        if let Some(kind) = kind.filter(|&kind| kind != Thrown::Spit) {
            return self.break_throwable(slot, kind, Impact::Object, before);
        }
        let ball = self.entities.fireball_mut(slot);
        ball.removed = kind.is_none();
        self.ball_lands(self.entities.fireball(slot).pos);
        if blast.is_some() {
            self.explode_fireball(slot, owner);
        }
    }

    fn tick_rocket(&mut self, slot: Slot, hit: bool) {
        let fireball = self.entities.fireball_mut(slot);
        let fireball::Payload::Item {
            kind: Thrown::Rocket { age, lifetime, .. },
            ..
        } = &mut fireball.payload
        else {
            unreachable!()
        };
        *age = age.saturating_add(1);
        let burst = hit || *age > *lifetime;
        if *age == 1 {
            let position = fireball.pos;
            self.apply_effects([crate::block::Effect::Sound {
                except: None,
                sound: glowberry_protocol::packets::block::Sound {
                    sound: glowberry_data::SoundEventId::from_name(
                        "minecraft:entity.firework_rocket.launch",
                    )
                    .unwrap(),
                    source: 8,
                    position,
                    volume: 3.0,
                    pitch: 1.0,
                    seed: 0,
                },
            }]);
        }
        if burst {
            self.burst_rocket(slot);
        }
    }

    fn burst_rocket(&mut self, slot: Slot) {
        let rocket = self.entities.fireball_mut(slot);
        rocket.removed = true;
        let (id, pos, owner) = (rocket.id, rocket.pos, rocket.owner);
        let cause = self.shooter_cause(owner);
        let event = glowberry_data::game_event::EXPLODE;
        self.world
            .caused_event(&self.rules, event, pos, false, cause);
        let rocket = self.entities.fireball(slot);
        let stars = rocket.stars();
        let attached = matches!(
            rocket.thrown(),
            Some(Thrown::Rocket {
                flight: RocketFlight::Attached,
                ..
            })
        );
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 17,
            }),
        );
        if stars == 0 {
            return;
        }

        // Stars damage living entities only. Either the feet or the middle of
        // the target must be visible from the burst.
        let area = Aabb {
            min: pos.map(|v| v - 5.0),
            max: pos.map(|v| v + 5.0),
        };
        let mut targets = smallvec::SmallVec::<[Living; 8]>::new();
        for (i, player) in self.players.iter().enumerate() {
            if !player.vitals.is_dead()
                && player.game_mode != GameMode::Spectator
                && intersects(&area, &player.hitbox())
            {
                targets.push(Living::Player(i));
            }
        }
        self.entities.visit_sections(&area, |other| {
            if other.is_mob() && self.entities.mob(other).health > 0.0 {
                targets.push(Living::Mob(other));
            } else if other.pool() == crate::entity::STANDS && !self.entities.intangible(other) {
                targets.push(Living::Stand(other));
            }
        });
        let cause = self.fireball_shooter(owner);
        for target in targets {
            let point = target.position(self);
            let rider = attached
                && matches!(target, Living::Player(i) if self.players[i].uuid.as_u128() == owner);
            let distance = if rider {
                0.
            } else {
                super::mobs::distance_squared(pos, point).sqrt()
            };
            if distance >= 5.0 {
                continue;
            }
            let middle = [
                point[0],
                (point[1] + target.bounds(self).max[1]) * 0.5,
                point[2],
            ];
            if !rider
                && [point, middle]
                    .into_iter()
                    .all(|end| Ray::between(pos, end).hits_collision(&self.world))
            {
                continue;
            }
            let damage = (5.0 + 2.0 * stars as f32) * (1.0 - distance / 5.0).sqrt() as f32;
            let source = HitSource {
                direct: Some(id),
                cause,
                direction: Some([point[0] - pos[0], point[2] - pos[2]]),
                ..HitSource::default()
            };
            match target {
                Living::Player(i) => {
                    self.hurt_with_source(i, DamageKind::Fireworks, damage, source);
                }
                Living::Mob(slot) => {
                    self.damage_mob_from(slot, damage, "minecraft:fireworks", source, 0, false);
                }
                Living::Stand(slot) => {
                    self.damage_stand(slot, damage, DamageKind::Fireworks, source);
                }
            }
        }
    }

    fn thrown_hit(&mut self, slot: Slot, victim: Living, part: u8, kind: Thrown) {
        let ball = self.entities.fireball(slot);
        let shooter = self.fireball_shooter(ball.owner);
        let (source_kind, damage) = match (kind, victim) {
            (Thrown::Ice, _) => (DamageKind::Thrown, ball.ice_damage()),
            (Thrown::Spit, _) if shooter.is_none() => return,
            (Thrown::Spit, _) => (DamageKind::Spit, 1.),
            (Thrown::Snow, Living::Mob(target))
                if self.entities.mob(target).type_id.name() == "minecraft:blaze" =>
            {
                (DamageKind::Thrown, 3.0)
            }
            (Thrown::Wind | Thrown::Gust, _) => (DamageKind::WindCharge, 1.0),
            _ => (DamageKind::Thrown, 0.0),
        };
        let source = HitSource {
            // A dispenser shot knocks back along its flight even without a shooter.
            cause: shooter.or(Some((ball.id, ball.pos))),
            direct: Some(ball.id),
            direction: Some([ball.velocity[0], ball.velocity[2]]),
            part,
            ..HitSource::default()
        };
        match victim {
            Living::Player(index) => {
                self.hurt_with_source(index, source_kind, damage, source);
            }
            Living::Stand(stand) => {
                self.damage_stand(stand, damage, source_kind, source);
            }
            Living::Mob(target) => {
                self.damage_mob_from(
                    target,
                    damage,
                    source_kind.registry_name(),
                    source,
                    0,
                    false,
                );
            }
        }
    }

    fn break_throwable(&mut self, slot: Slot, kind: Thrown, impact: Impact, before: [f64; 3]) {
        use crate::block::{DirectionExt, Effect};
        use glowberry_protocol::packets::block::LevelEvent;
        let ball = self.entities.fireball_mut(slot);
        ball.removed = true;
        let (id, pos, owner) = (ball.id, ball.pos, ball.owner);
        self.release_root(slot);
        let (heard, affected) = if let Impact::Block(at, _) = impact {
            (
                crate::world::vibrations::centre(at),
                Some(self.world.block(at)),
            )
        } else {
            (pos, None)
        };
        let land = |game: &mut Self| {
            let event = glowberry_data::game_event::PROJECTILE_LAND;
            game.world
                .game_event(&game.rules, event, heard, false, affected);
        };
        // A gust is heard to burst before it is heard to land.
        let late = kind.is_wind() && !matches!(impact, Impact::Air);
        if !late {
            land(self);
        }
        match kind {
            Thrown::Rocket { .. } => unreachable!("rockets burst on their own timer"),
            Thrown::Splash | Thrown::Lingering => return self.shatter_potion(slot, kind, impact),
            Thrown::Ice | Thrown::Snow => {}
            Thrown::Spit => return,
            Thrown::Egg(item) => {
                if self.rng.below(8) == 0 {
                    let ball = self.entities.fireball(slot);
                    let variant = ball
                        .extra
                        .as_ref()
                        .and_then(|nbt| nbt.compound("Item"))
                        .and_then(|stack| stack.compound("components"))
                        .and_then(|patch| patch.str("minecraft:chicken/variant"))
                        .unwrap_or(match item.name() {
                            "minecraft:blue_egg" => "minecraft:cold",
                            "minecraft:brown_egg" => "minecraft:warm",
                            _ => "minecraft:temperate",
                        });
                    let Some(ty) = self
                        .world
                        .mob_registry()
                        .get(EntityTypeId::from_name("minecraft:chicken").unwrap())
                    else {
                        return;
                    };
                    let variant = ty.appearance_id(variant);
                    for _ in 0..if self.rng.below(32) == 0 { 4 } else { 1 } {
                        let mut chick =
                            crate::entity::mob::Mob::new(ty, crate::host::uuid().as_u128(), pos);
                        if let Some(variant) = variant {
                            chick.variant = variant;
                        }
                        if let Some(init) = chick.ty.hooks.summoned {
                            init(
                                &mut chick,
                                &glowberry_nbt::Compound::new(),
                                &mut self.rng,
                                false,
                            );
                        }
                        if !matches!(impact, Impact::Air) {
                            // Centre the hatchling on the impact, outside the
                            // face it struck. A nearby floor limits the drop.
                            chick.set_age(chick.ty.hooks.baby_age);
                            let [width, height, _] = chick.dimensions();
                            let [x, y, z] = if let Impact::Block(_, face) = impact {
                                face.step()
                            } else {
                                [0; 3]
                            };
                            chick.pos[0] += f64::from(x) * width / 2.;
                            chick.pos[2] += f64::from(z) * width / 2.;
                            let down = (f64::from(y) - 1.) * height / 2.;
                            let moved = crate::entity::physics::collide(
                                &self.world,
                                &chick.bbox(),
                                [0., down, 0.],
                            );
                            chick.pos[1] += moved.delta[1];
                        }
                        self.add_bred_mob(chick);
                    }
                }
            }
            Thrown::Bottle => {
                // The tinted splash and the bottle's break sound are separate level events.
                self.apply_effects([(2002, -13_083_194), (1053, 0)].map(|(event, data)| {
                    Effect::Event {
                        except: None,
                        event: LevelEvent {
                            event,
                            pos: crate::entity::mob::block_at(pos),
                            data,
                            global: false,
                        },
                    }
                }));
                let amount = 3 + self.rng.below(5) + self.rng.below(5);
                if let Impact::Block(_, face) = impact {
                    let normal = face.step();
                    let start = std::array::from_fn(|i| pos[i] + 0.25 * f64::from(normal[i]));
                    self.scatter_experience(start, amount as i32, normal);
                } else {
                    self.spawn_experience(pos, amount as i32);
                }
                return;
            }
            Thrown::Pearl => {
                self.land_pearl(owner, before);
                return;
            }
            Thrown::Wind | Thrown::Gust => {
                let step = match impact {
                    Impact::Block(_, face) => face.step(),
                    _ => [0; 3],
                };
                let centre = std::array::from_fn(|i| pos[i] + f64::from(step[i]) * 0.25);
                let (power, interaction) = if kind == Thrown::Wind {
                    (1.2, Interaction::Wind)
                } else {
                    (3.0, Interaction::Gust)
                };
                self.explode(Explosion {
                    centre,
                    power,
                    fire: false,
                    interaction,
                    source: Some(Source {
                        entity_id: id,
                        cause_id: self.fireball_shooter(owner).map(|(id, _)| id),
                        silent: false,
                    }),
                });
                if late {
                    land(self);
                }
                return;
            }
        }
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: 3,
            }),
        );
        if kind == Thrown::Ice {
            let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
            self.entity_sound_from("minecraft:entity.ice_ball.break", pos, 0.5, pitch, 8);
        }
    }

    pub(super) fn projectile_mount(&self, owner_id: i32) -> Option<Slot> {
        let vehicle = match self.entities.by_id(owner_id) {
            Some(shooter) => self.entities.parent(shooter),
            None => self.entities.links.vehicle(owner_id),
        };
        vehicle
            .and_then(|id| self.entities.by_id(id))
            .map(|slot| self.entities.root(slot))
    }

    /// A mounted shooter, their vehicle and its other passengers are
    /// protected together until the shot has flown clear of all of them.
    pub(super) fn near_mount(&self, slot: Slot, area: &Aabb) -> bool {
        self.entities
            .bounds(slot)
            .is_some_and(|bounds| intersects(area, &bounds))
            || self
                .entities
                .links
                .riders(self.entities.identity(slot).0)
                .any(|id| {
                    if let Some(child) = self.entities.by_id(id) {
                        self.near_mount(child, area)
                    } else {
                        self.players
                            .iter()
                            .any(|p| p.entity_id == id && intersects(area, &p.hitbox()))
                    }
                })
    }

    fn update_left_owner(&mut self, slot: Slot, mount: Option<Slot>) {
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
        if let Some(root) = mount {
            self.entities.fireball_mut(slot).left_owner = !self.near_mount(root, &area);
            return;
        }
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
    fn fireball_hits(&mut self, slot: Slot, victim: Living, part: u8) {
        let fireball = self.entities.fireball_mut(slot);
        fireball.removed = true;
        let (id, velocity, owner) = (fireball.id, fireball.velocity, fireball.owner);
        let large = fireball.blast().is_some();
        match fireball.blast() {
            Some(Blast::Skull { .. }) => return self.skull_hit(slot, victim, part),
            Some(Blast::Breath) => {
                self.ball_lands(self.entities.fireball(slot).pos);
                return self.burst_breath(slot);
            }
            Some(Blast::Fireball(_)) | None => {}
        }
        if fireball.guided() {
            return self.guided_hit(slot, victim, part);
        }
        let direct_damage = if large { 6.0 } else { fireball::DAMAGE };
        let shooter = self.fireball_shooter(owner);
        let source = HitSource {
            cause: shooter,
            direct: Some(id),
            direction: Some([velocity[0], velocity[2]]),
            part,
            ..HitSource::default()
        };
        let kind = if shooter.is_some() {
            DamageKind::Fireball
        } else {
            DamageKind::UnattributedFireball
        };
        match victim {
            Living::Stand(target) => {
                let stand = self.entities.stand_mut(target);
                let previous = stand.fire;
                if !large {
                    stand.ignite(fireball::BURN_TICKS);
                }
                if !self.damage_stand(target, direct_damage, kind, source) {
                    self.entities.stand_mut(target).set_fire(previous);
                }
            }
            Living::Mob(target) => {
                let mob = self.entities.mob_mut(target);
                let previous = mob.fire;
                if !large {
                    mob.ignite(fireball::BURN_TICKS);
                }
                let name = kind.registry_name();
                if !self.damage_mob_from(target, direct_damage, name, source, 0, false) {
                    self.entities.mob_mut(target).fire = previous;
                }
            }
            Living::Player(index) => {
                let previous = self.players[index].projectile_fire;
                if !large {
                    self.set_player_alight(index, fireball::BURN_TICKS);
                }
                if self.hurt_with_source(index, kind, direct_damage, source) {
                    self.sync_player_use(index);
                } else {
                    self.players[index].projectile_fire = previous;
                }
            }
        }
        self.ball_lands(self.entities.fireball(slot).pos);
        if large {
            self.explode_fireball(slot, shooter.map(|(id, _)| id));
        }
    }

    /// Lets whoever listens know that it came to something other than a block.
    fn ball_lands(&mut self, pos: [f64; 3]) {
        let event = glowberry_data::game_event::PROJECTILE_LAND;
        self.world.game_event(&self.rules, event, pos, false, None);
    }

    pub(super) fn fireball_shooter(&self, owner: u128) -> Option<(i32, [f64; 3])> {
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

    fn lands_on(&mut self, pos: BlockPos) {
        let event = glowberry_data::game_event::PROJECTILE_LAND;
        let (heard, struck) = (crate::world::vibrations::centre(pos), self.world.block(pos));
        self.world
            .game_event(&self.rules, event, heard, false, Some(struck));
    }

    fn skull_hit(&mut self, slot: Slot, victim: Living, part: u8) {
        use crate::effects::{Effect, EffectId};
        use glowberry_anvil::Difficulty;
        let shot = self.entities.fireball(slot);
        let owner = shot.owner;
        let cause = self.fireball_shooter(owner);
        let source = HitSource {
            cause,
            direct: Some(shot.id),
            direction: Some([shot.velocity[0], shot.velocity[2]]),
            part,
            ..HitSource::default()
        };
        let (name, amount) = if cause.is_some() {
            ("minecraft:wither_skull", 8.)
        } else {
            ("minecraft:magic", 5.)
        };
        let hurt = match victim {
            Living::Mob(target) => self.damage_mob_from(target, amount, name, source, 0, false),
            Living::Stand(target) => {
                self.damage_stand(target, amount, DamageKind::named(name).unwrap(), source)
            }
            Living::Player(index) => {
                self.hurt_with_source(index, DamageKind::named(name).unwrap(), amount, source)
            }
        };
        if hurt {
            let ticks = match self.world.difficulty() {
                Difficulty::Hard => 800,
                Difficulty::Normal => 200,
                _ => 0,
            };
            if victim.health(self) <= 0. {
                if let Some(slot) = self.entities.find_mob_by_uuid(owner) {
                    let mob = self.entities.mob_mut(slot);
                    mob.health = (mob.health + 5.).min(mob.max_health());
                    mob.sync.dirty = true;
                }
            } else if ticks > 0 {
                self.add_effect(
                    victim,
                    Effect::new(EffectId::named("minecraft:wither").unwrap(), ticks, 1, true),
                );
            }
        }
        self.ball_lands(self.entities.fireball(slot).pos);
        self.explode_fireball(slot, cause.map(|(id, _)| id));
    }

    fn explode_fireball(&mut self, slot: Slot, cause_id: Option<i32>) {
        let fireball = self.entities.fireball_mut(slot);
        fireball.removed = true;
        let power = match fireball.blast().unwrap() {
            Blast::Fireball(power) => f32::from(power),
            Blast::Skull { .. } => 1.,
            Blast::Breath => return self.burst_breath(slot),
        };
        let blast = Explosion {
            centre: fireball.pos,
            power,
            fire: matches!(fireball.blast(), Some(Blast::Fireball(_)))
                && self
                    .world
                    .game_rules()
                    .get_bool("minecraft:mob_griefing", true),
            interaction: if matches!(fireball.blast(), Some(Blast::Skull { blue: true })) {
                Interaction::BlueSkull
            } else {
                Interaction::Mob
            },
            source: Some(Source {
                entity_id: fireball.id,
                cause_id,
                silent: false,
            }),
        };
        self.release_root(slot);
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
        self.light_fire(at);
    }

    pub(super) fn light_fire(&mut self, at: glowberry_protocol::packets::block::BlockPos) {
        if !self.world.block(at).data().is_air() {
            return;
        }
        let mut level = blocks!(self);
        // Even unsupported fire notifies its neighbours as it goes out.
        let fire = crate::block::burning_at(&level, at).unwrap_or(glowberry_data::block::FIRE);
        level.set_block(at, fire, flags::DEFAULT);
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(super) fn broadcast_projectile_motion(&self, slot: Slot, id: i32, velocity: [f64; 3]) {
        let motion = encode(&play::SetEntityMotion {
            entity_id: id,
            velocity,
        });
        if matches!(slot.pool(), FIREBALLS | LARGE_FIREBALLS | WIND_CHARGES)
            && !self.entities.is_guided(slot)
        {
            let power = self.entities.fireball(slot).power();
            let packets = [
                motion,
                encode(&play::ProjectilePower {
                    entity_id: id,
                    power,
                }),
            ];
            for viewer in self.players.iter().filter(|p| p.tracking.contains(&id)) {
                viewer.out.bundle(&packets, &[]);
            }
        } else {
            self.broadcast_entity(id, motion);
        }
    }

    pub(super) fn sync_fireball(&mut self, slot: Slot, viewers: bool) {
        let ball = self.entities.fireball(slot);
        if ball.removed {
            return;
        }
        let id = ball.id;
        let interval = ball.projectile().interval;
        let launch_only = ball.projectile().launch_only;
        let burns = ball.holds_item();
        let wet = ball.soaked.wet();
        let visual = ball
            .extra
            .as_ref()
            .is_some_and(|data| data.bool("HasVisualFire") == Some(true));
        let age = ball.flight_ticks;
        let rocket = matches!(ball.thrown(), Some(Thrown::Rocket { .. }));
        let snow = rocket && ball.snare == crate::entity::physics::Snare::Powder;
        let track = self.entities.tracking_mut(slot);
        let lit = if self.pace.is_still() || age == 0 {
            track.burning
        } else {
            let lit = track.next_burning || visual;
            track.next_burning = burns && !wet && (age > 1 || !track.powder);
            lit
        };
        if burns {
            track.powder = false;
        }
        let changed = track.burning != lit;
        track.burning = lit;
        self.sync_flight(slot, viewers, interval, changed || snow);
        if launch_only {
            self.entities.tracking_mut(slot).mode = crate::entity::FlightUpdates::PositionOnly;
        }
        if changed && viewers {
            self.broadcast_entity(
                id,
                encode(&play::SetEntityData {
                    entity_id: id,
                    values: &[(
                        play::ENTITY_SHARED_FLAGS,
                        EntityData::Byte(shared_flags(self.entities.fireball(slot), lit)),
                    )],
                }),
            );
        }
    }
}

pub(super) fn pairing(
    fireball: &Fireball,
    track: &crate::entity::Tracking,
) -> smallvec::SmallVec<[Bytes; 3]> {
    let add = encode(&play::AddEntity {
        entity_id: fireball.id,
        uuid: Uuid::from_u128(fireball.uuid),
        kind: i32::from(EntityTypeId::from_name(fireball.name()).unwrap().0),
        position: track.base,
        pitch: track.rotation()[1],
        yaw: track.rotation()[0],
        head_yaw: 0.0,
        data: fireball.owner_id,
        velocity: track.velocity.map(f64::from),
    });
    let mut packets = smallvec::smallvec![add];
    packets.extend(metadata(fireball, Some(track.burning)));
    packets
}

fn shared_flags(fireball: &Fireball, burning: bool) -> u8 {
    let glowing = fireball
        .extra
        .as_ref()
        .is_some_and(|data| data.bool("Glowing") == Some(true));
    u8::from(burning) | u8::from(glowing) << 6
}

pub(super) fn metadata(fireball: &Fireball, burning: Option<bool>) -> Option<Bytes> {
    let editing = burning.is_none();
    let stack;
    let mut values = smallvec::SmallVec::<[_; 3]>::new();
    // The common edit path handles changes to flags and gravity.
    if let Some(burning) = burning {
        let flags = shared_flags(fireball, burning);
        if flags != 0 {
            values.push((play::ENTITY_SHARED_FLAGS, EntityData::Byte(flags)));
        }
    }
    if !editing && fireball.no_gravity {
        values.push((play::ENTITY_NO_GRAVITY, EntityData::Bool(true)));
    }
    if let Some(Blast::Skull { blue }) = fireball.blast() {
        if blue || editing {
            values.push((8, EntityData::Bool(blue)));
        }
    } else if let Some(kind) = fireball.thrown() {
        if !kind.is_wind() && kind != Thrown::Spit {
            stack = fireball.stack(kind);
            values.push((play::THROWN_ITEM, EntityData::ItemStack(&stack)));
        }
    } else if fireball.holds_item()
        && matches!(
            fireball.payload,
            fireball::Payload::Ball {
                show_item: true,
                ..
            }
        )
    {
        stack = fireball
            .extra
            .as_ref()
            .and_then(|tag| tag.compound("Item"))
            .and_then(|item| ItemStack::from_nbt(item).ok())
            .filter(|stack| !stack.is_empty())
            .unwrap_or_else(|| {
                ItemStack::new(
                    glowberry_data::ItemId::from_name("minecraft:fire_charge").unwrap(),
                    1,
                    None,
                )
            });
        values.push((play::THROWN_ITEM, EntityData::ItemStack(&stack)));
    }
    if let Some(Thrown::Rocket { flight, .. }) = fireball.thrown() {
        match flight {
            RocketFlight::Attached => values.push((
                play::FIREWORK_ATTACHED_TO,
                EntityData::OptionalUnsignedInt(Some(fireball.owner_id as u32)),
            )),
            RocketFlight::Shot => {
                values.push((play::FIREWORK_SHOT_AT_ANGLE, EntityData::Bool(true)))
            }
            RocketFlight::Rising => {}
        }
    }
    (!values.is_empty()).then(|| {
        encode(&play::SetEntityData {
            entity_id: fireball.id,
            values: &values,
        })
    })
}

#[cfg(test)]
mod tests;
