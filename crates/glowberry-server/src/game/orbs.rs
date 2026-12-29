use bytes::Bytes;
use glowberry_data::Aabb;
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType},
    packets::{
        block::BlockPos,
        play::{self, EntityData, GameMode},
    },
};
use uuid::Uuid;

use super::{
    Game, Player,
    items::{position_sync, small_entity_pairing_data},
};
use crate::{
    enchantments::{self as enchanting, Context as EnchantContext},
    entity::{ORBS, Slot, current::Immersion, intersects, orb::Orb, physics},
    inventory::OFF_HAND,
    world::{
        World,
        chunk::{ChunkPos, MIN_Y},
    },
};

const VALUES: [i32; 11] = [2477, 1237, 617, 307, 149, 73, 37, 17, 7, 3, 1];
const SIZE: f64 = 0.5;
const MERGE_GROUPS: i32 = 40;

impl Orb {
    pub(super) fn hitbox(&self) -> Aabb {
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - SIZE * 0.5, y, z - SIZE * 0.5],
            max: [x + SIZE * 0.5, y + SIZE, z + SIZE * 0.5],
        }
    }

    pub(super) fn pairing(&self, kind: i32) -> [Bytes; 2] {
        let add = encode(&play::AddEntity {
            entity_id: self.id,
            uuid: Uuid::from_u128(self.uuid),
            kind,
            position: self.pos,
            yaw: self.rotation[0],
            pitch: self.rotation[1],
            head_yaw: 0.0,
            data: 0,
            velocity: self.velocity,
        });
        let data = small_entity_pairing_data(
            self.id,
            self.saved.fire_visible,
            (play::EXPERIENCE_ORB_VALUE, EntityData::VarInt(self.points)),
        );
        [add, data]
    }

    fn tick(
        &mut self,
        world: &World,
        players: &[Player],
        rng: &mut crate::rng::Rng,
    ) -> physics::BubbleSurfaces {
        let active = |p: &&Player| {
            !p.vitals.is_dead()
                && p.game_mode != GameMode::Spectator
                && distance_squared(p.position, self.pos) <= 64.0
        };
        let target = self
            .target
            .and_then(|id| players.iter().find(|p| p.entity_id == id))
            .filter(active)
            .or_else(|| {
                players.iter().filter(active).min_by(|a, b| {
                    distance_squared(a.position, self.pos)
                        .total_cmp(&distance_squared(b.position, self.pos))
                })
            });
        self.target = target.map(|p| p.entity_id);

        let [x, y, z] = self.pos;
        let block = BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32);
        let immersion = Immersion::of(world, self.hitbox());
        immersion.carry(&mut self.velocity);
        if physics::eyes_in_water(world, [x, y + SIZE * 0.85, z]) {
            self.velocity[0] *= 0.99;
            self.velocity[1] = (self.velocity[1] + 0.0005).min(0.06);
            self.velocity[2] *= 0.99;
        } else if !self.saved.no_gravity && !physics::is_stuck(world, &self.hitbox()) {
            self.velocity[1] -= 0.03;
        }
        if physics::is_lava(world.block(block)) {
            self.velocity = [
                f64::from((rng.next_f32() - rng.next_f32()) * 0.2),
                0.2,
                f64::from((rng.next_f32() - rng.next_f32()) * 0.2),
            ];
        }
        if let Some(player) = target {
            let mut aim = player.position;
            aim[1] += (player.actor().eye_position()[1] - aim[1]) * 0.5;
            let distance = distance_squared(aim, self.pos).sqrt();
            if distance > 0.0 {
                let pull = (1.0 - distance / 8.0).powi(2) * 0.1 / distance;
                for (axis, velocity) in self.velocity.iter_mut().enumerate() {
                    *velocity += (aim[axis] - self.pos[axis]) * pull;
                }
            }
        }
        let wanted = self.snare.take_move(&mut self.velocity);
        let moved = physics::collide_body(world, &self.hitbox(), wanted, self.fall, false);
        self.on_ground = moved.landed(wanted[1]);
        let fall_speed = self.velocity[1];
        let fall = self.fall;
        moved.apply_to(&mut self.pos, wanted);
        self.fall = physics::fall_after(
            self.fall,
            moved.delta[1],
            self.on_ground || immersion.water().is_some(),
        );
        let landed = self.on_ground.then_some(moved.delta);
        let bounds = self.hitbox();
        let footing = || physics::footing(world, &bounds, landed, physics::LONG_REACH);
        let floor = self.on_ground.then(footing);
        let drag = f64::from(0.98f32 * floor.map_or(1.0, |floor| floor.block().data().friction));
        for axis in 0..3 {
            if axis != 1 && moved.collided[axis] {
                self.velocity[axis] = 0.0;
            }
        }
        if self.on_ground {
            let falls = [0.03, f64::from(0.98_f32)];
            physics::touch_down(
                world,
                &bounds,
                moved.delta,
                fall_speed,
                falls,
                &mut self.velocity,
            );
        } else if moved.collided[1] {
            self.velocity[1] = 0.0;
        }
        let contact = physics::BlockContact::apply(
            world,
            self.hitbox(),
            [moved.delta, wanted],
            self.on_ground,
            &mut self.velocity,
        );
        self.snare = contact.snare.after_fall(fall);
        if !self.on_ground && contact.breaks_fall() {
            self.fall = (-moved.delta[1]).max(0.);
        }
        let bubbles = contact.surfaces;
        for axis in &mut self.velocity {
            *axis *= drag;
        }
        let grip = f64::from(physics::grip(world, self.pos, || {
            floor.unwrap_or_else(footing)
        }));
        self.velocity[0] *= grip;
        self.velocity[2] *= grip;
        if self.on_ground && fall_speed < -0.03 {
            self.velocity[1] = -fall_speed * 0.4;
        }
        self.age = self.age.saturating_add(1);
        self.ticks = self.ticks.wrapping_add(1);
        if self.age >= 6000 || self.pos[1] < f64::from(MIN_Y - 64) {
            self.count = 0;
        }
        bubbles
    }
}

