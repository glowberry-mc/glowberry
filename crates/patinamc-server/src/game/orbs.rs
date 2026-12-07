use bytes::Bytes;
use patinamc_data::Aabb;
use patinamc_protocol::{
    encode,
    item::{Component, ComponentType},
    packets::{
        block::BlockPos,
        play::{self, EntityData, GameMode},
    },
};
use uuid::Uuid;

use super::{Game, Player, items::position_sync};
use crate::{
    entity::physics,
    inventory::OFF_HAND,
    loot::enchantment_level,
    world::{
        World,
        chunk::{ChunkPos, MIN_Y},
    },
};

const VALUES: [i32; 11] = [2477, 1237, 617, 307, 149, 73, 37, 17, 7, 3, 1];
const SIZE: f64 = 0.5;
const MERGE_GROUPS: i32 = 40;
const TRACKING_RANGE: f64 = 96.0;

pub(super) struct Orb {
    id: i32,
    uuid: Uuid,
    pos: [f64; 3],
    velocity: [f64; 3],
    points: i32,
    count: u32,
    age: u16,
    ticks: u16,
    target: Option<i32>,
    on_ground: bool,
}

impl Orb {
    fn hitbox(&self) -> Aabb {
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - SIZE * 0.5, y, z - SIZE * 0.5],
            max: [x + SIZE * 0.5, y + SIZE, z + SIZE * 0.5],
        }
    }

    pub(super) fn visible(&self, player: &Player) -> bool {
        let range = TRACKING_RANGE.min(f64::from((player.view.radius - 1) * 16));
        let [x, _, z] = self.pos;
        (x - player.position[0]).powi(2) + (z - player.position[2]).powi(2) <= range.powi(2)
            && player.chunks.sent.contains(&ChunkPos::containing(x, z))
    }

    pub(super) fn id(&self) -> i32 {
        self.id
    }

    pub(super) fn pairing(&self, kind: i32) -> [Bytes; 2] {
        let add = encode(&play::AddEntity {
            entity_id: self.id,
            uuid: self.uuid,
            kind,
            position: self.pos,
            yaw: 0.0,
            pitch: 0.0,
            head_yaw: 0.0,
            data: 0,
            velocity: self.velocity,
        });
        let data = encode(&play::SetEntityData {
            entity_id: self.id,
            values: &[(play::EXPERIENCE_ORB_VALUE, EntityData::VarInt(self.points))],
        });
        [add, data]
    }

    fn tick(&mut self, world: &World, players: &[Player], rng: &mut crate::rng::Rng) {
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
        if physics::in_water(world, [x, y + SIZE * 0.5, z]) {
            self.velocity[0] *= 0.99;
            self.velocity[1] = (self.velocity[1] + 0.0005).min(0.06);
            self.velocity[2] *= 0.99;
        } else if !physics::is_stuck(world, &self.hitbox()) {
            self.velocity[1] -= 0.03;
        }
        if let Some((_, false)) = physics::fluid_at(world, block) {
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
        let moved = physics::collide(world, &self.hitbox(), self.velocity);
        self.on_ground = moved.landed(self.velocity[1]);
        let drag = if self.on_ground {
            let below = BlockPos::new(block.x, (y + moved.delta[1] - 1.0).floor() as i32, block.z);
            f64::from(0.98f32 * world.block(below).block().data().friction)
        } else {
            f64::from(0.98f32)
        };
        let fall_speed = self.velocity[1];
        for (axis, pos) in self.pos.iter_mut().enumerate() {
            *pos += moved.delta[axis];
            if axis != 1 && moved.collided[axis] {
                self.velocity[axis] = 0.0;
            }
            self.velocity[axis] *= drag;
        }
        if self.on_ground {
            self.velocity[1] = if fall_speed < -0.03 {
                -fall_speed * 0.4
            } else {
                0.0
            };
        } else if moved.collided[1] {
            self.velocity[1] = 0.0;
        }
        self.age += 1;
        self.ticks = self.ticks.wrapping_add(1);
        if self.age >= 6000 || self.pos[1] < f64::from(MIN_Y - 64) {
            self.count = 0;
        }
    }
}

