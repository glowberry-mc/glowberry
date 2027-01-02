//! Client positions drive travel. Predict enough motion to check a packet,
//! account for falls and measure the speed lost against a wall.
use glowberry_data::{
    Aabb, BlockState, EquipmentSlot, ItemId, block as blocks,
    property::{BOTTOM, DISTANCE, FACING, OPEN},
    tags,
};
use glowberry_protocol::packets::{
    block::BlockPos,
    play::{self, EntityPose, GameMode, MovePlayer},
};

use super::{Game, Player, kick, survival::Stance};
use crate::{
    block,
    entity::{
        current::Immersion,
        intersects,
        mob::block_at,
        physics::{self, Terrain},
        projectile::{length_squared, touches_fluid, touches_water},
    },
    host::Instant,
    inventory,
    vitals::DamageKind,
    world::{
        World,
        chunk::{Chunk, ChunkPos},
    },
};

const INVALID_MOVEMENT: &str = "multiplayer.disconnect.invalid_player_movement";

/// Speed and collision checks use the nearest position a client can report.
pub(super) fn bounded_position([x, y, z]: [f64; 3]) -> [f64; 3] {
    [
        x.clamp(-3.0e7, 3.0e7),
        y.clamp(-2.0e7, 2.0e7),
        z.clamp(-3.0e7, 3.0e7),
    ]
}

/// Most moves, including the support and clearance checks, stay in one chunk.
struct Nearby<'a> {
    world: &'a World,
    centre: ChunkPos,
    chunk: Option<&'a Chunk>,
    feet: f64,
    sneaking: bool,
    boots: ItemId,
    fall: f64,
}

impl<'a> Nearby<'a> {
    fn new(world: &'a World, player: &Player) -> Self {
        let [x, feet, z] = player.position;
        let centre = ChunkPos::containing(x, z);
        Self {
            world,
            centre,
            chunk: world.loaded(centre),
            feet,
            sneaking: player.sneaking,
            boots: player.inventory.slot(8).item(),
            fall: player.vitals.fall_distance,
        }
    }

    fn unsupported(&self, bounds: Aabb) -> bool {
        let mut below = bounds;
        below.min[1] -= 0.6125;
        if self
            .world
            .solid_bodies
            .iter()
            .any(|body| intersects(&body.bounds, &below))
        {
            return false;
        }
        let mut lo = bounds.min.map(|v| (v - 0.0625).floor() as i32);
        lo[1] = (bounds.min[1] - 0.6125).floor() as i32;
        let hi = bounds.max.map(|v| (v + 0.0625).floor() as i32);
        (lo[0]..=hi[0]).all(|x| {
            (lo[2]..=hi[2]).all(|z| {
                (lo[1]..=hi[1]).all(|y| self.block(BlockPos::new(x, y, z)).data().is_air())
            })
        })
    }

    fn sliding(&self, [x, y, z]: [f64; 3]) -> bool {
        // Honey is inset by a sixteenth. The player can touch its side while
        // occupying the same block cell without colliding with its top.
        if y.rem_euclid(1.) >= 0.9375 {
            return false;
        }
        let feet = block_at([x, y, z]);
        for bx in (x - 0.3).floor() as i32..=(x + 0.3).floor() as i32 {
            for bz in (z - 0.3).floor() as i32..=(z + 0.3).floor() as i32 {
                if ((x - f64::from(bx) - 0.5).abs() >= 0.7374999
                    || (z - f64::from(bz) - 0.5).abs() >= 0.7374999)
                    && self.block(BlockPos::new(bx, feet.y, bz)) == blocks::HONEY_BLOCK
                {
                    return true;
                }
            }
        }
        false
    }

    fn climbing(&self, feet: BlockPos) -> bool {
        let state = self.block(feet);
        if tags::block::CLIMBABLE.contains(state.block().0) {
            return true;
        }
        if state.get(OPEN) == Some(true) && tags::block::TRAPDOORS.contains(state.block().0) {
            let below = self.block(BlockPos::new(feet.x, feet.y - 1, feet.z));
            return below.block() == blocks::LADDER.block()
                && below.get(FACING) == state.get(FACING);
        }
        false
    }
}