impl Game {
    pub(super) fn spawn_experience(&mut self, pos: [f64; 3], amount: i32) {
        self.scatter_experience(pos, amount, [0, 1, 0]);
    }

    pub(super) fn scatter_experience(&mut self, pos: [f64; 3], mut amount: i32, normal: [i32; 3]) {
        for points in VALUES {
            while amount >= points {
                amount -= points;
                let group = self.rng.below(MERGE_GROUPS as u32) as i32;
                let nearby = Aabb {
                    min: pos.map(|v| v - 0.5),
                    max: pos.map(|v| v + 0.5),
                };
                let merge = self.entities.orb_slots().find(|&slot| {
                    let orb = self.entities.orb(slot);
                    orb.count > 0
                        && orb.id % MERGE_GROUPS == group
                        && orb.points == points
                        && intersects(&nearby, &orb.hitbox())
                });
                if let Some(slot) = merge {
                    let orb = self.entities.orb_mut(slot);
                    orb.count = orb.count.saturating_add(1);
                    orb.age = 0;
                    continue;
                }
                self.launch_orb(pos, points, normal);
            }
        }
    }

    pub(super) fn add_experience_orb(&mut self, pos: [f64; 3], points: i32) {
        self.launch_orb(pos, points, [0, 1, 0]);
    }

    fn launch_orb(&mut self, pos: [f64; 3], points: i32, normal: [i32; 3]) {
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        let uuid = (u128::from(self.rng.next_u64()) << 64 | u128::from(self.rng.next_u64()))
            & !(0xF000 << 64 | 0xC000 << 48)
            | (0x4000 << 64 | 0x8000 << 48);
        // Only the axis perpendicular to the struck face is one-sided.
        let velocity = std::array::from_fn(|axis| {
            let speed = if axis == 1 { 0.4 } else { 0.2 };
            let lo = if normal[axis] > 0 { 0.0 } else { -speed };
            let hi = if normal[axis] < 0 { 0.0 } else { speed };
            self.rng.between_f64(lo, hi)
        });
        let orb = Orb {
            id,
            uuid,
            pos,
            velocity,
            rotation: [0.0; 2],
            points,
            count: 1,
            age: 0,
            ticks: 0,
            target: None,
            on_ground: false,
            snare: Default::default(),
            fall: 0.,
            saved: Default::default(),
        };
        let id = orb.id;
        let slot = self.entities.add_orb(orb);
        // Its viewers see it this tick, not on the next pass.
        let percentage = self.shared.config.entity_broadcast_range.get();
        let mut pairing = None;
        for player in &mut self.players {
            if !super::items::visible(&self.entities, slot, player, percentage) {
                continue;
            }
            let orb = self.entities.orb(slot);
            let packets = pairing.get_or_insert_with(|| orb.pairing(self.orb_entity_type));
            player.out.bundle(packets, &[]);
            player.tracking.insert(id);
        }
    }

    pub(super) fn tick_orb(&mut self, slot: Slot) {
        let orb = self.entities.orb(slot);
        let before = orb.pos;
        if orb.count <= 0
            || !self
                .world
                .has_entity_chunk(ChunkPos::containing(before[0], before[2]))
        {
            return;
        }
        if orb.ticks.is_multiple_of(20) {
            let area = orb.hitbox();
            let area = Aabb {
                min: area.min.map(|v| v - 0.5),
                max: area.max.map(|v| v + 0.5),
            };
            let mut merges = smallvec::SmallVec::<[Slot; 4]>::new();
            self.entities.visit_sections(&area, |other| {
                if other != slot && other.pool() == ORBS {
                    let other_orb = self.entities.orb(other);
                    if other_orb.count > 0
                        && other_orb.points == orb.points
                        && (other_orb.id - orb.id) % MERGE_GROUPS == 0
                        && intersects(&area, &other_orb.hitbox())
                    {
                        merges.push(other);
                    }
                }
            });
            for other in merges {
                let other = self.entities.orb_mut(other);
                let (age, count) = (other.age, std::mem::take(&mut other.count));
                let orb = self.entities.orb_mut(slot);
                orb.count = orb.count.saturating_add(count);
                orb.age = orb.age.min(age);
            }
        }
        let bubbles = self
            .entities
            .orb_mut(slot)
            .tick(&self.world, &self.players, &mut self.rng);
        self.entities.refile(slot, before);
        self.body_came_down(slot, before, self.entities.orb(slot).on_ground);
        self.bubble_particles(bubbles);
        self.tick_drop_contact(slot, before);
    }

