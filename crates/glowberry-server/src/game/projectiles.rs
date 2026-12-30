//! Projectile targeting, impacts and tracking on the game thread.

use bytes::Bytes;
use glowberry_data::{Aabb, EntityTypeId, enchantments::ValueKind};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::BlockPos,
        play::{self, EntityData, GameMode},
    },
};
use smallvec::SmallVec;
use uuid::Uuid;

use super::{Game, Player, boats::VehicleHit, fixtures::Force, ray::Ray};
use crate::{
    enchantments::{self as enchanting, Context as EnchantContext},
    entity::{
        ARROWS, BOATS, CARTS, Entities, ICE_BALLS, Slot, WIND_CHARGES,
        arrow::{self, Arrow, FLIGHT, Kind, Pickup},
        current::Immersion,
        intersects,
        mob::block_at,
        physics,
        projectile::{self, ProjectileType, length_squared},
    },
    vitals::DamageKind,
};

pub(super) struct Shot {
    pub owner: (i32, u128),
    pub position: [f64; 3],
    pub direction: [f64; 3],
    pub inherited: [f64; 3],
    pub speed: f32,
    pub spread: f32,
    pub base_damage: f64,
    pub critical: bool,
    pub pickup: Pickup,
    pub ammunition: ItemStack,
    pub weapon: ItemStack,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct HitSource<'a> {
    /// Borrow the attacker's weapon through mitigation, before retaliation can change it.
    pub melee_weapon: Option<&'a ItemStack>,
    pub cause: Option<(i32, [f64; 3])>,
    pub direct: Option<i32>,
    pub direction: Option<[f64; 2]>,
    pub push: [f64; 3],
    pub melee_knockback: f64,
    /// Send the impulse to the victim without replacing their server motion.
    pub direct_melee: bool,
    /// Which way that pushes, if not the way the attacker faces.
    pub thrust: Option<[f64; 2]>,
    /// Where it came from, if that isn't where whoever did it stands.
    pub position: Option<[f64; 3]>,
    /// The part of the body it struck, from one, or zero for the whole.
    pub part: u8,
    /// From a command, which can hit a mob without hurting it.
    pub ordered: bool,
}

impl HitSource<'_> {
    /// A command can name a player outside the victim's dimension.
    pub(super) fn player<'a>(&self, game: &'a Game) -> Option<&'a Player> {
        let (id, _) = self.cause?;
        if self.ordered {
            game.all_players().find(|p| p.entity_id == id)
        } else {
            game.players.iter().find(|p| p.entity_id == id)
        }
    }

    /// What a victim is knocked away from, and a shield has to face.
    pub fn origin(&self) -> Option<[f64; 3]> {
        self.position.or(self.cause.map(|(_, at)| at))
    }

    pub fn melee(attacker: Option<(i32, [f64; 3])>) -> Self {
        Self {
            cause: attacker,
            direct: attacker.map(|(id, _)| id),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy)]
enum Target {
    Player(usize),
    /// With the part of its body that was hit.
    Mob(Slot, u8),
    Vehicle(Slot),
    Crystal(Slot),
    Stand(Slot),
    /// A frame, a painting or a cushion.
    Fixture(Slot),
}

/// The middle of the bottom of a box, where whatever has it stands.
pub(super) fn foot(bounds: &Aabb) -> [f64; 3] {
    let middle = |axis: usize| (bounds.min[axis] + bounds.max[axis]) / 2.;
    [middle(0), bounds.min[1], middle(2)]
}

impl Game {
    /// Most projectiles are heard from where their first tick took them.
    /// Whoever fired one answers for it.
    pub(super) fn shot_event(&mut self, owner: u128, at: [f64; 3]) {
        if !self.world.listening() {
            return;
        }
        let shooter = self.players.iter().find(|p| p.uuid.as_u128() == owner);
        let sneaking = shooter.is_some_and(|p| p.sneaking);
        let cause = self.shooter_cause(owner);
        let event = glowberry_data::game_event::PROJECTILE_SHOOT;
        self.world
            .caused_event(&self.rules, event, at, sneaking, cause);
    }

    pub(super) fn shooter_cause(&self, owner: u128) -> crate::world::vibrations::Cause {
        let shooter = self.players.iter().find(|p| p.uuid.as_u128() == owner);
        shooter.map(Player::cause).unwrap_or_else(|| {
            let mob = self.entities.find_mob_by_uuid(owner);
            mob.map_or_else(Default::default, |slot| self.entity_cause(slot))
        })
    }

