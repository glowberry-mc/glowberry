//! Client positions drive travel. Predict enough motion to check a packet,
//! account for falls and measure the speed lost against a wall.
use glowberry_data::{
    Aabb, BlockState, block as blocks,
    property::{FACING, OPEN},
    tags,
};
use glowberry_protocol::packets::{
    block::BlockPos,
    play::{EntityPose, GameMode, MovePlayer},
};

use super::{
    Game, Player,
    survival::{Stance, tool_damage},
};
use crate::{
    block, enchantments,
    entity::{
        intersects,
        mob::block_at,
        physics::{self, Terrain},
        projectile::length_squared,
    },
    vitals::DamageKind,
    world::{
        World,
        chunk::{Chunk, ChunkPos},
    },
};

/// Most moves, including the support and clearance checks, stay in one chunk.
struct Nearby<'a> {
    world: &'a World,
    centre: ChunkPos,
    chunk: Option<&'a Chunk>,
}

impl<'a> Nearby<'a> {
    fn new(world: &'a World, position: [f64; 3]) -> Self {
        let centre = ChunkPos::containing(position[0], position[2]);
        Self {
            world,
            centre,
            chunk: world.loaded(centre),
        }
    }

    fn unsupported(&self, bounds: Aabb) -> bool {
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
    fn block(&self, pos: BlockPos) -> BlockState {
        if ChunkPos::of_block(pos) == self.centre
            && let Some(chunk) = self.chunk
            && (self.world.min_y()..=self.world.max_y()).contains(&pos.y)
        {
            return chunk.block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize);
        }
        self.world.block(pos)
    }

    fn shulker_lids(&self) -> &[(BlockPos, u8)] {
        self.world.shulker_lids()
    }
}

#[derive(Default)]
pub(super) struct Motion {
    velocity: [f32; 3],
    /// Zero on foot, otherwise one plus completed ticks modulo the wear interval.
    wing: u8,
    packets: u8,
    /// One arms the timer. Count ticks even if the client stops sending positions.
    floating: u8,
    pub(super) swimming: bool,
}

impl Motion {
    pub(super) fn reset_position(&mut self) {
        self.velocity = [0.; 3];
        self.packets = 0;
        self.floating = 0;
    }

    fn velocity(&self) -> [f64; 3] {
        self.velocity.map(f64::from)
    }
}

