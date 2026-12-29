//! The game thread's side of redstone: what blocks can't do alone.

mod piston;
mod targets;

#[cfg(test)]
pub(super) mod tests;

use std::cell::Cell;

use glowberry_data::{Aabb, property::Direction};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use smallvec::SmallVec;

use super::{
    GameMode, Player,
    fixtures::{Blow, Force},
    projectiles::Shot,
};
use crate::{
    block::{
        BlockWorld, DirectionExt, Dispense, EntityView, Felt, dispense_slot, dispenser::Launch,
        entered_tripwire, hit_target, is_plate, is_target, is_tripwire, stepped_on,
    },
    entity::{Entities, Slot, arrow::Pickup, intersects, projectile},
    world::vibrations::Cause,
};

#[cfg(test)]
pub(super) use glowberry_block_updates::block::interact::builder;
/// The players and entities, as blocks see them.
#[derive(Clone, Copy)]
pub struct Present<'a> {
    pub entities: &'a Entities,
    pub(super) players: &'a [Player],
}

type LastCount = Cell<Option<(Aabb, Felt, u32)>>;

/// Only the standing pass borrows a slot for repeated occupancy queries.
pub struct Occupants<'a> {
    pub(crate) present: Present<'a>,
    last: Option<&'a LastCount>,
}

impl<'a> Present<'a> {
    pub(crate) fn for_blocks(self) -> Occupants<'a> {
        Occupants {
            present: self,
            last: None,
        }
    }
}

pub(super) struct ShotPermissions {
    pub(super) may_interact: bool,
    may_break: bool,
}

/// How far a dispenser's throws stray from their line.
const DISPENSER_SPREAD: f64 = 0.103365;

/// Where a block throws an item from and how fast.
pub(super) fn ejection(
    pos: BlockPos,
    facing: Direction,
    spread: f64,
    mut draw: impl FnMut() -> f64,
) -> ([f64; 3], [f64; 3]) {
    let mut position = dispense_slot(pos, facing);
    position[1] -= if facing.is_horizontal() {
        0.15625
    } else {
        0.125
    };
    let step = facing.step().map(f64::from);
    let speed = draw() * 0.1 + 0.2;
    let velocity =
        [step[0] * speed, 0.2, step[2] * speed].map(|centre| centre + spread * (draw() - draw()));
    (position, velocity)
}

/// The blocks a body reaches along one axis.
fn span(bounds: &Aabb, axis: usize) -> std::ops::RangeInclusive<i32> {
    (bounds.min[axis] + 1e-5).floor() as i32..=(bounds.max[axis] - 1e-5).floor() as i32
}

/// The blocks a body reaches into, and the one its feet are in.
fn cells(bounds: &Aabb) -> impl Iterator<Item = BlockPos> + use<> {
    let feet = bounds.min[1].floor() as i32;
    let [xs, ys, zs] = [0, 1, 2].map(|axis| span(bounds, axis));
    (feet.min(*ys.start())..=*ys.end()).flat_map(move |y| {
        let zs = zs.clone();
        xs.clone()
            .flat_map(move |x| zs.clone().map(move |z| BlockPos::new(x, y, z)))
    })
}

/// Steps on whatever a body stands on or reaches into.
fn press_within(level: &mut BlockWorld<'_>, bounds: &Aabb, grounded: bool) {
    // A plate is felt in the block the feet are in, a tripwire in any block
    // the body reaches.
    let feet = bounds.min[1].floor() as i32;
    for pos in cells(bounds) {
        let state = level.block(pos);
        if pos.y == feet
            && grounded
            && let Some(stand) = level.behaviour(state).stood_on
        {
            stand(level, pos, state, bounds.min[1] - f64::from(pos.y));
        }
        if pos.y == feet && is_plate(state) {
            stepped_on(level, pos, state);
        } else if is_tripwire(state) {
            entered_tripwire(level, pos, state);
        }
    }
}