impl Terrain for Nearby<'_> {
    fn seals_below(&self, state: BlockState) -> bool {
        self.world.seals_below(state)
    }

    fn chunk_if_loaded(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.world.chunk_if_loaded(pos)
    }

    fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.world.is_loaded(pos)
    }

    fn block(&self, pos: BlockPos) -> BlockState {
        if ChunkPos::of_block(pos) == self.centre
            && let Some(chunk) = self.chunk
            && (self.world.min_y()..=self.world.max_y()).contains(&pos.y)
        {
            return chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize);
        }
        self.world.block(pos)
    }

    fn collision_boxes(&self, pos: BlockPos, state: BlockState) -> &'static [Aabb] {
        let data = state.data();
        let above = |height| self.feet > f64::from(pos.y) + height - 1e-5;
        if data.block == blocks::SCAFFOLDING.block() && (self.sneaking || !above(1.)) {
            if above(0.) && state.get(BOTTOM) == Some(true) && state.get(DISTANCE) != Some(0) {
                return &[Aabb {
                    min: [0.; 3],
                    max: [1., 0.125, 1.],
                }];
            }
            return &[];
        }
        if state == blocks::POWDER_SNOW {
            if self.fall > 2.5 {
                return &[Aabb {
                    min: [0.; 3],
                    max: [1., 0.9_f32 as f64, 1.],
                }];
            }
            if !self.sneaking && above(1.) && self.boots.name() == "minecraft:leather_boots" {
                return &[Aabb {
                    min: [0.; 3],
                    max: [1.; 3],
                }];
            }
        }
        data.collision.boxes()
    }

    fn border_bounds(&self) -> [[f64; 2]; 2] {
        self.world.border().bounds()
    }
    fn piston_world(&self) -> Option<&World> {
        self.world.piston_world()
    }

    fn shulker_lids(&self) -> &[(BlockPos, u8)] {
        self.world.shulker_lids()
    }

    fn solid_bodies(&self) -> &[crate::world::SolidBody] {
        &self.world.solid_bodies
    }
}

#[derive(Default)]
pub(super) struct Motion {
    pub(super) velocity: [f32; 3],
    /// Zero on foot, otherwise one plus completed ticks modulo the wear interval.
    wing: u8,
    packets: u8,
    /// One arms the timer. Count ticks even if the client stops sending positions.
    floating: u8,
    flags: u8,
}

const SWIMMING: u8 = 1;
const GLIDE_SENT: u8 = 2;
const SUBMERGED: u8 = 4;
const PISTON_PUSH: u8 = 8;
const POSITION_RECEIVED: u8 = 16;
const WET: u8 = 32;
const FLAMES: u8 = 64;
const SPLASHED: u8 = 128;

impl Motion {
    pub(super) fn splashed(&mut self) {
        self.flags |= SPLASHED;
    }

    pub(super) fn flames(&self) -> bool {
        self.flags & FLAMES != 0
    }

    pub(super) fn set_flames(&mut self, visible: bool) {
        self.flags = (self.flags & !FLAMES) | (u8::from(visible) * FLAMES);
    }

    pub(super) fn swimming(&self) -> bool {
        self.flags & SWIMMING != 0
    }

    #[cfg(test)]
    pub(super) fn start_swimming(&mut self) {
        self.flags |= SWIMMING;
    }

    /// Whether the last tick left the player in water, and with their eyes
    /// under it. Vanilla charges a move for where the tick left the player.
    pub(super) fn wet(&self) -> bool {
        self.flags & WET != 0
    }

    pub(super) fn submerged(&self) -> bool {
        self.flags & SUBMERGED != 0
    }

    /// Clears the per-client-tick position flag so the next position-bearing
    /// `move_player` packet is accepted.
    pub(super) fn end_client_tick(&mut self) {
        self.flags &= !POSITION_RECEIVED;
    }

    /// Resets motion state across respawn or dimension change without kept
    /// velocity, preserving `POSITION_RECEIVED` because vanilla keeps the
    /// per-client-tick position limit across both.
    pub(super) fn reset_for_respawn(&mut self) {
        let received = self.flags & POSITION_RECEIVED;
        *self = Self::default();
        self.flags = received;
    }

    pub(super) fn reset_position(&mut self) {
        self.velocity = [0.; 3];
        self.flags &= !PISTON_PUSH;
        self.packets = 0;
        self.floating = 0;
    }

    pub(super) fn mark_piston_push(&mut self) {
        self.flags |= PISTON_PUSH;
    }

    // The client predicts the launch from the block event.
    pub(super) fn piston_velocity(&mut self, axis: usize, speed: f64) {
        self.velocity[axis] = speed as f32;
    }