    pub(super) fn launch_projectile(&mut self, ty: &ProjectileType, shot: Shot) -> Slot {
        match ty.pool {
            ARROWS => {
                let velocity =
                    projectile::launch(shot.direction, shot.speed, shot.spread, &mut self.rng);
                let id = self.next_entity_id;
                self.next_entity_id += 1;
                let mut arrow = Arrow::new(crate::host::uuid().as_u128(), shot.position, velocity);
                arrow.velocity = std::array::from_fn(|axis| velocity[axis] + shot.inherited[axis]);
                arrow.id = id;
                (arrow.owner_id, arrow.owner) = shot.owner;
                arrow.base_damage = shot.base_damage;
                arrow.critical = shot.critical;
                arrow.pickup = shot.pickup;
                arrow.kind = if ty.name == projectile::TRIDENT.name {
                    Kind::trident(&shot.ammunition, false)
                } else if shot.ammunition.item().name() == projectile::SPECTRAL.name {
                    Kind::Spectral { duration: 200 }
                } else {
                    Kind::Arrow
                };
                arrow.pierce = enchanting::projectile_value(&shot.weapon, ValueKind::Piercing, 0.0)
                    .clamp(0.0, 127.0) as u8;
                arrow.set_stack(shot.ammunition);
                arrow.fire = enchanting::projectile_fire_ticks(&shot.weapon);
                arrow.fire_visible = arrow.fire > 0;
                arrow.weapon = shot.weapon;
                self.entities.add_arrow(arrow)
            }
            ICE_BALLS..=WIND_CHARGES => {
                let velocity =
                    projectile::launch(shot.direction, shot.speed, shot.spread, &mut self.rng);
                let mut ball = crate::entity::fireball::Fireball::new(
                    crate::host::uuid().as_u128(),
                    shot.position,
                    shot.direction,
                );
                let thrown = if ty.pool == crate::entity::ROCKETS {
                    Some(super::fireballs::rocket(
                        &shot.ammunition,
                        projectile::RocketFlight::Shot,
                        &mut self.rng,
                    ))
                } else {
                    projectile::Thrown::from_item(shot.ammunition.item())
                };
                ball.player_pearl = ty.pool == crate::entity::PEARLS && shot.owner.0 != 0;
                self.views_changed |= ball.player_pearl;
                if let Some(kind) = thrown {
                    ball.throw(kind);
                }
                ball.id = self.next_entity_id;
                self.next_entity_id += 1;
                (ball.owner_id, ball.owner) = shot.owner;
                ball.velocity = std::array::from_fn(|axis| velocity[axis] + shot.inherited[axis]);
                ball.rotation = projectile::angles(ball.velocity);
                ball.carry(&shot.ammunition);
                self.entities.add_fireball(ball)
            }
            _ => unreachable!("unregistered projectile pool"),
        }
    }

    fn arrow_owner(&self, arrow: &Arrow) -> Option<(i32, [f64; 3], Aabb, bool)> {
        if arrow.owner == 0 {
            return None;
        }
        if let Some(slot) = self
            .entities
            .by_id(arrow.owner_id)
            .filter(|&slot| Entities::is_mob(slot))
        {
            let mob = self.entities.mob(slot);
            return Some((mob.id, mob.pos, mob.bbox(), false));
        }
        if let Some(player) = self
            .players
            .iter()
            .find(|p| p.uuid.as_u128() == arrow.owner)
        {
            return Some((player.entity_id, player.position, player.hitbox(), true));
        }
        if arrow.owner_id != 0 {
            return None;
        }
        self.entities.find_mob_by_uuid(arrow.owner).map(|slot| {
            let mob = self.entities.mob(slot);
            (mob.id, mob.pos, mob.bbox(), false)
        })
    }

    /// Loyalty starts on the tick after an entity hit or after five full ticks embedded.
    fn tick_loyalty(&mut self, slot: Slot) -> bool {
        let arrow = self.entities.arrow_mut(slot);
        let Kind::Trident {
            loyalty,
            dealt,
            returning,
        } = &mut arrow.kind
        else {
            return false;
        };
        *dealt |= arrow.in_ground && arrow.ground_ticks >= 5;
        if !*dealt || *loyalty == 0 {
            return false;
        }
        let Some(owner) = self
            .players
            .iter()
            .find(|p| p.uuid.as_u128() == arrow.owner)
        else {
            return false;
        };
        if owner.vitals.is_dead() || owner.game_mode == GameMode::Spectator {
            arrow.removed = true;
            if arrow.pickup == Pickup::Allowed {
                let (pos, stack) = (arrow.pos, arrow.stack.clone());
                self.mob_drop(pos, stack);
            }
            return true;
        }
        let start = arrow.pos;
        let eye = owner.actor().eye_position();
        arrow.owner_id = owner.entity_id;
        let delta: [f64; 3] = std::array::from_fn(|i| eye[i] - start[i]);
        let distance = length_squared(delta).sqrt();
        let strength = f64::from(*loyalty);
        let first = !*returning;
        *returning = true;
        arrow.changed |= first;
        arrow.shake = arrow.shake.saturating_sub(1);
        arrow.pos[1] += delta[1] * strength * 0.015;
        for (speed, toward) in arrow.velocity.iter_mut().zip(delta) {
            *speed = *speed * 0.95 + toward / distance.max(1e-4) * strength * 0.05;
        }
        arrow.pos = arrow.next_position();
        FLIGHT.apply_drag(&mut arrow.velocity, false);
        if first {
            self.entity_sound("minecraft:item.trident.return", start, 10.0, 1.0);
        }
        true
    }

    fn channel(&mut self, slot: Slot, position: [f64; 3], hit: Option<EnchantContext>) {
        let trident = self.entities.arrow(slot);
        let block = hit.is_none();
        let context = hit.unwrap_or_else(|| {
            let pos = block_at(position);
            EnchantContext {
                target: Some(trident.kind.name()),
                direct: Some(trident.kind.name()),
                event: enchanting::Event {
                    storm: self.world.storm_active(),
                    sky: self.world.sees_sky(pos),
                    surface: Some(self.world.block(pos)),
                    ..Default::default()
                },
                ..Default::default()
            }
        });
        let Some((sound, playback)) =
            crate::enchantments::effects(&trident.stack, crate::enchantments::ANY).find_map(
                |(level, effect)| {
                    if let glowberry_data::enchantments::Action::Lightning {
                        block: on_block,
                        sound,
                        playback,
                    } = effect.action
                        && block == on_block
                        && context.matches(effect.condition, level, &mut None)
                    {
                        Some((sound, playback))
                    } else {
                        None
                    }
                },
            )
        else {
            return;
        };
        let owner = self
            .players
            .iter()
            .find(|p| p.uuid.as_u128() == trident.owner)
            .map(|p| p.entity_id);
        self.strike(position, false, owner);
        let [volume, pitch] = playback.map(|p| p.sample(|| self.rng.next_f32()));
        self.entity_sound(sound, position, volume, pitch);
    }