impl EntityView for Present<'_> {
    fn cart_signal(&self, area: &Aabb) -> Option<u8> {
        let mut signal = None;
        let mut container = false;
        let mut command = false;
        self.entities.visit_sections(area, |slot| {
            if slot.pool() != crate::entity::CARTS || command {
                return;
            }
            let cart = self.entities.cart(slot);
            if cart.removed || !intersects(area, &cart.bounds()) {
                return;
            }
            command = cart.kind == crate::entity::cart::Kind::Command;
            if command || (!container && cart.kind.storage().is_some()) {
                signal = Some(cart.signal());
                container = true;
            } else {
                signal.get_or_insert(0);
            }
        });
        signal
    }

    fn frame_signal(&self, at: BlockPos, face: Direction) -> Option<u8> {
        self.entities.frame_signal(at, face)
    }

    fn player_near(&self, pos: BlockPos, radius: i32) -> bool {
        self.players.iter().any(|player| {
            let [x, y, z] = player.position;
            // Only living, non-spectating players keep fire spreading.
            player.game_mode != GameMode::Spectator
                && !player.vitals.is_dead()
                && (x - f64::from(pos.x)).powi(2)
                    + (y - f64::from(pos.y)).powi(2)
                    + (z - f64::from(pos.z)).powi(2)
                    < f64::from(radius).powi(2)
        })
    }

    fn count_in(&self, area: &Aabb, felt: Felt) -> u32 {
        if felt == Felt::Arrows {
            return self.entities.count_in(area, felt);
        }
        let players = self
            .players
            .iter()
            .filter(|player| player.game_mode != GameMode::Spectator)
            .filter(|player| intersects(area, &player.hitbox()))
            .count();
        players as u32 + self.entities.count_in(area, felt)
    }
}

impl EntityView for Occupants<'_> {
    fn cart_signal(&self, area: &Aabb) -> Option<u8> {
        self.present.cart_signal(area)
    }

    fn frame_signal(&self, at: BlockPos, face: Direction) -> Option<u8> {
        self.present.frame_signal(at, face)
    }

    fn player_near(&self, pos: BlockPos, radius: i32) -> bool {
        self.present.player_near(pos, radius)
    }

    fn count_in(&self, area: &Aabb, felt: Felt) -> u32 {
        let Some(last) = self.last else {
            return self.present.count_in(area, felt);
        };
        if let Some((bounds, criterion, count)) = last.get()
            && criterion == felt
            && bounds == *area
        {
            return count;
        }
        let count = self.present.count_in(area, felt);
        last.set(Some((*area, felt, count)));
        count
    }
}