    pub(super) fn velocity(&self) -> [f64; 3] {
        self.velocity.map(f64::from)
    }

    /// The client works out for itself how a spring lifts it.
    pub(super) fn set_rise(&mut self, speed: f64) {
        self.velocity[1] = speed as f32;
    }
}

impl Player {
    pub(super) fn in_rain(&self, world: &World) -> bool {
        world.rains_at(block_at(self.position))
            || world.rains_at(block_at(self.actor().eye_position()))
    }

    fn water_drag(&self) -> f32 {
        const EFFICIENCY: &str = "minecraft:water_movement_efficiency";
        let efficiency = self
            .combat_attribute(EFFICIENCY, || {
                crate::enchantments::attribute_value(
                    self.inventory.slot(8),
                    crate::enchantments::FEET,
                    EFFICIENCY,
                    0.,
                )
            })
            .clamp(0., 1.) as f32;
        let water = if self.sprinting { 0.9 } else { 0.8 };
        let blend = if self.on_ground {
            efficiency
        } else {
            efficiency * 0.5
        };
        water + (0.546_000_06 - water) * blend
    }

    pub(super) fn has_flight_clearance(
        &self,
        world: &World,
        entities: &crate::entity::Entities,
    ) -> bool {
        let terrain = Nearby::new(world, self);
        let bounds = self.hitbox();
        let mut area = bounds;
        area.min[1] -= 1.;
        // A spectator already inside a solid keeps flying even with ground below.
        let mut clear = true;
        for shape in physics::block_collisions(&terrain, &area) {
            if intersects(&shape, &bounds) {
                return true;
            }
            clear = false;
        }
        // Touching an entity counts as overlap. Blocks and the full block
        // of clearance below the player still use the exact bounds.
        let contact = Aabb {
            min: bounds.min.map(|v| v - 1e-7),
            max: bounds.max.map(|v| v + 1e-7),
        };
        let mut overlapping = false;
        if entities.has_boats() {
            entities.visit_sections(&area, |slot| {
                if slot.pool() == crate::entity::BOATS
                    && let Some(shape) = entities.bounds(slot)
                {
                    overlapping |= intersects(&shape, &contact);
                    clear &= !intersects(&shape, &area);
                }
            });
        }
        clear
            || overlapping
            || world
                .solid_bodies
                .iter()
                .any(|body| intersects(&body.bounds, &contact))
    }

    fn fit_stance(&mut self, terrain: &Nearby<'_>) {
        let desired = if self.crouching() {
            Stance::Crouching
        } else {
            Stance::Standing
        };
        let fits = |stance: Stance| {
            !physics::is_stuck(
                terrain,
                &super::body(self.position, stance.height(), self.scale()),
            )
        };
        if self.game_mode == GameMode::Spectator || self.controls.vehicle != 0 || fits(desired) {
            self.stance = desired;
        } else if matches!(desired, Stance::Standing) && fits(Stance::Crouching) {
            self.stance = Stance::Crouching;
        } else if fits(Stance::Crawling) {
            self.stance = Stance::Crawling;
        }
    }

    pub(super) fn gliding(&self) -> bool {
        self.motion.wing != 0
    }

    pub(super) fn eye_height(&self) -> f32 {
        let height = match self.pose() {
            EntityPose::Sleeping => return 0.2,
            EntityPose::Swimming | EntityPose::FallFlying | EntityPose::SpinAttack => {
                Stance::Crawling.eye_height()
            }
            EntityPose::Crouching => Stance::Crouching.eye_height(),
            _ => Stance::Standing.eye_height(),
        };
        height * self.scale()
    }

    /// Inventory slot and break event. Try the usual chest slot first.
    fn gliders(&self) -> impl Iterator<Item = (usize, u8)> {
        use EquipmentSlot::*;
        [
            (6, Chest, 50),
            (5, Head, 49),
            (7, Legs, 51),
            (8, Feet, 52),
            (
                inventory::HOTBAR.start + self.inventory.selected(),
                Mainhand,
                47,
            ),
            (inventory::OFF_HAND, Offhand, 48),
        ]
        .into_iter()
        .filter_map(|(slot, expected, event)| {
            let wings = self.inventory.slot(slot);
            inventory::equipment::glides(wings, expected).then_some((slot, event))
        })
    }