impl Player {
    fn fit_stance(&mut self, terrain: &Nearby<'_>) {
        let desired = if self.crouching() {
            Stance::Crouching
        } else {
            Stance::Standing
        };
        let fits = |stance: Stance| {
            !physics::is_stuck(
                terrain,
                &block::bounding_box(self.position, stance.height()),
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
        match self.pose() {
            EntityPose::Sleeping => 0.2,
            EntityPose::Swimming | EntityPose::FallFlying | EntityPose::SpinAttack => {
                Stance::Crawling.eye_height()
            }
            EntityPose::Crouching => Stance::Crouching.eye_height(),
            _ => Stance::Standing.eye_height(),
        }
    }

    fn can_glide(&self, terrain: &Nearby<'_>) -> bool {
        if self.on_ground
            || self.flying
            || self.vitals.is_dead()
            || self.sleep.bed.is_some()
            || self.controls.vehicle != 0
            || self.effects.level("minecraft:levitation") > 0
        {
            return false;
        }
        let wings = self.inventory.slot(6);
        let glider = match enchantments::component(wings, "minecraft:glider") {
            Some(patch) => patch.is_some(),
            None => wings.item().name() == "minecraft:elytra",
        };
        glider
            && tool_damage(wings).is_none_or(|(wear, max)| wear.saturating_add(1) < max)
            && !terrain.climbing(block_at(self.position))
            && !crate::entity::projectile::touches_water(terrain, self.hitbox())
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

    fn blocked(&self, terrain: &Nearby<'_>, delta: [f64; 3]) -> bool {
        let bounds = self.hitbox();
        let next = Aabb {
            min: std::array::from_fn(|i| bounds.min[i] + delta[i] + 1e-5),
            max: std::array::from_fn(|i| bounds.max[i] + delta[i] - 1e-5),
        };
        if physics::block_collisions(terrain, &next).any(|shape| !intersects(&shape, &bounds)) {
            return true;
        }
        // A disabled speed rule must never turn a packet into an unbounded scan.
        if self.game_mode == GameMode::Creative || delta.iter().any(|d| d.abs() > 128.) {
            return false;
        }
        let mut travel = delta;
        if terrain.block(block_at(self.position)) == blocks::COBWEB {
            travel = [delta[0] * 0.25, delta[1] * 0.05, delta[2] * 0.25];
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
        dy: f64,
        allow_flight: bool,
    ) -> (bool, bool) {
        let terrain = Nearby::new(world, self.position);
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
        let [x, y, z] = self.position;
        let wet = physics::in_water(&terrain, [x, y + 0.1, z]);
        let cushioned = (dy < 0. || self.vitals.fall_distance > 0.)
            && (terrain.climbing(feet)
                || matches!(terrain.block(feet), blocks::COBWEB | blocks::POWDER_SNOW)
                || (!self.on_ground && terrain.sliding(self.position)));
        (wet, cushioned)
    }

    pub(super) fn bounce(&mut self) {
        if !self.sneaking && self.motion.velocity[1] < 0. {
            self.motion.velocity[1] *= -1.;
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
    pub(super) fn move_player(&mut self, index: usize, movement: MovePlayer) {
        let player = &mut self.players[index];
        if player.awaiting_teleport.is_some() || player.sleep.bed.is_some() {
            return;
        }
        if movement
            .rotation
            .is_some_and(|r| !r.iter().all(|v| v.is_finite()))
            || movement
                .position
                .is_some_and(|p| p.iter().any(|v| !v.is_finite() || v.abs() > 3.0e7))
        {
            let conn = player.conn;
            self.leave(conn, Some("Invalid move player packet received"));
            return;
        }
        if player.controls.vehicle != 0 {
            if let Some([yaw, pitch]) = movement.rotation {
                player.yaw = yaw;
                player.pitch = pitch.clamp(-90., 90.);
                player.moved = true;
            }
            return;
        }
        let (from, was_on_ground) = (player.position, player.on_ground);
        player.motion.packets = player.motion.packets.saturating_add(1);
        let position = movement.position.unwrap_or(from);
        if position != from {
            if player.too_fast(&self.world, position) {
                player.send_teleport(from, [player.yaw, player.pitch], 0);
                return;
            }
            let delta = std::array::from_fn(|i| position[i] - from[i]);
            if player.game_mode != GameMode::Spectator
                && player.blocked(&Nearby::new(&self.world, from), delta)
            {
                player.send_teleport(
                    from,
                    movement.rotation.unwrap_or([player.yaw, player.pitch]),
                    0,
                );
                return;
            }
            player.position = position;
        }
        if let Some([yaw, pitch]) = movement.rotation {
            player.yaw = yaw;
            player.pitch = pitch.clamp(-90., 90.);
        }
        player.on_ground = movement.on_ground;
        player.moved = true;
        if !player.vitals.is_dead() && player.game_mode != GameMode::Spectator {
            let dy = position[1] - from[1];
            if was_on_ground && !player.on_ground && dy > 0. {
                player.motion.velocity[1] = dy.min(0.42) as f32;
            }
            self.moved(index, from, was_on_ground);
        }
        self.update_view_centre(index);
    }

    pub(super) fn start_gliding(&mut self, index: usize) {
        let p = &mut self.players[index];
        if !p.gliding()
            && p.awaiting_teleport.is_none()
            && p.can_glide(&Nearby::new(&self.world, p.position))
        {
            p.motion.wing = 1;
            p.motion.swimming = false;
            p.motion.floating = 0;
        }
        // A rejected request also clears the local client's predicted flag.
        self.sync_player_use(index);
    }

    pub(super) fn fit_stance(&mut self, index: usize) {
        let p = &mut self.players[index];
        p.fit_stance(&Nearby::new(&self.world, p.position));
    }

    pub(super) fn tick_movement(&mut self, index: usize) {
        let p = &mut self.players[index];
        p.motion.packets = 0;
        let before = (p.pose(), p.shared_flags());
        let terrain = Nearby::new(&self.world, p.position);
        let mut impact = 0.;
        let mut wear = false;
        if p.gliding() && !p.can_glide(&terrain) {
            p.motion.wing = 0;
            p.motion.velocity = [0.; 3];
        }
        if p.gliding() {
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
            let vy = &mut p.motion.velocity[1];
            if p.flying || p.controls.vehicle != 0 {
                *vy = 0.;
            } else if p.on_ground && *vy <= 0. {
                *vy = -0.0784;
            } else if *vy < -0.08 && terrain.sliding(p.position) {
                p.vitals.fall_distance = 0.;
                *vy = (-0.05 - 0.08) * 0.98;
            } else {
                if terrain.climbing(block_at(p.position)) {
                    *vy = vy.max(if p.sneaking { 0. } else { -0.15 });
                    p.vitals.fall_distance = 0.;
                }
                if *vy < 0. {
                    let down = f64::from(*vy);
                    let travel = physics::sweep(&terrain, &bounds, [0., down, 0.]);
                    if travel.landed(down) {
                        let [x, y, z] = p.position;
                        let floor = block_at([x, y + travel.delta[1] - 0.2, z]);
                        *vy = if !p.sneaking && terrain.block(floor) == blocks::SLIME_BLOCK {
                            // Apply gravity and drag up to the instant of contact
                            // before reversing the speed. The reported position
                            // can still be above the block at this point.
                            let fraction = (travel.delta[1] / down) as f32;
                            (0.08 * fraction - *vy) * (1. - 0.02 * fraction)
                        } else {
                            0.
                        };
                    }
                }
                *vy = (*vy - 0.08) * 0.98;
            }
        }
        p.motion.swimming = p.sprinting
            && !p.gliding()
            && !p.flying
            && p.controls.vehicle == 0
            && physics::in_water(&terrain, p.position)
            && (p.motion.swimming || physics::in_water(&terrain, p.actor().eye_position()));
        // The eye check uses the previous tick's pose before a low roof forces a crawl.
        p.fit_stance(&terrain);
        if before != (p.pose(), p.shared_flags()) {
            self.sync_player_use(index);
        }
        if wear {
            self.wear_equipment(index, 6, 1, 50);
        }
        if impact > 0. {
            self.hurt(index, DamageKind::FlyIntoWall, impact);
        }
    }
}

#[cfg(test)]
mod tests;