impl super::Game {
    /// Presses the idle pressure plates that players and entities stand in,
    /// and the slack tripwire they touch.
    pub(super) fn step_on_plates(&mut self) {
        if !self.world.has_step_triggers(&self.rules) {
            self.world.blame(Cause::default());
            return;
        }
        // In a frozen world only the players and what they are on.
        let still = self.pace.is_still().then(|| self.player_mounts());
        let view = Present {
            entities: &self.entities,
            players: &self.players,
        };
        // Bodies stay put throughout this pass. Each still runs its own standing
        // hooks, but a pile on one idle plate only needs one occupancy scan.
        let last = Cell::new(None);
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes)
            .with_entities(Occupants {
                present: view,
                last: Some(&last),
            });
        let listening = level.world_mut().is_some_and(|world| world.listening());
        let players = view
            .players
            .iter()
            .filter(|player| player.game_mode != GameMode::Spectator)
            .map(|player| (player.hitbox(), player.on_ground, player.cause()));
        let entities = (0..view.entities.len()).filter_map(|index| {
            let slot = view.entities.at(index);
            let waits = |mounts: &SmallVec<[Slot; 2]>| !mounts.contains(&view.entities.root(slot));
            // Projectiles have pressed what they are in already.
            if slot.is_projectile()
                || view.entities.intangible(slot)
                || still.as_ref().is_some_and(waits)
            {
                return None;
            }
            let cause = if listening {
                super::shriekers::cause(view.entities, view.players, slot)
            } else {
                Cause::default()
            };
            Some((
                view.entities.bounds(slot)?,
                view.entities.on_ground(slot),
                cause,
            ))
        });
        for (bounds, grounded, cause) in players.chain(entities) {
            if let Some(world) = level.world_mut() {
                if !world.has_step_triggers_in(&self.rules, span(&bounds, 0), span(&bounds, 2)) {
                    continue;
                }
                world.blame(cause);
            }
            press_within(&mut level, &bounds, grounded);
        }
        let effects = level.effects;
        self.world.blame(Cause::default());
        self.apply_effects(effects);
    }

    /// Presses the plates, wires and buttons around a projectile that was at
    /// `before` when its turn began. It does so once it has got to where it is
    /// going and before it hits anything there.
    pub(super) fn press_in_flight(&mut self, slot: Slot, before: [f64; 3]) {
        let Some(bounds) = self.entities.bounds(slot) else {
            return;
        };
        let arrow = slot.pool() == crate::entity::ARROWS;
        let (x, z) = (span(&bounds, 0), span(&bounds, 2));
        if !(self.world).has_flight_triggers_in(&self.rules, x, z, arrow) {
            return;
        }
        let (world, rules) = (&self.world, &self.rules);
        if !cells(&bounds).any(|pos| {
            let state = world.block(pos);
            is_plate(state)
                || is_tripwire(state)
                || arrow && rules.behaviour(state).arrow_inside.is_some()
        }) {
            return;
        }
        // The blocks look for it where it is now.
        let at = self.entities.identity(slot).2;
        self.entities.file(slot, before, at);
        let mut level = blocks!(self);
        // The box of a wind charge reaches into the block below, so its feet
        // don't say which plate it is in.
        for pos in cells(&bounds) {
            let state = level.block(pos);
            if is_plate(state) {
                stepped_on(&mut level, pos, state);
            } else if is_tripwire(state) {
                entered_tripwire(&mut level, pos, state);
            } else if arrow && let Some(enter) = level.behaviour(state).arrow_inside {
                enter(&mut level, pos, state);
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
        self.entities.file(slot, at, before);
    }

    /// Tells the comparators beside each container whose contents changed.
    pub(super) fn notify_container_changes(&mut self) {
        if self.world.container_changes.is_empty() {
            return;
        }
        let mut changed = std::mem::take(&mut self.world.container_changes);
        let mut level = blocks!(self);
        for pos in changed.drain(..) {
            crate::block::display::changed(&mut level, pos);
        }
        let effects = level.effects;
        self.world.container_changes = changed;
        self.apply_effects(effects);
    }

    /// Projectiles tilt dripleaves, pulse targets and run each block's own
    /// projectile-hit behaviour. Burning arrows can also ignite a dry block.
    pub(super) fn hit_target_block(
        &mut self,
        (pos, face): (BlockPos, Direction),
        point: [f64; 3],
        duration: u32,
        burning: bool,
        projectile: (crate::block::ProjectileKind, &str, u128),
    ) -> Option<u8> {
        self.hit_target_block_with((pos, face), point, duration, burning, projectile, None)
    }

    /// Runs the struck block's projectile reaction immediately while deferring
    /// any resulting item drops into `deferred_drops`.
    pub(super) fn hit_target_block_deferring_drops(
        &mut self,
        (pos, face): (BlockPos, Direction),
        point: [f64; 3],
        duration: u32,
        burning: bool,
        projectile: (crate::block::ProjectileKind, &str, u128),
        deferred_drops: &mut Vec<crate::block::Effect>,
    ) -> Option<u8> {
        self.hit_target_block_with(
            (pos, face),
            point,
            duration,
            burning,
            projectile,
            Some(deferred_drops),
        )
    }

    pub(super) fn shot_permissions(&self, owner: u128, pos: BlockPos) -> ShotPermissions {
        let shooter = self.players.iter().position(|p| p.uuid.as_u128() == owner);
        let may_interact = if let Some(index) = shooter {
            !self.spawn_protects(index, pos)
        } else {
            owner == 0
                || self
                    .world
                    .game_rules()
                    .get_bool("minecraft:mob_griefing", true)
                || self.entities.find_mob_by_uuid(owner).is_none()
        };
        ShotPermissions {
            may_interact,
            may_break: may_interact
                && shooter.is_none_or(|i| self.players[i].game_mode.may_build()),
        }
    }

    fn hit_target_block_with(
        &mut self,
        (pos, face): (BlockPos, Direction),
        point: [f64; 3],
        duration: u32,
        burning: bool,
        projectile: (crate::block::ProjectileKind, &str, u128),
        deferred_drops: Option<&mut Vec<crate::block::Effect>>,
    ) -> Option<u8> {
        let mut score = None;
        let state = self.world.block(pos);
        let (kind, name, owner) = projectile;
        let ShotPermissions {
            may_interact,
            may_break,
        } = self.shot_permissions(owner, pos);
        let hit = crate::block::ProjectileHit {
            face,
            point,
            entity_type: glowberry_data::EntityTypeId::from_name(name),
            kind,
            may_break,
            burning,
            shooter: self.fireball_shooter(owner).map(|(id, _)| id),
        };
        let mut level = blocks!(self);
        if burning
            && crate::block::interactions::lightable(state)
            && (may_interact || !glowberry_data::tags::block::CAMPFIRES.contains(state.block().0))
        {
            let lit = state.with(glowberry_data::property::LIT, true).unwrap();
            level.set_block(pos, lit, crate::block::flags::DEFAULT);
        } else if let Some(on_hit) = level.behaviour(state).projectile_hit {
            on_hit(&mut level, pos, state, hit);
        } else if is_target(state) {
            score = Some(hit_target(&mut level, pos, state, point, duration));
        } else {
            return None;
        }
        let effects = level.effects;
        match deferred_drops {
            Some(out) => self.apply_effects_deferring_drops(effects, out),
            None => self.apply_effects(effects),
        }
        score
    }

    /// Sends what a dispenser or dropper let go of on its way.
    pub(super) fn dispense(&mut self, pos: BlockPos, facing: Direction, item: Dispense) {
        let step = facing.step().map(f64::from);
        match item {
            Dispense::TryVehicle(slot, one) => {
                let pulse = crate::block::dispenser::Pulse { pos, facing, slot };
                let vehicle = self.container_vehicle(crate::block::relative(pos, facing));
                let taken =
                    vehicle.map(|vehicle| self.entities.cargo_mut(vehicle).insert(&one) == 1);
                let mut level = blocks!(self);
                match taken {
                    Some(true) => pulse.transferred(&mut level),
                    Some(false) => {}
                    None => pulse.drop(&mut level, &one),
                }
                let effects = level.effects;
                self.apply_effects(effects);
            }
            Dispense::Finish(slot, pending) => {
                let pulse = crate::block::dispenser::Pulse { pos, facing, slot };
                let mut level = blocks!(self);
                pulse.complete(&mut level, pending);
                let effects = level.effects;
                self.apply_effects(effects);
            }
            Dispense::Target(target, slot, stack, next) => {
                let pulse = crate::block::dispenser::Pulse { pos, facing, slot };
                let success =
                    self.dispenser_target(crate::block::relative(pos, facing), target, &stack);
                let mut level = blocks!(self);
                pulse.resume(&mut level, &stack, target, next, success);
                let effects = level.effects;
                self.apply_effects(effects);
            }
            Dispense::Boat(kind, at, stack) => {
                let yaw = match facing {
                    Direction::East => -90.,
                    Direction::North => 180.,
                    Direction::West => 90.,
                    _ => 0.,
                };
                let boat = crate::entity::boat::Boat::new(
                    kind,
                    crate::host::uuid().as_u128(),
                    at,
                    [yaw, 0.],
                );
                self.launch_boat(boat, &stack);
            }
            Dispense::Release(at, stack) => self.release_bucket(at, &stack),
            Dispense::Stand(cell, stack) => {
                let yaw = match facing {
                    Direction::South => 0.,
                    Direction::West => 90.,
                    Direction::North => 180.,
                    _ => 270.,
                };
                let [x, y, z] = [cell.x, cell.y, cell.z].map(f64::from);
                self.dispense_stand(&stack, [x + 0.5, y, z + 0.5], yaw);
            }
            Dispense::Cart(at, stack) => {
                if let Some(mut cart) =
                    crate::entity::cart::Cart::from_item(&stack, at, self.world.block(at), false)
                {
                    // A dispenser places the axle an eighth of a block past the centre.
                    for i in [0, 2] {
                        cart.pos[i] += step[i] * 0.125;
                    }
                    cart.sync.base = cart.pos;
                    let at = cart.pos;
                    self.spawn_cart(cart, at);
                }
            }
            Dispense::Crafted(recipe, ingredients) => {
                let region = Aabb {
                    min: [pos.x - 8, pos.y - 8, pos.z - 8].map(f64::from),
                    max: [pos.x + 9, pos.y + 9, pos.z + 9].map(f64::from),
                };
                for index in 0..self.players.len() {
                    let player = &self.players[index];
                    if player.game_mode != GameMode::Spectator
                        && intersects(&region, &player.hitbox())
                    {
                        self.trigger(
                            index,
                            "minecraft:crafter_recipe_crafted",
                            super::advancements::Event {
                                recipe: Some(recipe),
                                ingredients: &ingredients,
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            Dispense::Craft { stack, try_vehicle } => {
                use glowberry_terrain::random::Rng;
                let mut left = stack.count();
                if try_vehicle
                    && let Some(slot) = self.container_vehicle(crate::block::relative(pos, facing))
                {
                    left -= self.entities.cargo_mut(slot).insert(&stack);
                }
                if left == 0 {
                    return;
                }
                let (position, velocity) = ejection(pos, facing, DISPENSER_SPREAD, || {
                    self.world.block_random.next_double()
                });
                #[cfg(test)]
                if let Some(trace) = &mut self.world.trace {
                    trace.push(crate::world::Traced::Eject(
                        position,
                        velocity,
                        stack.item(),
                        left,
                    ));
                }
                self.spawn_item(position, velocity, stack.with_count(left), 0, None);
                let face = crate::block::redstone::POWER_ORDER
                    .iter()
                    .position(|&d| d == facing)
                    .unwrap();
                let mut level = blocks!(self);
                level.level_event(None, 1049, pos, 0);
                level.level_event(None, 2010, pos, face as i32);
                let effects = level.effects;
                self.apply_effects(effects);
            }
            Dispense::Drop(stack) => {
                let (position, velocity) =
                    ejection(pos, facing, DISPENSER_SPREAD, || self.rng.next_f64());
                self.spawn_item(position, velocity, stack, 0, None);
            }
            Dispense::Shoot(ammunition) => {
                let Some(launch) = crate::block::dispenser::launch(&ammunition) else {
                    return;
                };
                let position = std::array::from_fn(|i| {
                    f64::from([pos.x, pos.y, pos.z][i])
                        + 0.5
                        + step[i] * launch.scale
                        + launch.offset[i]
                });
                self.shoot_ammunition(
                    (0, 0),
                    position,
                    facing,
                    launch,
                    Pickup::Allowed,
                    &ammunition,
                );
            }
        }
    }

    /// Shoots an item from `position` as fast as a dispenser would.
    pub(super) fn shoot_ammunition(
        &mut self,
        owner: (i32, u128),
        position: [f64; 3],
        facing: Direction,
        launch: Launch,
        pickup: Pickup,
        ammunition: &ItemStack,
    ) {
        let step = facing.step().map(f64::from);
        if ammunition.item().name() == "minecraft:fire_charge" {
            // Unlike a blaze the dispenser starts the charge at full speed.
            let velocity =
                projectile::launch(step, launch.power, launch.uncertainty, &mut self.rng);
            let mut ball = crate::entity::fireball::Fireball::new(
                crate::host::uuid().as_u128(),
                position,
                velocity,
            );
            ball.velocity = velocity;
            ball.carry(&ammunition.with_count(1));
            self.release(owner, ball);
            return;
        }
        let ammunition = ammunition.with_count(1);
        let trident = ammunition.item().name() == projectile::TRIDENT.name;
        let ty = if trident {
            &projectile::TRIDENT
        } else if ammunition.item().name() == projectile::ROCKET.name {
            &projectile::ROCKET
        } else {
            projectile::Thrown::from_item(ammunition.item())
                .map_or(&projectile::ARROW, |kind| kind.projectile())
        };
        self.launch_projectile(
            ty,
            Shot {
                owner,
                position,
                direction: step,
                inherited: [0.; 3],
                speed: launch.power,
                spread: launch.uncertainty,
                base_damage: 2.0,
                critical: false,
                pickup,
                weapon: if trident {
                    ammunition.clone()
                } else {
                    ItemStack::EMPTY
                },
                ammunition,
            },
        );
    }

    /// Carries every block a piston is moving half a block on, or sets it
    /// down, in the order the blocks set off.
    pub(super) fn tick_moving_blocks(&mut self) {
        if self.world.moving_blocks.is_empty() {
            return;
        }
        let mut moving = std::mem::take(&mut self.world.moving_blocks);
        // The entities move meanwhile, so blocks can't ask about them until the end.
        let landing = if self.entities.has_frames() {
            moving.clone()
        } else {
            Vec::new()
        };
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        let mut pushes = piston::Pushes::default();
        let mut frames = smallvec::SmallVec::<[_; 4]>::new();
        level.advance_pistons(&mut moving, |level, pos, block| {
            if !(self.entities.is_empty() && self.players.is_empty()) {
                frames.extend(pushes.advance(
                    level,
                    &mut self.entities,
                    &mut self.players,
                    pos,
                    block,
                ));
            }
        });
        let effects = level.effects;
        moving.append(&mut self.world.moving_blocks);
        self.world.moving_blocks = moving;
        for frame in frames {
            self.knock(frame, Blow::of(Force::Shove));
        }
        self.apply_effects(effects);
        if !landing.is_empty() {
            self.edit_blocks(|level| {
                for pos in landing {
                    if level.moving_block(pos).is_none() {
                        crate::block::redstone::notify_comparators(level, pos);
                    }
                }
            });
        }
    }
}

#[cfg(test)]
impl super::Game {
    /// Summons what a layout asks for, as the probe's `summon` does.
    pub(super) fn summon_for_trace(&mut self, kind: &str, position: [f64; 3], nbt: &str) {
        let data = if nbt.is_empty() {
            Default::default()
        } else {
            super::commands::saved_compound(nbt).unwrap()
        };
        if kind == "lightning_bolt" {
            self.strike(position, data.bool("visual").unwrap_or(false), None);
        } else {
            self.summon(&format!("minecraft:{kind}"), position, data)
                .unwrap();
        }
    }

    /// The moving piston blocks in a layout's bounds, as the probe lists them.
    pub(super) fn moving_for_trace(
        &self,
        &[min_x, min_z, max_x, max_z]: &[i32; 4],
        base: i32,
        heights: std::ops::RangeInclusive<i32>,
    ) -> Vec<String> {
        let mut found: Vec<_> = self
            .world
            .moving_blocks
            .iter()
            .filter(|pos| {
                (min_x..=max_x).contains(&pos.x)
                    && (min_z..=max_z).contains(&pos.z)
                    && heights.contains(&(pos.y - base))
            })
            .filter_map(|&pos| Some((pos, self.world.moving_block(pos)?)))
            .collect();
        found.sort_by_key(|(pos, _)| (pos.y, pos.z, pos.x));
        found.dedup_by_key(|(pos, _)| *pos);
        found
            .into_iter()
            .map(|(pos, moving)| {
                format!(
                    "m {},{},{} {} {} {} {} {:?}",
                    pos.x,
                    pos.y - base,
                    pos.z,
                    moving.state.id(),
                    format!("{:?}", moving.facing).to_lowercase(),
                    moving.extending,
                    moving.source,
                    f32::from(moving.steps) / 2.0,
                )
            })
            .collect()
    }

    /// The entities a layout left, as the probe lists them.
    pub(super) fn entities_for_trace(&mut self, base: i32) -> Vec<String> {
        use crate::entity::saved::StoredEntity;
        let slots: Vec<_> = self.entities.all_slots().collect();
        let mut lines: Vec<String> = slots
            .into_iter()
            .filter_map(|slot| self.entities.snapshot(slot))
            .filter_map(|entity| {
                let place =
                    |pos: [f64; 3]| format!("{} {} {}", pos[0], pos[1] - f64::from(base), pos[2]);
                Some(match entity {
                    StoredEntity::Item(item) => {
                        use std::fmt::Write;
                        let describe = |stack: &ItemStack| {
                            format!(
                                "{}x{}",
                                stack.item().name().trim_start_matches("minecraft:"),
                                stack.count()
                            )
                        };
                        let mut line =
                            format!("n item {} {}", place(item.pos), describe(&item.stack));
                        if let Some(Some(glowberry_protocol::item::Component::Container(slots))) =
                            crate::enchantments::component(&item.stack, "minecraft:container")
                        {
                            for (index, slot) in slots.iter().enumerate() {
                                if let Some(stack) = slot {
                                    write!(line, " {index}:{}", describe(stack)).unwrap();
                                }
                            }
                        }
                        if item.stack.item().name().ends_with("shulker_box") {
                            let storage = crate::block::placed::unpack_shulker(&item.stack);
                            if let Some(extra) = storage.extra {
                                if let Some(name) = extra.str("CustomName") {
                                    write!(line, " name={name}").unwrap();
                                }
                                if let Some(lock) = extra.compound("lock") {
                                    write!(line, " lock={}", lock.str("items").unwrap()).unwrap();
                                }
                                if let Some(loot) = extra.str("LootTable") {
                                    write!(
                                        line,
                                        " loot={loot}/{}",
                                        extra.long("LootTableSeed").unwrap_or(0)
                                    )
                                    .unwrap();
                                }
                            }
                        }
                        line
                    }
                    StoredEntity::Mob(mob) => format!(
                        "n {} {}",
                        mob.type_id.name().trim_start_matches("minecraft:"),
                        place(mob.pos)
                    ),
                    StoredEntity::Arrow(arrow) => format!(
                        "n {} {}",
                        arrow.kind.name().trim_start_matches("minecraft:"),
                        place(arrow.pos)
                    ),
                    StoredEntity::Fireball(ball) => format!(
                        "n {} {}",
                        ball.name().trim_start_matches("minecraft:"),
                        place(ball.pos)
                    ),
                    StoredEntity::Boat(boat) => format!(
                        "n {} {}",
                        boat.kind.name().trim_start_matches("minecraft:"),
                        place(boat.pos)
                    ),
                    StoredEntity::Cart(cart) => {
                        use std::fmt::Write;
                        let mut line = format!(
                            "n {} {}",
                            cart.kind.name().trim_start_matches("minecraft:"),
                            place(cart.pos)
                        );
                        if cart.kind == crate::entity::cart::Kind::Tnt {
                            write!(line, " fuse={}", cart.fuse).unwrap();
                        }
                        if cart.kind == crate::entity::cart::Kind::Hopper {
                            write!(line, " enabled={}", cart.enabled).unwrap();
                        }
                        for (i, stack) in cart
                            .cargo
                            .items
                            .as_deref()
                            .unwrap_or_default()
                            .iter()
                            .enumerate()
                        {
                            if !stack.is_empty() {
                                write!(line, " {i}:{}x{}", stack.item().name(), stack.count())
                                    .unwrap();
                            }
                        }
                        line
                    }
                    StoredEntity::Tnt(tnt) => {
                        format!("n tnt {} fuse={}", place(tnt.pos), tnt.fuse)
                    }
                    StoredEntity::FallingBlock(block) => format!(
                        "n falling_block {} state={}",
                        place(block.pos),
                        block.state.id()
                    ),
                    _ => return None,
                })
            })
            .collect();
        for knot in self.entities.links.knots() {
            let [x, y, z] = super::leads::knot_position(knot.pos);
            lines.push(format!("n leash_knot {x} {} {z}", y - f64::from(base)));
        }
        lines.sort();
        lines
    }

    pub(super) fn discard_entities_for_trace(&mut self) {
        self.entities.remove_where(|_, _| true);
    }
}