    fn can_glide(&self) -> bool {
        !self.on_ground
            && !self.flying
            && !self.vitals.is_dead()
            && self.sleep.bed.is_none()
            && self.controls.vehicle == 0
            && self.effects.level("minecraft:levitation") == 0
            && self.gliders().next().is_some()
    }

    pub(super) fn turn(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw;
        self.pitch = pitch.clamp(-90., 90.);
    }

    pub(super) fn set_motion(&mut self, velocity: [f64; 3]) {
        self.motion.velocity = velocity.map(|v| v as f32);
        self.peer_impulse(false);
        self.send(&play::SetEntityMotion {
            entity_id: self.entity_id,
            velocity,
        });
    }

    /// Pushes the server's idea of the player without telling the client.
    pub(super) fn nudge(&mut self, impulse: [f64; 3]) {
        for (v, dv) in self.motion.velocity.iter_mut().zip(impulse) {
            *v += dv as f32;
        }
    }

    pub(super) fn add_motion(&mut self, impulse: [f64; 3]) {
        self.nudge(impulse);
        self.peer_impulse(false);
        self.send(&play::AddEntityMotion {
            entity_id: self.entity_id,
            impulse,
        });
    }

    pub(super) fn floating_too_long(&mut self, allow: bool) -> bool {
        if self.motion.floating == 0 {
            return false;
        }
        if allow
            || self.may_fly()
            || self.gliding()
            || self.vitals.is_dead()
            || self.sleep.bed.is_some()
            || self.controls.vehicle != 0
            || self.awaiting_teleport.is_some()
            || self.in_spin_pose()
            || self.effects.level("minecraft:levitation") > 0
        {
            self.motion.floating = 0;
            return false;
        }
        self.motion.floating += 1;
        self.motion.floating > 81
    }

    fn too_fast(&self, world: &World, position: [f64; 3]) -> bool {
        let movement = std::array::from_fn(|i| position[i] - self.last_tick_position[i]);
        let limit = if self.gliding() { 300. } else { 100. };
        let packets = if self.motion.packets > 5 {
            1
        } else {
            self.motion.packets
        };
        length_squared(movement) - length_squared(self.motion.velocity())
            > limit * f64::from(packets)
            && world
                .game_rules()
                .get_bool("minecraft:player_movement_check", true)
            && (!self.gliding()
                || world
                    .game_rules()
                    .get_bool("minecraft:elytra_movement_check", true))
    }

    fn blocked(&self, world: &World, delta: [f64; 3]) -> bool {
        // Bound work even with speed checks off. Never skip an intervening wall.
        if delta.iter().any(|d| d.abs() > 128.) {
            return true;
        }
        // A packet can end inside a one-way platform. Use the lower feet and
        // exclude the temporary powder snow landing surface from validation.
        // The tick sweep still needs that surface to predict the landing.
        let terrain = &Nearby {
            feet: self.position[1] + delta[1].min(0.),
            fall: 0.,
            ..Nearby::new(world, self)
        };
        let bounds = self.hitbox();
        let next = Aabb {
            min: std::array::from_fn(|i| bounds.min[i] + delta[i] + 1e-5),
            max: std::array::from_fn(|i| bounds.max[i] + delta[i] - 1e-5),
        };
        let border = world.border().bounds();
        if physics::inside_border(border, &bounds, 1e-5)
            && !physics::inside_border(border, &next, 0.)
        {
            return true;
        }
        if physics::block_collisions(terrain, &next).any(|shape| !intersects(&shape, &bounds)) {
            return true;
        }
        if self.game_mode == GameMode::Creative {
            return false;
        }
        let mut travel = delta;
        if physics::touches_block(terrain, bounds, blocks::COBWEB) {
            travel = self.effects.web_motion(delta);
        }
        let mut actual = physics::sweep(terrain, &bounds, travel);
        if (actual.collided[0] || actual.collided[2]) && (self.on_ground || actual.landed(delta[1]))
        {
            let step = physics::sweep(terrain, &bounds, [travel[0], 0.6, travel[2]]);
            if horizontal(step.delta) > horizontal(actual.delta) {
                actual = step;
            }
        }
        let mut miss: [f64; 3] = std::array::from_fn(|i| delta[i] - actual.delta[i]);
        if miss[1].abs() < 0.5 {
            miss[1] = 0.;
        }
        length_squared(miss) > 0.0625 && !physics::is_stuck(terrain, &bounds)
    }

