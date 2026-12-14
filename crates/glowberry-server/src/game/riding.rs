//! Player controls, positioning and the two ways mounts move. A controlling
//! client reports vehicle movement. Clients without vehicle physics can also
//! drive from their look direction and input on the game thread.
use super::{BlockPos, Game, GameMode, Hand, Player, encode, play, respawn};
use crate::entity::{
    Slot,
    mob::{Mob, Pursuit, Target, block_at, vanilla::storm},
    physics,
    riding::{Drive, put_on_saddle, seat},
    saved::MobTree,
};
use glowberry_protocol::{
    item::{Component, ComponentType, ItemStack},
    packets::block::PlayerInput,
};
use smallvec::SmallVec;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Controls {
    pub input: PlayerInput,
    jump: Option<u8>,
    reported: bool,
}

fn stick(mob: &Mob) -> Option<(&'static str, u16)> {
    match mob.type_id.name() {
        "minecraft:pig" => Some(("minecraft:carrot_on_a_stick", 7)),
        "minecraft:strider" => Some(("minecraft:warped_fungus_on_a_stick", 1)),
        _ => None,
    }
}

fn controls(player: &Player, mob: &Mob) -> bool {
    if mob.health <= 0. || mob.vehicle != 0 || mob.equipment("saddle").is_empty() {
        return false;
    }
    mob.type_id.name() == storm::HORSE
        || stick(mob).is_some_and(|(item, _)| {
            [player.inventory.main_hand(), player.inventory.off_hand()]
                .iter()
                .any(|s| s.item().name() == item)
        })
}

// Pig and strider reserve their final four state bytes for the elapsed and
// total boost ticks. The first byte remains available for temperature.
pub(super) fn boost_duration(mob: &Mob) -> Option<u16> {
    stick(mob)?;
    Some(u16::from_ne_bytes([mob.state[3], mob.state[4]]))
}

fn steering_speed(mob: &mut Mob) -> f32 {
    let scale = if mob.ty.hooks.lava_walker {
        if mob.state[0] == 0 { 0.55 } else { 0.35 }
    } else {
        0.225
    };
    let base = mob.speed() as f32 * scale;
    let Some(total @ 1..) = boost_duration(mob) else {
        return base;
    };
    let elapsed = u16::from_ne_bytes([mob.state[1], mob.state[2]]) + 1;
    if elapsed > total + 1 {
        mob.state[1..].fill(0);
        mob.sync.dirty = true;
        return base;
    }
    mob.state[1..3].copy_from_slice(&elapsed.to_ne_bytes());
    // The measured curve is rounded to the nearest of 65536 angular
    // steps and includes one tick just beyond the half turn.
    let step = (f64::from(elapsed) * 32768. / f64::from(total)).round();
    base * (1. + 1.15 * (step * std::f64::consts::PI / 32768.).sin() as f32)
}

fn jump_velocity(mob: &Mob, power: f64) -> f64 {
    power * mob.attribute("minecraft:jump_strength", 0.7)
}

impl Game {
    pub(super) fn install_tree(&mut self, mut tree: MobTree, id: i32) -> Slot {
        self.prepare_loaded_bastion_mob(&mut tree.mob);
        tree.mob.id = id;
        let root = self.entities.add_mob(tree.mob, self.world.mob_registry());
        for mut child in tree.passengers {
            child.mob.pos = seat(self.entities.mob(root), Some(&child.mob));
            let next = self.next_entity_id;
            self.next_entity_id += 1;
            let rider = self.install_tree(child, next);
            self.entities.mount_mob(root, rider);
        }
        root
    }