    pub(super) fn pick_up_orbs(&mut self) {
        if self.entities.orb_slots().next().is_none() {
            for player in &mut self.players {
                player.orb_delay = 0;
            }
            return;
        }
        let mut pickups = Vec::new();
        for player in &mut self.players {
            player.orb_delay = player.orb_delay.saturating_sub(1);
            if player.orb_delay != 0
                || player.vitals.is_dead()
                || player.game_mode == GameMode::Spectator
            {
                continue;
            }
            let bounds = player.hitbox();
            let area = Aabb {
                min: [
                    bounds.min[0] - 1.0,
                    bounds.min[1] - 0.5,
                    bounds.min[2] - 1.0,
                ],
                max: [
                    bounds.max[0] + 1.0,
                    bounds.max[1] + 0.5,
                    bounds.max[2] + 1.0,
                ],
            };
            let mut candidates = self.entities.orb_slots().filter(|&slot| {
                let orb = self.entities.orb(slot);
                orb.count > 0 && intersects(&area, &orb.hitbox())
            });
            let Some(first) = candidates.next() else {
                continue;
            };
            let mut picked = first;
            for (i, next) in candidates.enumerate() {
                if self.rng.below(i as u32 + 2) == 0 {
                    picked = next;
                }
            }
            player.orb_delay = 2;
            let picked = self.entities.orb_mut(picked);
            picked.count -= 1;
            pickups.push((picked.id, player.entity_id));
            let context = player.enchantment_context(&self.world);
            let points = mend(player, &mut self.rng, picked.points, context);
            if points > 0 {
                player.experience.add(points);
                player.sync_experience();
            }
        }
        for (orb_id, player_id) in pickups {
            self.picked_up_mount(orb_id);
            let packet = encode(&play::TakeItemEntity {
                item_entity_id: orb_id,
                collector_entity_id: player_id,
                amount: 1,
            });
            for player in self.players.iter().filter(|p| p.tracking.contains(&orb_id)) {
                player.send_bytes(packet.clone());
            }
        }
    }

    pub(super) fn sync_orb_movement(&self) {
        for slot in self.entities.orb_slots() {
            let orb = self.entities.orb(slot);
            if orb.count <= 0 || !orb.ticks.is_multiple_of(20) {
                continue;
            }
            let position = position_sync(orb.id, orb.pos, orb.rotation, orb.on_ground);
            let motion = encode(&play::SetEntityMotion {
                entity_id: orb.id,
                velocity: orb.velocity,
            });
            for player in self.players.iter().filter(|p| p.tracking.contains(&orb.id)) {
                player.send_bytes(position.clone());
                player.send_bytes(motion.clone());
            }
        }
    }
}

fn mend(
    player: &mut Player,
    rng: &mut crate::rng::Rng,
    mut points: i32,
    context: EnchantContext,
) -> i32 {
    while points > 0 {
        let mut candidates = [0; 6];
        let mut count = 0;
        for slot in [36 + player.inventory.selected(), OFF_HAND, 5, 6, 7, 8] {
            let stack = player.inventory.slot(slot);
            if enchanting::supports_value(
                stack,
                enchanting::ANY,
                glowberry_data::enchantments::ValueKind::RepairWithXp,
            ) && stack
                .integer_component("minecraft:damage", Some(0))
                .unwrap_or(0)
                > 0
            {
                candidates[count] = slot;
                count += 1;
            }
        }
        if count == 0 {
            break;
        }
        let slot = candidates[rng.below(count as u32) as usize];
        let stack = player.inventory.slot(slot);
        let damage = stack
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0);
        let capacity = enchanting::modify(
            stack,
            enchanting::ANY,
            glowberry_data::enchantments::ValueKind::RepairWithXp,
            points as f32,
            context,
            None,
        ) as i32;
        if capacity <= 0 {
            break;
        }
        let repair = damage.min(capacity);
        let ty = ComponentType::from_name("minecraft:damage").unwrap();
        let stack = stack.with_component(ty, Some(Component::Integer(damage - repair)));
        player.inventory.set_slot(slot, stack);
        points -= (i64::from(repair) * i64::from(points) / i64::from(capacity)) as i32;
    }
    points
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}