    pub(super) fn move_contacts(
        &mut self,
        world: &World,
        delta: [f64; 3],
        allow_flight: bool,
    ) -> (bool, bool) {
        let dy = delta[1];
        let terrain = Nearby::new(world, self);
        if dy >= -0.03125
            && !self.may_fly()
            && !self.gliding()
            && !allow_flight
            && terrain.unsupported(self.hitbox())
        {
            self.motion.floating = self.motion.floating.max(1);
        } else {
            self.motion.floating = 0;
        }
        let feet = block_at(self.position);
        let wet = touches_water(&terrain, self.hitbox());
        let cushioned = (dy < 0. || self.vitals.fall_distance > 0.)
            && (terrain.climbing(feet)
                || terrain.block(feet) == blocks::POWDER_SNOW
                || physics::touches_block(&terrain, self.hitbox(), blocks::COBWEB)
                || (!self.on_ground && terrain.sliding(self.position)));
        let climbing = dy > 0. && terrain.climbing(feet);
        self.travel(delta, climbing);
        (wet, cushioned)
    }

    pub(super) fn bounce(&mut self, rule: crate::block::LandingRule) {
        // A landing packet may arrive before the sweep predicts contact.
        // Never reverse a rebound the sweep has already applied.
        if !self.sneaking && self.motion.velocity[1] < 0. {
            self.motion.velocity[1] =
                rule.rebound(f64::from(self.motion.velocity[1]), 0., 0.08) as f32;
        }
    }

    pub(super) fn boost_glider(&mut self) -> [f64; 3] {
        if self.gliding() {
            let (yaw, pitch) = (
                f64::from(self.yaw.to_radians()),
                f64::from(self.pitch.to_radians()),
            );
            let flat = block::table_cos(pitch);
            let look = [
                -flat * block::table_sin(yaw),
                -block::table_sin(pitch),
                flat * block::table_cos(yaw),
            ];
            for (speed, aim) in self.motion.velocity.iter_mut().zip(look) {
                *speed = *speed * 0.5 + aim * 0.85;
            }
        }
        self.motion.velocity()
    }
}

fn horizontal([x, _, z]: [f64; 3]) -> f64 {
    (x * x + z * z).sqrt()
}

/// Whether every chunk overlapping `bounds` is currently loaded.
fn chunks_loaded(world: &World, terrain: &Nearby<'_>, bounds: &Aabb) -> bool {
    ((bounds.min[0].floor() as i32 >> 4)..=(bounds.max[0].floor() as i32 >> 4)).all(|cx| {
        ((bounds.min[2].floor() as i32 >> 4)..=(bounds.max[2].floor() as i32 >> 4)).all(|cz| {
            let pos = ChunkPos { x: cx, z: cz };
            if pos == terrain.centre {
                terrain.chunk.is_some()
            } else {
                world.loaded(pos).is_some()
            }
        })
    })
}

/// Whether `bounds` intersects a block that replaces free-fall gravity.
fn in_slow_block(terrain: &dyn Terrain, bounds: Aabb) -> bool {
    let min = bounds.min.map(|a| (a + 1e-6).floor() as i32);
    let max = bounds.max.map(|a| (a - 1e-6).floor() as i32);
    (min[1]..=max[1]).any(|y| {
        (min[2]..=max[2]).any(|z| {
            (min[0]..=max[0]).any(|x| {
                matches!(
                    terrain.block(BlockPos::new(x, y, z)),
                    blocks::COBWEB | blocks::POWDER_SNOW
                )
            })
        })
    })
}

/// Resolve lift and steering in the plane of the player's gaze. Descent feeds
/// horizontal speed, and pulling up trades some of that speed for height.
fn glide_velocity([x, mut y, z]: [f64; 3], yaw: f32, pitch: f32, gravity: f64) -> [f64; 3] {
    let pitch = f64::from(pitch.to_radians());
    let yaw = f64::from(yaw.to_radians());
    let lift = pitch.cos().powi(2);
    let speed = horizontal([x, y, z]);
    y -= gravity * (1. - 0.75 * lift);
    let dive = (-y).max(0.) * lift * 0.1;
    let climb = speed * f64::from((-block::table_sin(pitch)).max(0.)) * 0.04;
    let forward = speed * 0.1 + (dive - climb) * 0.9;
    let drag = f64::from(0.99_f32);
    [
        (x * 0.9 - f64::from(block::table_sin(yaw)) * forward) * drag,
        (y + dive + 3.2 * climb) * f64::from(0.98_f32),
        (z * 0.9 + f64::from(block::table_cos(yaw)) * forward) * drag,
    ]
}