    pub(super) fn riding_interaction(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let player = &self.players[index];
        let mob = self.entities.mob(slot);
        let name = mob.type_id.name();
        let horse = name == storm::HORSE;
        if !horse && stick(mob).is_none()
            || mob.age < 0
            || horse
                && !mob
                    .extra
                    .as_ref()
                    .is_some_and(|n| n.bool("Tame") == Some(true))
        {
            return false;
        }
        let tool = match hand {
            Hand::Main => player.inventory.main_hand(),
            Hand::Off => player.inventory.off_hand(),
        };
        let (id, pos, silent) = (mob.id, mob.pos, mob.flags.silent());
        let occupied = self.entities.links.riders(id).next().is_some();
        let mob = self.entities.mob_mut(slot);
        let saddle = mob.equipment("saddle");
        let creative = player.game_mode == GameMode::Creative;
        let (stack, sound) = if let Some(saddle) = put_on_saddle(mob, tool) {
            if !creative {
                self.players[index].inventory.consume(hand == Hand::Off, 1);
            }
            (
                saddle,
                match name {
                    "minecraft:pig" => "minecraft:entity.pig.saddle",
                    "minecraft:strider" => "minecraft:entity.strider.saddle",
                    _ => "minecraft:entity.horse.saddle",
                },
            )
        } else if !occupied && !saddle.is_empty() && tool.item().name() == "minecraft:shears" {
            let data = Arc::make_mut(mob.extra.as_mut().unwrap());
            for field in ["equipment", "drop_chances"] {
                if let Some(slots) = data.compound_mut(field) {
                    slots.remove("saddle");
                }
            }
            self.damage_held_item(index, hand == Hand::Off, 1);
            self.mob_drop(pos, saddle);
            (ItemStack::EMPTY, "minecraft:item.saddle.unequip")
        } else {
            if occupied
                || player.sneaking
                || player.sleep.bed.is_some()
                || (!horse && saddle.is_empty())
                || mob.ty.is_food(tool.item())
                || self.entities.links.vehicle(player.entity_id).is_some()
            {
                return false;
            }
            self.entities.links.board(id, player.entity_id);
            self.players[index].controls.reported = false;
            self.send_seats(id);
            self.position_players();
            let player = &mut self.players[index];
            player.last_tick_position = player.position;
            player.known_movement = [0.; 3];
            player.vitals.fall_distance = 0.;
            return true;
        };
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(7, stack)],
            }),
        );
        if !silent {
            self.entity_sound(sound, pos, 1., 1.);
        }
        true
    }

    fn vehicle(&self, index: usize) -> Option<Slot> {
        self.entities
            .by_id(self.entities.links.vehicle(self.players[index].entity_id)?)
    }

    pub(super) fn boost(&mut self, index: usize, hand: Hand, slot: usize) {
        let Some(vehicle) = self.vehicle(index) else {
            return;
        };
        let player = &self.players[index];
        let mob = self.entities.mob_mut(vehicle);
        let Some((item, cost)) = stick(mob) else {
            return;
        };
        let held = player.inventory.slot(slot);
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !controls(player, mob)
            || held.item().name() != item
            || boost_duration(mob) != Some(0)
        {
            return;
        }
        let total = 140 + self.rng.below(841) as u16;
        mob.state[3..].copy_from_slice(&total.to_ne_bytes());
        mob.sync.dirty = true;
        let patch = held.patch().cloned();
        self.damage_held_item(index, hand == Hand::Off, cost);
        let inv = &mut self.players[index].inventory;
        if inv.slot(slot).is_empty() {
            let rod = ItemStack::new(
                glowberry_data::ItemId::from_name("minecraft:fishing_rod").unwrap(),
                1,
                patch,
            );
            let damage = ComponentType::from_name("minecraft:damage").unwrap();
            inv.set_slot(
                slot,
                rod.with_component(damage, Some(Component::Integer(0))),
            );
        }
    }

    pub(super) fn charge_jump(&mut self, index: usize, strength: u8) {
        if let Some(slot) = self.vehicle(index)
            && self.entities.mob(slot).type_id.name() == storm::HORSE
            && controls(&self.players[index], self.entities.mob(slot))
        {
            self.players[index].controls.jump = Some(strength);
        }
    }

    // A chicken follows the target acquired by its rider on the previous
    // tick. A spider already has its own pursuit and attack goals.
    pub(super) fn jockey_target(&self, slot: Slot) -> Option<Target> {
        let mount = self.entities.mob(slot);
        if mount.no_ai
            || !matches!(
                mount.type_id.name(),
                "minecraft:chicken" | "minecraft:strider"
            )
        {
            return None;
        }
        let id = self.entities.links.riders(mount.id).next()?;
        let rider = self.entities.mob(self.entities.by_id(id)?);
        if rider.ty.hostile.is_none() || rider.goal_target == 0 {
            return None;
        }
        let feet = self
            .players
            .iter()
            .find(|p| p.entity_id == rider.goal_target)
            .map(|p| p.position)
            .or_else(|| {
                self.entities
                    .by_id(rider.goal_target)
                    .map(|slot| self.entities.identity(slot).2)
            })?;
        Some(Target {
            feet,
            eyes: None,
            pursuit: Some(Pursuit::Visit {
                speed: 1.,
                close: 1.,
            }),
        })
    }

    pub(super) fn drive(&mut self, slot: Slot) -> Option<Drive> {
        let mob = self.entities.mob(slot);
        let rider = self.entities.links.riders(mob.id).next()?;
        let player = self.players.iter_mut().find(|p| p.entity_id == rider)?;
        if !controls(player, mob) {
            player.controls.reported = false;
            return None;
        }
        let mob = self.entities.mob_mut(slot);
        mob.yaw = player.yaw;
        mob.head_yaw = player.yaw;
        mob.pitch = player.pitch * 0.5;
        let mut forward = 1.;
        let mut sideways = 0.;
        let speed = if mob.type_id.name() == storm::HORSE {
            let key = |mask| f64::from(u8::from(player.controls.input.0 & mask != 0));
            forward = key(1) - key(2);
            if forward < 0. {
                forward *= 0.25;
            }
            sideways = (key(4) - key(8)) * 0.5;
            if let Some(charge) = player.controls.jump.take()
                && mob.on_ground
            {
                let power = if charge >= 90 {
                    1.
                } else {
                    0.4 + f64::from(charge) / 225.
                };
                mob.vel[1] = jump_velocity(mob, power);
                if forward > 0. {
                    let [x, z] = player.forward();
                    mob.vel[0] += 0.4 * x * power;
                    mob.vel[2] += 0.4 * z * power;
                }
            }
            mob.speed() as f32
        } else {
            steering_speed(mob)
        };
        // Once the client has taken over, a tick without a report means
        // there was no movement. Predicting it would move the mount twice.
        Some(if player.controls.reported {
            Drive::Reported
        } else {
            Drive::Input {
                forward,
                sideways,
                speed,
            }
        })
    }

    pub(super) fn move_vehicle(
        &mut self,
        index: usize,
        report: play::VehiclePosition,
        ground: bool,
    ) {
        let Some(slot) = self.vehicle(index) else {
            return;
        };
        let player = &self.players[index];
        let mob = self.entities.mob(slot);
        if player.awaiting_teleport.is_some() || !controls(player, mob) {
            return;
        }
        let before = mob.pos;
        let delta = std::array::from_fn(|i| report.position[i] - before[i]);
        let seat = seat(mob, None);
        let distance: f64 = (0..3)
            .map(|i| (seat[i] + delta[i] - player.last_tick_position[i]).powi(2))
            .sum();
        let pos = block_at(report.position);
        let clipped = || {
            let movement = physics::collide(&self.world, &mob.bbox(), delta);
            (0..3).any(|i| (movement.delta[i] - delta[i]).abs() > 0.0625)
        };
        if distance > 100.
            || !self
                .world
                .has_entity_chunk(crate::world::chunk::ChunkPos::of_block(pos))
            || clipped()
        {
            player.send(&play::VehiclePosition {
                position: before,
                rotation: [mob.yaw, mob.pitch],
            });
            return;
        }
        self.players[index].controls.reported = true;
        let mob = self.entities.mob_mut(slot);
        mob.pos = report.position;
        mob.vel = delta;
        [mob.yaw, mob.pitch] = report.rotation;
        mob.on_ground = ground;
        self.entities.refile(slot, before);
        self.position_players();
    }

    pub(super) fn position_players(&mut self) {
        for i in 0..self.players.len() {
            let Some(slot) = self.vehicle(i) else {
                continue;
            };
            let mob = self.entities.mob(slot);
            if mob.health <= 0.
                || self.entities.removed(slot)
                || self.players[i].game_mode == GameMode::Spectator
            {
                self.dismount(i);
                continue;
            }
            let player = &mut self.players[i];
            let pos = seat(mob, None);
            player.moved |= player.position != pos;
            player.position = pos;
            player.on_ground = false;
            self.update_view_centre(i);
        }
    }

    fn send_seats(&self, vehicle: i32) {
        let passengers: SmallVec<[_; 2]> = self.entities.links.riders(vehicle).collect();
        self.broadcast_entity(
            vehicle,
            encode(&play::SetPassengers {
                vehicle,
                passengers: &passengers,
            }),
        );
    }

    pub(super) fn unseat(&mut self, id: i32) {
        let Some(parent) = self.entities.links.leave(id) else {
            return;
        };
        if let Some(slot) = self.entities.by_id(id) {
            self.entities.mob_mut(slot).vehicle = 0;
        } else if let Some(p) = self.players.iter_mut().find(|p| p.entity_id == id) {
            p.controls = Controls::default();
        }
        self.send_seats(parent);
    }

    pub(super) fn eject_riders(&mut self, vehicle: i32) {
        while let Some(id) = {
            let mut riders = self.entities.links.riders(vehicle);
            riders.next()
        } {
            if let Some(i) = self.players.iter().position(|p| p.entity_id == id) {
                self.dismount(i);
            } else {
                self.unseat(id);
            }
        }
    }

    pub(super) fn dismount(&mut self, index: usize) {
        let Some(slot) = self.vehicle(index) else {
            return;
        };
        let p = &self.players[index];
        let at = dismount_position(&self.world, self.entities.mob(slot), p.yaw);
        let angles = [p.yaw, p.pitch];
        self.unseat(p.entity_id);
        self.teleport_player(index, at, angles, [false; 5]);
    }
}