    pub(super) fn tick_arrow(&mut self, slot: Slot) {
        let arrow = self.entities.arrow(slot);
        let (before, stuck) = (arrow.pos, arrow.in_ground);
        if arrow.removed {
            return;
        }
        let flying = if self.tick_loyalty(slot) {
            // A returning trident passes through blocks without catching fire.
            if self.entities.arrow(slot).removed {
                return;
            }
            self.tick_moving_portal(slot, before);
            true
        } else if let Some((wet, end)) = self.prepare_arrow(slot) {
            let mut portal = None;
            while self.move_arrow_step(slot, before, end, &mut portal) {}
            // A piercing arrow can have several impacts in a single move.
            // A column along that move acts only once.
            let arrow = self.entities.arrow_mut(slot);
            if !arrow.in_ground && !arrow.removed {
                let delta = std::array::from_fn(|i| arrow.pos[i] - before[i]);
                let contact = physics::BlockContact::flight(
                    &self.world,
                    arrow.hitbox(),
                    delta,
                    &mut arrow.velocity,
                );
                arrow.fall = contact.after_flight(arrow.fall, delta[1]);
                self.entities.tracking_mut(slot).powder = contact.powder;
                self.bubble_particles(contact.surfaces);
            }
            let crossing = self.entity_portal(slot, portal);
            let arrow = self.entities.arrow(slot);
            if !crossing && !arrow.has_been_shot {
                self.shot_event(arrow.owner, arrow.pos);
            }
            let arrow = self.entities.arrow_mut(slot);
            let first = arrow.flight_ticks == 0;
            // A gateway defers the shot event to the exit, but the arrow
            // still gains gravity and drag on its way in.
            arrow.has_been_shot |= !crossing;
            if !crossing
                || portal
                    .is_some_and(|pos| self.world.block(pos) == glowberry_data::block::END_GATEWAY)
            {
                arrow.finish_flight(wet);
            }
            if !stuck {
                let around = Immersion::of(&self.world, arrow.hitbox());
                if around.water().is_some() {
                    arrow.fall = 0.;
                }
                if !arrow.in_ground {
                    around.carry(&mut arrow.velocity);
                }
                // Nothing splashes on its first turn.
                if arrow.soaked.enters(around.water().is_some()) && !first {
                    self.body_splashes(slot);
                }
            }
            true
        } else {
            let portal = self.arrow_contact(slot, before);
            self.entity_portal(slot, portal);
            false
        };
        let arrow = self.entities.arrow_mut(slot);
        if flying && arrow.fire > 0 {
            arrow.fire -= 1;
        }
        // A flash later this tick can add a single fire tick which expires
        // on the next flight before the client ever sees it.
        arrow.changed |= arrow.fire_visible != (arrow.fire > 0);
        arrow.fire_visible = arrow.fire > 0;
        if !flying {
            return;
        }
        arrow.removed |= arrow.pos[1] < f64::from(self.world.min_y() - 64);
        self.entities.refile(slot, before);
    }