impl Game {
    /// Records a position-bearing `move_player` packet for the current client
    /// tick, disconnecting the player if one was already received before
    /// `client_tick_end`. Returns `false` if the player was disconnected.
    pub(super) fn record_position_packet(&mut self, index: usize) -> bool {
        let player = &mut self.players[index];
        // Vanilla allows at most one position-bearing move_player packet per
        // client tick, cleared only by client_tick_end.
        if player.motion.flags & POSITION_RECEIVED != 0 {
            let conn = player.conn;
            self.leave(conn, Some(kick(INVALID_MOVEMENT)));
            return false;
        }
        player.motion.flags |= POSITION_RECEIVED;
        true
    }

    pub(super) fn move_player(&mut self, index: usize, movement: MovePlayer) {
        let player = &mut self.players[index];
        if player.camera.is_some()
            || player.awaiting_teleport.is_some()
            || player.sleep.bed.is_some()
        {
            return;
        }
        if movement
            .rotation
            .is_some_and(|r| !r.iter().all(|v| v.is_finite()))
            || movement
                .position
                .is_some_and(|p| p.iter().any(|v| !v.is_finite()))
        {
            let conn = player.conn;
            self.leave(conn, Some(kick(INVALID_MOVEMENT)));
            return;
        }
        if player.vitals.is_dead() && !player.rejoined_dead() {
            return;
        }
        if player.controls.vehicle != 0 {
            if let Some([yaw, pitch]) = movement.rotation {
                player.turn(yaw, pitch);
            }
            return;
        }
        let (from, was_on_ground) = (player.position, player.on_ground);
        player.motion.packets = player.motion.packets.saturating_add(1);
        let mut position = movement.position.map_or(from, bounded_position);
        // Pistons move after the tick position is saved. The first report
        // can still be that exact position, now inside the moving block.
        // Keep the push and validate every other destination as usual.
        if movement.position.is_some() && player.motion.flags & PISTON_PUSH != 0 {
            player.motion.flags &= !PISTON_PUSH;
            if position == player.last_tick_position {
                position = from;
            }
        }
        if position != from {
            if player.too_fast(&self.world, position) {
                player.send_teleport(from, [player.yaw, player.pitch], 0);
                return;
            }
            let delta = std::array::from_fn(|i| position[i] - from[i]);
            if player.game_mode != GameMode::Spectator && player.blocked(&self.world, delta) {
                player.send_teleport(
                    from,
                    movement.rotation.unwrap_or([player.yaw, player.pitch]),
                    0,
                );
                return;
            }
            player.position = position;
            player.last_active = Instant::now();
        }
        if let Some([yaw, pitch]) = movement.rotation {
            player.turn(yaw, pitch);
        }
        if player.rejoined_dead() {
            return;
        }
        player.on_ground = movement.on_ground;
        player.moved |= position != from;
        if player.game_mode != GameMode::Spectator {
            let dy = position[1] - from[1];
            if was_on_ground && !player.on_ground && dy > 0. {
                // A lower rise is a jump stopped by a ceiling or honey.
                let boost = f64::from(player.effects.level("minecraft:jump_boost"));
                let jump = dy.min(0.42 + 0.1 * boost);
                player.motion.velocity[1] = player.motion.velocity[1].max(jump as f32);
                if player.sprinting {
                    let [x, z] = player.forward();
                    player.nudge([0.2 * x, 0., 0.2 * z]);
                }
                player.peer_impulse(true);
            }
            self.moved(index, from, was_on_ground);
        }
        self.update_view_centre(index);
    }

    pub(super) fn start_gliding(&mut self, index: usize) {
        let p = &mut self.players[index];
        if p.motion.flags & GLIDE_SENT != 0 {
            return;
        }
        p.motion.flags |= GLIDE_SENT;
        if !p.gliding()
            && p.awaiting_teleport.is_none()
            && p.can_glide()
            && !touches_fluid(&Nearby::new(&self.world, p), p.hitbox(), false)
        {
            p.motion.wing = 1;
            p.motion.flags &= !SWIMMING;
            p.motion.floating = 0;
        }
        // A rejected request also clears the local client's predicted flag.
        self.sync_player_use(index);
    }

    pub(super) fn fit_stance(&mut self, index: usize) {
        let p = &mut self.players[index];
        p.fit_stance(&Nearby::new(&self.world, p));
    }