fn dismount_position(world: &dyn physics::Terrain, mob: &Mob, yaw: f32) -> [f64; 3] {
    let [x, y, z] = mob.pos;
    let base = block_at(mob.pos);
    let name = mob.type_id.name();
    let top = y + mob.dimensions()[1];
    let fallback = [x, top, z];
    if name == storm::HORSE {
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        let radius = (mob.dimensions()[0] + 0.6) * 0.5 + 1e-5;
        let scale = radius / sin.abs().max(cos.abs());
        for side in [scale, -scale] {
            let (x, z) = (x - cos * side, z - sin * side);
            for dy in 0..=2 {
                let pos = block_at([x, y + f64::from(dy), z]);
                for height in [1.8, 1.5, 0.6] {
                    if let Some([_, floor, _]) = respawn::landing(world, pos, true, height) {
                        let at = [x, floor, z];
                        if !physics::is_stuck(world, &crate::block::bounding_box(at, height)) {
                            return at;
                        }
                    }
                }
            }
        }
        return fallback;
    }
    if mob.ty.hooks.lava_walker {
        for turn in [0., -22.5, 22.5, -45., 45.] {
            let (sin, cos) = f64::from(yaw + turn).to_radians().sin_cos();
            let scale = (mob.dimensions()[0] + 0.6) * 0.5 / sin.abs().max(cos.abs());
            let mut pos = block_at([x - scale * sin, top, z + scale * cos]);
            while pos.y >= base.y - 1 {
                for height in [1.8, 1.5, 0.6] {
                    if let Some(at) = respawn::landing(world, pos, true, height) {
                        return at;
                    }
                }
                pos.y -= 1;
            }
        }
        return fallback;
    }
    let [dx, dz] = match ((mob.yaw / 90. + 0.5).floor() as i32).rem_euclid(4) {
        0 => [0, 1],
        1 => [-1, 0],
        2 => [0, -1],
        _ => [1, 0],
    };
    for height in [1.8, 1.5, 0.6] {
        for (right, forward) in [
            (1, 0),
            (-1, 0),
            (1, -1),
            (-1, -1),
            (1, 1),
            (-1, 1),
            (0, -1),
            (0, 1),
        ] {
            let pos = BlockPos::new(
                base.x - dz * right + dx * forward,
                base.y,
                base.z + dx * right + dz * forward,
            );
            if let Some(at) = respawn::landing(world, pos, true, height) {
                return at;
            }
        }
    }
    fallback
}

#[cfg(test)]
mod tests;