    fn prepare_arrow(&mut self, slot: Slot) -> Option<(bool, [f64; 3])> {
        let arrow = self.entities.arrow(slot);
        let before = arrow.pos;
        let ground_pos = block_at(before);
        let wet = (!arrow.in_ground || arrow.fire > 0)
            && projectile::touches_water(&self.world, arrow.hitbox());
        let arrow = self.entities.arrow_mut(slot);
        if !arrow.in_ground {
            let state = self.world.block(ground_pos);
            let block = state
                .data()
                .shape_origin([ground_pos.x, ground_pos.y, ground_pos.z]);
            if state.data().collision.boxes().iter().any(|shape| {
                (0..3).all(|axis| {
                    let local = before[axis] - block[axis];
                    shape.min[axis] <= local && local < shape.max[axis]
                })
            }) {
                arrow.velocity = [0.0; 3];
                arrow.in_ground = true;
                if arrow.flight_ticks != 0 && arrow.shake == 0 {
                    arrow.shake = 7;
                }
                arrow.changed = true;
            }
        }
        arrow.shake = arrow.shake.saturating_sub(1);
        if arrow.fire > 0 && (wet || self.world.rains_at(ground_pos)) {
            if wet {
                self.cauldron_extinguish_sound(before, 6);
            }
            let arrow = self.entities.arrow_mut(slot);
            arrow.fire = 0;
            arrow.changed = true;
        }
        let arrow = self.entities.arrow_mut(slot);
        if arrow.in_ground {
            let revision = self.world.block_revision();
            if arrow.support_revision != revision {
                let state = self.world.block(ground_pos);
                if arrow.last_block != Some(state)
                    && !physics::is_stuck(
                        &self.world,
                        &Aabb {
                            min: before.map(|v| v - 0.06),
                            max: before.map(|v| v + 0.06),
                        },
                    )
                {
                    arrow.in_ground = false;
                    arrow.life = 0;
                    arrow.ground_ticks = 0;
                    arrow.velocity = arrow
                        .velocity
                        .map(|v| v * f64::from(self.rng.next_f32() * 0.2));
                    arrow.changed = true;
                    return None;
                }
                // Support cannot change between block edits or chunk changes.
                arrow.support_revision = revision;
                self.press_in_flight(slot, before);
            }
            let arrow = self.entities.arrow_mut(slot);
            arrow.ground_ticks = arrow.ground_ticks.saturating_add(1);
            if matches!(arrow.kind, Kind::Trident { loyalty: 1.., .. })
                && arrow.pickup == Pickup::Allowed
            {
                return None;
            }
            arrow.life = arrow.life.saturating_add(1);
            arrow.flight_ticks = arrow.flight_ticks.saturating_add(1);
            arrow.removed = arrow.life >= 1200;
            if arrow.colour != -1 && arrow.ground_ticks == 600 && matches!(arrow.kind, Kind::Arrow)
            {
                let id = arrow.id;
                arrow.set_stack(arrow::plain_arrow());
                arrow.changed = true;
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 0,
                    }),
                );
            }
            return None;
        }

        // Water changes impact speed in this tick. The sweep still uses the
        // displacement measured before drag.
        let end = arrow.next_position();
        projectile::turn_towards(&mut arrow.rotation, arrow.velocity);
        let wet = wet && arrow.flight_ticks != 0;
        if wet {
            if matches!(arrow.kind, Kind::Trident { .. }) {
                arrow.velocity = arrow.velocity.map(|v| v * f64::from(0.99_f32));
            } else {
                FLIGHT.apply_drag(&mut arrow.velocity, true);
            }
        }
        Some((wet, end))
    }

    /// A piercing arrow can continue along this tick's remaining sweep.
    fn move_arrow_step(
        &mut self,
        slot: Slot,
        before: [f64; 3],
        end: [f64; 3],
        portal: &mut Option<BlockPos>,
    ) -> bool {
        let arrow = self.entities.arrow(slot);
        let origin = arrow.pos;
        let ray = Ray::between(origin, end);
        // A stationary arrow can touch a face without hitting it.
        let block = if origin == end {
            None
        } else {
            ray.projectile_face(&self.world, arrow.fall)
        };
        let border = ray.border_exit(
            self.world.border().bounds(),
            block.map_or(1., |(.., time)| time),
        );
        let stop = border.unwrap_or_else(|| block.map_or(end, |(.., time)| ray.point(time)));
        let path = Ray::between(origin, stop);
        let bounds = arrow.hitbox();
        let area = Aabb {
            min: std::array::from_fn(|axis| {
                bounds.min[axis] + (end[axis] - origin[axis]).min(0.0) - 1.0
            }),
            max: std::array::from_fn(|axis| {
                bounds.max[axis] + (end[axis] - origin[axis]).max(0.0) + 1.0
            }),
        };
        let owner = self.arrow_owner(arrow);
        let owner_id = owner.map_or(0, |(id, ..)| id);
        let mount = if !arrow.left_owner && owner.is_some() && self.entities.links.any_riders() {
            self.projectile_mount(owner_id)
        } else {
            None
        };
        let skip_owner = !arrow.left_owner
            && (owner.is_some_and(|(_, _, bounds, _)| intersects(&area, &bounds))
                || mount.is_some_and(|root| self.near_mount(root, &area)));
        let shooter = owner
            .filter(|(_, _, _, player)| *player)
            .and_then(|(id, ..)| self.players.iter().find(|p| p.entity_id == id));
        let margin = f64::from((f32::from(arrow.flight_ticks.saturating_sub(1)) / 20.0).min(0.3));
        let spent = matches!(arrow.kind, Kind::Trident { dealt: true, .. });
        let trident = matches!(arrow.kind, Kind::Trident { .. });
        let mut hit = None;
        let mut consider = |target, id, position: [f64; 3], bounds: Aabb| {
            if spent
                || arrow
                    .pierced
                    .as_ref()
                    .is_some_and(|hits| hits.iter().any(|hit| hit.id == id))
                || !intersects(&area, &bounds)
            {
                return;
            }
            // Arrows compare entity positions. Tridents hit the first box they enter.
            let distance = if trident {
                0.
            } else {
                length_squared(std::array::from_fn(|axis| position[axis] - origin[axis]))
            };
            if !trident && hit.is_some_and(|(_, _, best)| distance >= best) {
                return;
            }
            if let Some(root) = mount {
                let seat = match target {
                    Target::Player(i) => self.entities.by_id(self.players[i].controls.vehicle),
                    Target::Mob(slot, _) | Target::Stand(slot) | Target::Vehicle(slot) => {
                        Some(slot)
                    }
                    _ => None,
                };
                if seat.is_some_and(|slot| self.entities.root(slot) == root) {
                    return;
                }
            }
            // A horizontal trident at y + 0.7 still clips the cart's rounded
            // top edge. Allow the edge tolerance without moving the entry face.
            let pad = |i: usize| {
                margin
                    + if trident && origin[i] == stop[i] {
                        1e-7
                    } else {
                        0.
                    }
            };
            let inflated = Aabb {
                min: std::array::from_fn(|i| bounds.min[i] - pad(i)),
                max: std::array::from_fn(|i| bounds.max[i] + pad(i)),
            };
            // An arrow has to touch the body or have a clear way to it.
            // A trident counts as soon as it is close enough.
            let first = if trident { &inflated } else { &bounds };
            let time = path.entry(first).or_else(|| {
                if margin == 0.0 || trident {
                    return None;
                }
                let contact = path.entry(&inflated)?;
                let centre =
                    std::array::from_fn(|axis| (bounds.min[axis] + bounds.max[axis]) * 0.5);
                let toward = Ray::between(path.point(contact), centre);
                let surface = toward.entry(&bounds)?;
                if toward
                    .collision(&self.world)
                    .is_some_and(|(_, block)| block <= surface)
                {
                    return None;
                }
                Some(contact)
            });
            if let Some(time) = time
                && (!trident || hit.is_none_or(|(_, previous, _)| time < previous))
            {
                hit = Some((target, time, distance));
            }
        };
        for (index, player) in self.players.iter().enumerate() {
            if !player.vitals.is_dead()
                && player.game_mode != GameMode::Spectator
                && !(skip_owner && player.entity_id == owner_id)
                && shooter.is_none_or(|p| self.pvp_allowed(p, player))
            {
                consider(
                    Target::Player(index),
                    player.entity_id,
                    player.position,
                    player.hitbox(),
                );
            }
        }
        self.entities.visit_sections(&area, |slot| {
            // A volley can put many arrows in the same section. None can hit another.
            if slot.pool() == ARROWS {
                return;
            }
            if Entities::is_mob(slot) {
                let mob = self.entities.mob(slot);
                if mob.health > 0.0
                    && mob.death_ticks < 20
                    && mob.ty.hooks.parts.is_none()
                    && !(skip_owner && mob.id == owner_id)
                {
                    consider(Target::Mob(slot, 0), mob.id, mob.pos, mob.bbox());
                }
            } else if matches!(slot.pool(), BOATS | CARTS) {
                if let Some(bounds) = self.entities.bounds(slot) {
                    let (id, _, pos) = self.entities.identity(slot);
                    consider(Target::Vehicle(slot), id, pos, bounds);
                }
            } else if slot.pool() == crate::entity::CRYSTALS
                && let Some(bounds) = self.entities.bounds(slot)
            {
                let crystal = self.entities.crystal(slot);
                consider(Target::Crystal(slot), crystal.id, crystal.pos, bounds);
            } else if slot.pool() == crate::entity::STANDS
                && !self.entities.intangible(slot)
                && let Some(bounds) = self.entities.bounds(slot)
            {
                let stand = self.entities.stand(slot);
                consider(Target::Stand(slot), stand.id, stand.pos, bounds);
            } else if (self.entities.is_hanging_target(slot) || self.entities.is_guided(slot))
                && let Some(bounds) = self.entities.bounds(slot)
            {
                let (id, _, pos) = self.entities.identity(slot);
                consider(Target::Fixture(slot), id, pos, bounds);
            }
        });
        self.entities.visit_parts(&area, |slot, part, bounds| {
            let id = self.entities.mob(slot).id;
            if !(skip_owner && id == owner_id) {
                let pos = foot(&bounds);
                consider(Target::Mob(slot, part), id + i32::from(part), pos, bounds);
            }
        });
        let arrow = self.entities.arrow_mut(slot);
        arrow.owner_id = owner_id;
        arrow.left_owner |= !skip_owner;

        // Contact can light or douse the arrow before this very impact.
        arrow.pos = hit.map_or(stop, |(_, time, _)| path.point(time));
        self.press_in_flight(slot, before);
        *portal = portal.or(self.arrow_contact(slot, origin));

        if let Some((target, _, _)) = hit {
            let at = self.entities.arrow(slot).pos;
            let event = glowberry_data::game_event::PROJECTILE_LAND;
            if let Target::Mob(mob, _) = target
                && self.deflects(super::effects::Living::Mob(mob))
            {
                let spin = 170. + self.rng.next_f32() * 20.;
                let arrow = self.entities.arrow_mut(slot);
                arrow.velocity = arrow.velocity.map(|axis| axis * -0.5);
                arrow.rotation[0] += spin;
                arrow.changed = true;
                self.world.game_event(&self.rules, event, at, false, None);
                self.deflect_sound(super::effects::Living::Mob(mob));
                return false;
            }
            let flies_on = self.arrow_hit_entity(slot, target, owner);
            self.world.game_event(&self.rules, event, at, false, None);
            return flies_on;
        } else if border.is_some() {
            let arrow = self.entities.arrow_mut(slot);
            arrow.velocity = arrow.velocity.map(|v| -0.1 * v);
            arrow.changed = true;
        } else if let Some((pos, face, _)) = block {
            let arrow = self.entities.arrow_mut(slot);
            if projectile::touches_water(&self.world, arrow.hitbox()) {
                arrow.fall = 0.;
            } else {
                arrow.fall -= (stop[1] - before[1]).min(0.);
            }
            let velocity_sign = |v: f64| if v == 0.0 { 0.0 } else { v.signum() };
            arrow.pos = std::array::from_fn(|axis| {
                stop[axis] - velocity_sign(arrow.velocity[axis]) * f64::from(0.05_f32)
            });
            arrow.last_block = Some(self.world.block(pos));
            arrow.support_revision = u64::MAX;
            arrow.velocity = [0.0; 3];
            arrow.in_ground = true;
            arrow.shake = 7;
            arrow.critical = false;
            arrow.pierce = 0;
            arrow.pierced = None;
            arrow.changed = true;
            let burning = arrow.fire > 0;
            let trident = matches!(arrow.kind, Kind::Trident { .. });
            let projectile = (
                if trident {
                    crate::block::ProjectileKind::Trident
                } else {
                    crate::block::ProjectileKind::Arrow
                },
                arrow.kind.name(),
                arrow.owner,
            );
            let score = self.hit_target_block((pos, face), stop, 20, burning, projectile);
            self.arrow_hit_sound(slot);
            if trident {
                // A hit exactly on a face still belongs to the rod's block.
                let corner = [pos.x, pos.y, pos.z].map(f64::from);
                self.channel(
                    slot,
                    std::array::from_fn(|i| {
                        stop[i].clamp(corner[i] + 1e-5, corner[i] + 1.0 - 1e-5)
                    }),
                    None,
                );
            }
            self.world.game_event(
                &self.rules,
                glowberry_data::game_event::PROJECTILE_LAND,
                crate::world::vibrations::centre(pos),
                false,
                Some(self.world.block(pos)),
            );
            if let Some(score) = score {
                self.target_criteria(slot, stop, score);
            }
        }
        false
    }

    fn arrow_hit_entity(
        &mut self,
        slot: Slot,
        target: Target,
        owner: Option<(i32, [f64; 3], Aabb, bool)>,
    ) -> bool {
        let (target_id, target_type) = match target {
            Target::Player(index) => (self.players[index].entity_id, "minecraft:player"),
            Target::Crystal(slot) => (self.entities.crystal(slot).id, crate::entity::crystal::NAME),
            Target::Stand(slot) => (self.entities.stand(slot).id, crate::entity::stand::NAME),
            Target::Vehicle(slot) | Target::Fixture(slot) => (
                self.entities.identity(slot).0,
                self.entities.saved_fields(slot).0,
            ),
            Target::Mob(slot, part) => {
                let mob = self.entities.mob(slot);
                (mob.id + i32::from(part), mob.type_id.name())
            }
        };
        let attacker = owner.and_then(|(id, _, _, player)| {
            if player {
                return Some("minecraft:player");
            }
            self.entities
                .by_id(id)
                .filter(|&slot| Entities::is_mob(slot))
                .map(|slot| self.entities.mob(slot).type_id.name())
        });
        let event = match target {
            Target::Player(index) => {
                super::effects::Living::Player(index)
                    .enchantment_context(self)
                    .event
            }
            Target::Mob(slot, _) => {
                super::effects::Living::Mob(slot)
                    .enchantment_context(self)
                    .event
            }
            Target::Stand(slot) => {
                super::effects::Living::Stand(slot)
                    .enchantment_context(self)
                    .event
            }
            Target::Crystal(slot) | Target::Fixture(slot) | Target::Vehicle(slot) => {
                let pos = self.entities.identity(slot).2;
                enchanting::Event {
                    storm: self.world.storm_active(),
                    sky: self.world.sees_sky(block_at(pos)),
                    ..Default::default()
                }
            }
        };
        let arrow = self.entities.arrow_mut(slot);
        let trident = matches!(arrow.kind, Kind::Trident { .. });
        let kind = if trident {
            DamageKind::Trident
        } else {
            DamageKind::Arrow
        };
        let context = EnchantContext {
            direct: Some(arrow.kind.name()),
            damage: Some(kind.registry_name()),
            event,
            ..EnchantContext::arrow(target_type, attacker)
        };
        let piercing = arrow.pierce as i8 > 0;
        if piercing {
            let hit = std::sync::Arc::make_mut(arrow.pierced.get_or_insert_with(Default::default));
            if hit.len() > usize::from(arrow.pierce) {
                arrow.removed = true;
                return false;
            }
            hit.push(arrow::Pierced {
                id: target_id,
                killed: None,
            });
        }
        let id = arrow.id;
        let [x, _, z] = arrow.velocity;
        let punch = f64::from(enchanting::modify(
            &arrow.weapon,
            enchanting::MAIN,
            glowberry_data::enchantments::ValueKind::Knockback,
            0.0,
            context,
            None,
        )) * 0.6;
        let horizontal = x.hypot(z);
        let push = if punch > 0.0 && horizontal >= 1.0e-5 {
            [x / horizontal * punch, 0.1, z / horizontal * punch]
        } else {
            [0.0; 3]
        };
        let source = HitSource {
            cause: owner
                .map(|(id, position, ..)| (id, position))
                .or(Some((id, arrow.pos))),
            direct: Some(id),
            direction: Some([x, z]),
            push,
            part: match target {
                Target::Mob(_, part) => part,
                _ => 0,
            },
            ..HitSource::default()
        };
        let damage = arrow.damage(context, &mut self.rng);
        let burning = arrow.fire > 0;
        let landed = match target {
            Target::Player(index) => {
                let landed = self.hurt_with_source(index, kind, damage, source);
                if landed && !trident {
                    self.arrow_stuck_in_player(index, !piercing, burning);
                    if let Some((owner_id, _, _, true)) = owner
                        && self.players[index].entity_id != owner_id
                        && let Some(shooter) = self.players.iter().find(|p| p.entity_id == owner_id)
                    {
                        shooter.send(&play::GameEvent {
                            kind: play::GameEventKind::ArrowHitSound,
                            param: 0.0,
                        });
                    }
                }
                landed
            }
            Target::Vehicle(victim) => {
                let player = (arrow.owner != 0)
                    .then_some(arrow.owner)
                    .and_then(|uuid| self.all_players().find(|p| p.uuid.as_u128() == uuid));
                let cause = player
                    .map(|p| p.entity_id)
                    .or_else(|| owner.map(|(id, ..)| id));
                let hit = VehicleHit::Attributed {
                    creative: player.is_some_and(|p| p.game_mode == GameMode::Creative),
                    bypass: kind.has(glowberry_data::tags::damage_type::BYPASSES_INVULNERABILITY),
                };
                self.vehicle_shot(victim, slot, damage, hit, cause)
            }
            Target::Crystal(victim) => self.hit_crystal(victim, owner.map(|(id, ..)| id), false),
            Target::Stand(victim) => {
                let landed = self.damage_stand(victim, damage, kind, source);
                if landed {
                    let stand = self.entities.stand_mut(victim);
                    if burning {
                        stand.ignite(100);
                    }
                    if push != [0.; 3] {
                        let scale = stand.knockback_scale();
                        if scale > 0. {
                            stand.push([push[0] * scale, push[1], push[2] * scale]);
                        }
                    }
                }
                landed
            }
            Target::Fixture(victim) if self.entities.is_guided(victim) => {
                self.break_guided(victim, true);
                true
            }
            Target::Fixture(victim) => {
                let blow = self.blow_by(source.cause.map(|(id, _)| id), Force::Hit);
                let hit = self.knock(victim, blow);
                if hit && burning && !trident && victim.pool() == crate::entity::FRAMES {
                    let fire = &mut self.entities.frame_mut(victim).saved.fire;
                    *fire = (*fire).max(100);
                }
                hit
            }
            // A part takes the damage and nothing else that comes with an arrow.
            Target::Mob(victim, 1..) => {
                self.damage_mob_from(victim, damage, kind.registry_name(), source, 0, false)
            }
            Target::Mob(victim, 0) => {
                let mob = self.entities.mob_mut(victim);
                let previous_fire = mob.fire;
                if burning {
                    mob.ignite(100);
                }
                let landed =
                    self.damage_mob_from(victim, damage, kind.registry_name(), source, 0, false);
                let mob = self.entities.mob_mut(victim);
                if landed {
                    if !piercing && !trident {
                        mob.stick_arrow();
                    }
                    if push != [0.0; 3] {
                        let scale = mob.knockback_scale();
                        if scale > 0.0 {
                            mob.vel[0] += push[0] * scale;
                            mob.vel[1] += push[1];
                            mob.vel[2] += push[2] * scale;
                            mob.sync.mark_urgent();
                        }
                    }
                } else {
                    mob.fire = previous_fire;
                }
                landed
            }
        };
        if trident {
            let arrow = self.entities.arrow_mut(slot);
            if let Kind::Trident { dealt, .. } = &mut arrow.kind {
                *dealt = true;
            }
            arrow.changed = true;
            let [x, y, z] = arrow.velocity;
            arrow.velocity = [-x * 0.01, -y * 0.1, -z * 0.01];
            let pos = arrow.pos;
            if landed {
                match target {
                    Target::Player(i) => {
                        self.channel(slot, self.players[i].position, Some(context))
                    }
                    Target::Mob(mob, _) => {
                        self.channel(slot, self.entities.mob(mob).pos, Some(context))
                    }
                    Target::Stand(stand) => {
                        self.channel(slot, self.entities.stand(stand).pos, Some(context))
                    }
                    Target::Vehicle(vehicle) => {
                        self.channel(slot, self.entities.identity(vehicle).2, Some(context))
                    }
                    Target::Crystal(_) | Target::Fixture(_) => {}
                }
            }
            self.entity_sound("minecraft:item.trident.hit", pos, 1.0, 1.0);
            return false;
        }
        if landed {
            let ammunition = self.entities.arrow(slot).stack.clone();
            let living = match target {
                Target::Player(index) => Some(super::effects::Living::Player(index)),
                Target::Mob(slot, _) => Some(super::effects::Living::Mob(slot)),
                Target::Stand(slot) => Some(super::effects::Living::Stand(slot)),
                Target::Crystal(_) | Target::Fixture(_) | Target::Vehicle(_) => None,
            };
            if let Some(living) = living {
                if let Kind::Spectral { duration } = self.entities.arrow(slot).kind {
                    let glow = crate::effects::EffectId::named("minecraft:glowing").unwrap();
                    self.add_effect(living, crate::effects::Effect::new(glow, duration, 0, true));
                }
                if living.health(self) <= 0.
                    && let Some((id, _, _, true)) = owner
                    && let Some(index) = self.players.iter().position(|p| p.entity_id == id)
                {
                    self.arrow_criteria(index, slot, living.entity_type(self));
                }
                for effect in crate::potion::scaled(&ammunition) {
                    self.add_effect(living, effect);
                }
            }
        }
        let arrow = self.entities.arrow_mut(slot);
        if landed {
            arrow.removed = !piercing;
            self.arrow_hit_sound(slot);
            return piercing;
        } else {
            arrow.velocity = arrow.velocity.map(|v| v * -0.1);
            arrow.rotation[0] += 170.0 + self.rng.next_f32() * 20.0;
            arrow.changed = true;
            if length_squared(arrow.velocity) < 1.0e-7 {
                arrow.removed = true;
                if arrow.pickup == Pickup::Allowed {
                    let mut position = arrow.pos;
                    position[1] += f64::from(0.1_f32);
                    let stack = arrow.stack.clone();
                    self.spawn_item(position, [0.0; 3], stack, 10, None);
                }
            }
        }
        false
    }

    fn vehicle_shot(
        &mut self,
        victim: Slot,
        shot: Slot,
        damage: f32,
        hit: VehicleHit,
        cause: Option<i32>,
    ) -> bool {
        let arrow = self.entities.arrow(shot);
        let burning = arrow.fire > 0;
        let trident = matches!(arrow.kind, Kind::Trident { .. });
        // A burning projectile detonates a TNT cart before its damage check.
        let tnt = burning
            && victim.pool() == CARTS
            && self.entities.cart(victim).kind == crate::entity::cart::Kind::Tnt;
        let detonates = tnt
            && (self.entities.cart(victim).fuse >= 0
                || self
                    .world
                    .game_rules()
                    .get_bool("minecraft:tnt_explodes", true));
        if !detonates
            && !hit.bypasses_invulnerability()
            && self.entities.cargo(victim).saved.invulnerable()
        {
            return false;
        }
        if burning && !trident {
            let saved = &mut self.entities.cargo_mut(victim).saved;
            saved.fire = saved.fire.max(100);
        }
        if detonates {
            let speed = length_squared(self.entities.arrow(shot).velocity).sqrt();
            self.explode_cart(victim, speed, Some((shot, cause)));
            return true;
        }
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_DAMAGE,
            self.entities.identity(victim).2,
            false,
            None,
        );
        if victim.pool() == BOATS {
            self.hurt_boat(victim, damage, hit)
        } else {
            self.hurt_cart(victim, damage, hit, tnt)
        }
    }

    fn arrow_hit_sound(&mut self, slot: Slot) {
        let arrow = self.entities.arrow(slot);
        let source = arrow.extra.as_ref();
        if source.is_some_and(|nbt| nbt.bool("Silent") == Some(true)) {
            return;
        }
        let sounds = glowberry_data::StaticRegistry::get("minecraft:sound_event").unwrap();
        let name = source
            .and_then(|nbt| nbt.str("SoundEvent"))
            .and_then(|name| sounds.id_of(name))
            .map_or_else(|| arrow.hit_sound(), |id| sounds.entries[id as usize]);
        let position = arrow.pos;
        let pitch = 1.2 / (self.rng.next_f32() * 0.2 + 0.9);
        self.entity_sound(name, position, 1.0, pitch);
    }

    pub(super) fn pick_up_arrows(&mut self, index: usize) {
        let player = &self.players[index];
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !self.entities.has_arrows()
        {
            return;
        }
        let b = player.hitbox();
        let area = Aabb {
            min: [b.min[0] - 1.0, b.min[1] - 0.5, b.min[2] - 1.0],
            max: [b.max[0] + 1.0, b.max[1] + 0.5, b.max[2] + 1.0],
        };
        let mut reachable = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(&area, |slot| {
            if slot.pool() == ARROWS {
                let arrow = self.entities.arrow(slot);
                if !arrow.removed
                    && (arrow.in_ground || arrow.kind.returning())
                    && (!matches!(arrow.kind, Kind::Trident { .. })
                        || arrow.owner == 0
                        || arrow.owner == player.uuid.as_u128())
                    && arrow.shake == 0
                    && intersects(&area, &arrow.hitbox())
                {
                    reachable.push(slot);
                }
            }
        });
        let collector = player.entity_id;
        for slot in reachable {
            let player = &mut self.players[index];
            let arrow = self.entities.arrow_mut(slot);
            match arrow.pickup {
                Pickup::Disallowed if !arrow.kind.returning() => continue,
                Pickup::Creative if player.game_mode != GameMode::Creative => continue,
                // Loyalty hands even an uncollectable trident back to its owner.
                Pickup::Allowed | Pickup::Disallowed => {
                    let leftover = player.inventory.add(arrow.stack.clone());
                    if !leftover.is_empty() && player.game_mode != GameMode::Creative {
                        arrow.stack = leftover;
                        continue;
                    }
                }
                Pickup::Creative => {}
            }
            arrow.removed = true;
            let id = arrow.id;
            let body = encode(&play::TakeItemEntity {
                item_entity_id: id,
                collector_entity_id: collector,
                amount: 1,
            });
            for viewer in self.players.iter().filter(|p| p.tracking.contains(&id)) {
                viewer.send_bytes(body.clone());
            }
        }
    }

    pub(super) fn sync_arrow(&mut self, slot: Slot, viewers: bool) {
        let arrow = self.entities.arrow_mut(slot);
        if arrow.removed {
            return;
        }
        let changed = std::mem::take(&mut arrow.changed);
        let interval = arrow.kind.projectile().interval;
        self.sync_flight(slot, viewers, interval, changed);
        if changed && viewers {
            let arrow = self.entities.arrow(slot);
            self.broadcast_entity(arrow.id, metadata(arrow));
        }
    }
}