    pub(super) fn tick_movement(&mut self, index: usize) {
        // With no observer there is no stream to retain the pre-drag speed.
        if self.players[index].stream.is_none() {
            self.sync_hit_motion(index);
        }
        let p = &mut self.players[index];
        // Prediction can land a tick before the client reports touching down.
        if p.motion.packets != 0
            && let Some(stream) = &mut p.stream
        {
            stream.reported_ground = Some(p.on_ground);
        }
        p.motion.packets = 0;
        let before = (p.pose(), p.shared_flags());
        let terrain = Nearby::new(&self.world, p);
        let mut impact = 0.;
        let mut wear = false;
        let mut glide = false;
        if p.gliding() {
            // A climbable block accepts the request, then takes over travel on
            // this tick, unless it is tagged as one a glider passes through.
            let feet = block_at(p.position);
            if !p.can_glide()
                || (terrain.climbing(feet)
                    && !tags::block::CAN_GLIDE_THROUGH.contains(terrain.block(feet).block().0))
            {
                p.motion.wing = 0;
                // Speed left from a shallow glide keeps the server's player off
                // the ground, so vanilla ignores a jump straight after landing.
                p.motion.velocity = [0., p.motion.velocity[1], 0.];
            }
        }
        // A floating hull keeps its passengers dry even when their feet are below the surface.
        let afloat = p.controls.vehicle != 0
            && self.entities.by_id(p.controls.vehicle).is_some_and(|slot| {
                slot.pool() == crate::entity::BOATS && self.entities.boat(slot).submerged == 0
            });
        let wet = !afloat && touches_water(&terrain, p.hitbox());
        let entry_speed = if p.controls.vehicle == 0 {
            p.motion.velocity
        } else {
            [0.; 3]
        };
        let mut drift = None;
        if p.gliding() {
            glide = p.motion.wing.is_multiple_of(10);
            wear = p.motion.wing == 20 && !p.may_fly();
            p.motion.wing = 1 + p.motion.wing % 20;
            let speed = p.motion.velocity();
            if speed[1] > -0.5 {
                p.vitals.fall_distance = 1.;
            }
            let gravity = if speed[1] <= 0. && p.effects.level("minecraft:slow_falling") > 0 {
                0.01
            } else {
                0.08
            };
            let next = glide_velocity(speed, p.yaw, p.pitch, gravity);
            let travel = physics::sweep(&terrain, &p.hitbox(), next);
            p.motion.velocity = std::array::from_fn(|i| {
                if travel.collided[i] {
                    0.
                } else {
                    next[i] as f32
                }
            });
            if travel.collided[0] || travel.collided[2] {
                impact = ((horizontal(speed) - horizontal(p.motion.velocity())) * 10. - 3.) as f32;
            }
        } else {
            let bounds = p.hitbox();
            // Currents add to the stride independently of reported moves.
            // Only the client changes the player's position.
            if wet
                && !p.flying
                && p.controls.vehicle == 0
                && let water = Immersion::of(&terrain, bounds)
                && water.flowing()
            {
                let mut push = entry_speed.map(f64::from);
                water.carry(&mut push);
                let travel = physics::sweep(&terrain, &bounds, push);
                p.motion.velocity = std::array::from_fn(|axis| {
                    if travel.collided[axis] {
                        0.
                    } else {
                        push[axis] as f32
                    }
                });
                drift = Some(travel.delta);
            }
            // A launch must not grant a permanent horizontal speed allowance.
            let [vx, _, vz] = p.motion.velocity;
            if vx != 0. || vz != 0. {
                let [x, y, z] = p.position;
                let drag = if p.effects.level("minecraft:dolphins_grace") > 0
                    && physics::in_water(&terrain, p.position)
                {
                    0.96
                } else if drift.is_some() {
                    p.water_drag()
                } else if p.on_ground {
                    0.91 * terrain
                        .block(block_at([x, y - 0.01, z]))
                        .block()
                        .data()
                        .friction
                } else {
                    0.91
                };
                // A small component survives while the combined speed is high enough.
                let factor = if vx * vx + vz * vz < 0.003 * 0.003 {
                    0.
                } else {
                    drag
                };
                p.motion.velocity[0] *= factor;
                p.motion.velocity[2] *= factor;
            }
            let vy = &mut p.motion.velocity[1];
            let climbing = terrain.climbing(block_at(p.position));
            if p.flying && p.game_mode != GameMode::Spectator && p.controls.vehicle == 0 {
                // What is left when flight ends holds off the landing, as above.
                *vy = if vy.abs() < 0.003 { 0. } else { *vy * 0.6 };
                p.on_ground = false;
            } else if p.controls.vehicle != 0
                || p.game_mode == GameMode::Spectator
                || !chunks_loaded(&self.world, &terrain, &bounds)
            {
                *vy = 0.;
                p.on_ground = false;
            } else if *vy < -0.08 && terrain.sliding(p.position) {
                p.vitals.fall_distance = 0.;
                p.on_ground = false;
                *vy = (-0.05 - 0.08) * 0.98;
            } else if drift.is_some() {
                *vy = *vy * 0.8 - if p.sprinting { 0. } else { 0.005 };
            } else if climbing
                || wet
                || touches_fluid(&terrain, bounds, false)
                || in_slow_block(&terrain, bounds)
                || p.effects.level("minecraft:levitation") > 0
            {
                // Fluids, cobwebs, powder snow, climbables and levitation do not
                // follow plain gravity; keep the client's ground flag here so a
                // downward gravity sweep cannot manufacture false ground ticks.
                if climbing {
                    p.vitals.fall_distance = 0.;
                }
                *vy = if p.on_ground && *vy <= 0. {
                    -0.0784
                } else {
                    0.
                };
            } else {
                let gravity = if *vy <= 0. && p.effects.level("minecraft:slow_falling") > 0 {
                    0.01
                } else {
                    0.08
                };
                if *vy < 0. {
                    let down = f64::from(*vy);
                    let travel = physics::sweep(&terrain, &bounds, [0., down, 0.]);
                    let landed = travel.landed(down);
                    if landed {
                        let [x, y, z] = p.position;
                        let floor = block_at([x, y + travel.delta[1] - 0.2, z]);
                        *vy = if p.sneaking {
                            0.
                        } else {
                            self.world
                                .block_rules
                                .landing(terrain.block(floor))
                                .rebound(down, travel.delta[1], gravity)
                                as f32
                        };
                    }
                    p.on_ground = landed;
                } else if *vy > 0. {
                    let up = f64::from(*vy);
                    if physics::sweep(&terrain, &bounds, [0., up, 0.]).collided[1] {
                        *vy = 0.;
                    }
                    p.on_ground = false;
                }
                *vy = (*vy - gravity as f32) * 0.98;
            }
        }
        let submerged = physics::eyes_in_water(&terrain, p.actor().eye_position());
        let splash = wet
            && !p.motion.wet()
            && p.motion.flags & SPLASHED == 0
            && p.age > 1
            && p.game_mode != GameMode::Spectator;
        let swimming = p.sprinting
            && !p.gliding()
            && !p.flying
            && p.controls.vehicle == 0
            && wet
            && (p.motion.swimming() || submerged && physics::in_water(&terrain, p.position));
        p.motion.flags =
            (p.motion.flags & (POSITION_RECEIVED | FLAMES)) | if swimming { SWIMMING } else { 0 };
        if submerged {
            p.motion.flags |= SUBMERGED;
        }
        if wet {
            p.motion.flags |= WET;
        }
        // The eye check uses the previous tick's pose before a low roof forces a crawl.
        p.fit_stance(&terrain);
        if glide {
            self.world.game_event(
                &self.rules,
                glowberry_data::game_event::ELYTRA_GLIDE,
                p.position,
                false,
                None,
            );
        }
        if before != (p.pose(), p.shared_flags()) {
            self.sync_player_use(index);
        }
        if splash {
            self.player_splash(index, entry_speed.map(f64::from));
        }
        if let Some(delta) = drift {
            let p = &self.players[index];
            self.player_tread(index, p.position, p.on_ground, true, Some(delta));
        }
        if wear {
            // Reservoir sampling picks one usable glider without allocating.
            let mut chosen = None;
            for (i, glider) in self.players[index].gliders().enumerate() {
                if i == 0 || self.rng.below(i as u32 + 1) == 0 {
                    chosen = Some(glider);
                }
            }
            if let Some((slot, event)) = chosen {
                self.wear_equipment(index, slot, 1, event);
            }
        }
        if impact > 0. {
            self.hurt(index, DamageKind::FlyIntoWall, impact);
        }
    }
}

#[cfg(test)]
mod tests;