impl Game {
    pub(super) fn spawn_experience(&mut self, pos: [f64; 3], mut amount: i32) {
        for points in VALUES {
            while amount >= points {
                amount -= points;
                let group = self.rng.below(MERGE_GROUPS as u32) as i32;
                let nearby = Aabb {
                    min: pos.map(|v| v - 0.5),
                    max: pos.map(|v| v + 0.5),
                };
                if let Some(orb) = self.orbs.iter_mut().find(|orb| {
                    orb.count > 0
                        && orb.id % MERGE_GROUPS == group
                        && orb.points == points
                        && intersects(nearby, orb.hitbox())
                }) {
                    orb.count = orb.count.saturating_add(1);
                    orb.age = 0;
                    continue;
                }
                let id = self.next_entity_id;
                self.next_entity_id += 1;
                let uuid = Uuid::from_u128(
                    (u128::from(self.rng.next_u64()) << 64 | u128::from(self.rng.next_u64()))
                        & !(0xF000 << 64 | 0xC000 << 48)
                        | (0x4000 << 64 | 0x8000 << 48),
                );
                let velocity = [
                    self.rng.between_f64(-0.2, 0.2),
                    self.rng.between_f64(0.0, 0.4),
                    self.rng.between_f64(-0.2, 0.2),
                ];
                let orb = Orb {
                    id,
                    uuid,
                    pos,
                    velocity,
                    points,
                    count: 1,
                    age: 0,
                    ticks: 0,
                    target: None,
                    on_ground: false,
                };
                let mut pairing = None;
                for player in self.players.iter_mut().filter(|p| orb.visible(p)) {
                    for packet in pairing.get_or_insert_with(|| orb.pairing(self.orb_entity_type)) {
                        player.send_bytes(packet.clone());
                    }
                    player.tracking.insert(orb.id);
                }
                self.orbs.push(orb);
            }
        }
    }

    pub(super) fn tick_orbs(&mut self) {
        for index in 0..self.orbs.len() {
            let (before, rest) = self.orbs.split_at_mut(index);
            let (orb, after) = rest.split_first_mut().unwrap();
            if orb.count == 0
                || self
                    .world
                    .loaded(ChunkPos::containing(orb.pos[0], orb.pos[2]))
                    .is_none()
            {
                orb.count = 0;
                continue;
            }
            if orb.ticks.is_multiple_of(20) {
                let area = orb.hitbox();
                let area = Aabb {
                    min: area.min.map(|v| v - 0.5),
                    max: area.max.map(|v| v + 0.5),
                };
                for other in before.iter_mut().chain(after) {
                    if other.count > 0
                        && other.points == orb.points
                        && (other.id - orb.id) % MERGE_GROUPS == 0
                        && intersects(area, other.hitbox())
                    {
                        orb.count = orb.count.saturating_add(std::mem::take(&mut other.count));
                        orb.age = orb.age.min(other.age);
                    }
                }
            }
            orb.tick(&self.world, &self.players, &mut self.rng);
        }

        if self.orbs.is_empty() {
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
            let mut candidates = self
                .orbs
                .iter_mut()
                .filter(|orb| orb.count > 0 && intersects(area, orb.hitbox()));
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
            picked.count -= 1;
            pickups.push((picked.id, player.entity_id));
            let points = mend(player, &mut self.rng, picked.points);
            if points > 0 {
                player.experience.add(points);
                player.send(&player.experience.packet());
            }
        }
        for (orb_id, player_id) in pickups {
            let packet = encode(&play::TakeItemEntity {
                item_entity_id: orb_id,
                collector_entity_id: player_id,
                amount: 1,
            });
            for player in self.players.iter().filter(|p| p.tracking.contains(&orb_id)) {
                player.send_bytes(packet.clone());
            }
        }
        self.orbs.retain(|orb| orb.count > 0);
    }

    pub(super) fn sync_orb_movement(&self) {
        for orb in &self.orbs {
            if !orb.ticks.is_multiple_of(20) {
                continue;
            }
            let position = position_sync(orb.id, orb.pos, 0.0, orb.on_ground);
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

fn mend(player: &mut Player, rng: &mut crate::rng::Rng, mut points: i32) -> i32 {
    while points > 0 {
        let mut candidates = [0; 6];
        let mut count = 0;
        for slot in [36 + player.inventory.selected(), OFF_HAND, 5, 6, 7, 8] {
            let stack = player.inventory.slot(slot);
            if enchantment_level(stack, "minecraft:mending") > 0
                && stack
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
        let repair = damage.min(points * 2);
        let ty = ComponentType::from_name("minecraft:damage").unwrap();
        let stack = stack.with_component(ty, Some(Component::Integer(damage - repair)));
        player.inventory.set_slot(slot, stack);
        points -= repair / 2;
    }
    points
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

fn intersects(a: Aabb, b: Aabb) -> bool {
    (0..3).all(|i| a.min[i] < b.max[i] && b.min[i] < a.max[i])
}