pub(super) fn pairing(arrow: &Arrow, track: &crate::entity::Tracking) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: arrow.id,
        uuid: Uuid::from_u128(arrow.uuid),
        kind: i32::from(EntityTypeId::from_name(arrow.kind.name()).unwrap().0),
        position: track.base,
        pitch: track.rotation()[1],
        yaw: track.rotation()[0],
        head_yaw: 0.0,
        data: arrow.owner_id,
        velocity: track.velocity.map(f64::from),
    });
    [add, metadata(arrow)]
}

fn metadata(arrow: &Arrow) -> Bytes {
    let flags = u8::from(arrow.critical) | (u8::from(arrow.kind.returning()) << 1);
    let mut values = SmallVec::<[_; 7]>::from_slice(&[
        (
            play::ENTITY_SHARED_FLAGS,
            EntityData::Byte(u8::from(arrow.fire_visible)),
        ),
        (play::ENTITY_NO_GRAVITY, EntityData::Bool(arrow.no_gravity)),
        (play::ARROW_FLAGS, EntityData::Byte(flags)),
        (play::ARROW_PIERCE_LEVEL, EntityData::Byte(arrow.pierce)),
        (play::ARROW_IN_GROUND, EntityData::Bool(arrow.in_ground)),
    ]);
    match arrow.kind {
        Kind::Arrow => values.push((play::ARROW_EFFECT_COLOUR, EntityData::VarInt(arrow.colour))),
        Kind::Spectral { .. } => {}
        Kind::Trident { loyalty, .. } => {
            values.push((play::TRIDENT_LOYALTY, EntityData::Byte(loyalty)));
            values.push((
                play::TRIDENT_FOIL,
                EntityData::Bool(crate::inventory::is_enchanted(&arrow.stack)),
            ));
        }
    }
    encode(&play::SetEntityData {
        entity_id: arrow.id,
        values: &values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_flags_and_embedded_state_use_vanilla_metadata_slots() {
        let mut arrow = Arrow::new(42, [0.0; 3], [0.0; 3]);
        arrow.id = 42;
        arrow.critical = true;
        arrow.in_ground = true;
        assert_eq!(
            &metadata(&arrow)[..],
            &[
                102, 42, 0, 0, 0, 5, 8, 0, 8, 0, 1, 9, 0, 0, 10, 8, 1, 11, 1, 255, 255, 255, 255,
                15, 255
            ]
        );
    }
}
