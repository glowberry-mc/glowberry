//! Item entities on the game thread: spawning, picking up, and telling
//! players about them. Each update is encoded once and cloned to every
//! viewer.

use std::collections::HashSet;

use bytes::Bytes;
use patinamc_data::Aabb;
use patinamc_protocol::{
    encode,
    item::ItemStack,
    packets::play::{self, EntityData},
};
use uuid::Uuid;

use super::Game;
use crate::{
    entity::{
        Slot,
        item::{DroppedItem, SyncState, THROWN_DELAY},
    },
    world::chunk::ChunkPos,
};

/// Items are tracked to players within 6 chunks, as in vanilla.
const TRACKING_RANGE: f64 = 96.0;
/// Positions closer than this to what viewers have aren't worth sending.
const MIN_MOVE_SQ: f64 = 7.629_394_5e-6;

impl Game {
    /// Adds an item to the world with vanilla's age and the given delay.
    pub(super) fn spawn_item(
        &mut self,
        pos: [f64; 3],
        vel: [f64; 3],
        stack: ItemStack,
        pickup_delay: i16,
        thrower: Option<u128>,
    ) {
        if stack.is_empty() {
            return;
        }
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        // A version 4 UUID, as vanilla gives entities.
        let uuid = (u128::from(self.rng.next_u64()) << 64 | u128::from(self.rng.next_u64()))
            & !(0xF000 << 64 | 0xC000 << 48)
            | (0x4000 << 64 | 0x8000 << 48);
        let mut entity = DroppedItem::new(id, uuid, pos, vel, stack, &mut self.rng);
        entity.pickup_delay = pickup_delay;
        entity.thrower = thrower;
        self.entities.add_item(entity);
    }


    /// Throws whatever a player's inventory let go of this tick.
    pub(super) fn throw_from_inventory(&mut self, index: usize) {
        let thrown = self.players[index].inventory.take_thrown();
        for stack in thrown {
            self.drop_from_player(index, stack, false);
        }
    }


    /// A player walking over items picks up what fits.
    pub(super) fn pick_up_items(&mut self, index: usize) {
        let player = &self.players[index];
        if player.vitals.is_dead() || player.game_mode == play::GameMode::Spectator {
            return;
        }
        let b = player.hitbox();
        let area = Aabb {
            min: [b.min[0] - 1.0, b.min[1] - 0.5, b.min[2] - 1.0],
            max: [b.max[0] + 1.0, b.max[1] + 0.5, b.max[2] + 1.0],
        };
        let (collector, uuid) = (player.entity_id, player.uuid.as_u128());
        for slot in self.entities.items_in(&area) {
            let item = self.entities.item(slot);
            if item.pickup_delay != 0 || item.owner.is_some_and(|owner| owner != uuid) {
                continue;
            }
            let count = item.stack.count();
            let left = self.players[index].inventory.add(item.stack.clone());
            if left.count() == count {
                continue;
            }
            let item_id = item.id;
            // The item flies to the player for everyone who sees it.
            let body = encode(&play::TakeItemEntity {
                item_entity_id: item_id,
                collector_entity_id: collector,
                amount: count,
            });
            for viewer in self
                .players
                .iter()
                .filter(|p| p.tracking.contains(&item_id))
            {
                viewer.send_bytes(body.clone());
            }
            let item = self.entities.item_mut(slot);
            if left.is_empty() {
                item.removed = true;
            } else {
                item.stack = left;
                item.sync.stack_changed = true;
            }
        }
    }

    /// Ticks every item, then brings each player's view of them up to date.
    pub(super) fn tick_items(&mut self) {
        self.entities.tick(&self.world, &mut self.rng);
    }

    /// Who sees which item, then each item's changes to its viewers, then
    /// removals.
    pub(super) fn sync_items(&mut self) {
        // Players start and stop seeing items.
        for index in 0..self.players.len() {
            let player = &self.players[index];
            let range = TRACKING_RANGE.min(f64::from((player.view.radius - 1) * 16));
            let [px, _, pz] = player.position;
            let visible: Vec<(i32, Slot)> = self
                .entities
                .slots()
                .filter(|&slot| {
                    let item = self.entities.item(slot);
                    let (dx, dz) = (item.pos[0] - px, item.pos[2] - pz);
                    !item.removed
                        && dx * dx + dz * dz <= range * range
                        && player
                            .chunks
                            .sent
                            .contains(&ChunkPos::containing(item.pos[0], item.pos[2]))
                })
                .map(|slot| (self.entities.item(slot).id, slot))
                .collect();
            let orbs: Vec<_> = self.orbs.iter().filter(|orb| orb.visible(player)).collect();
            let ids: HashSet<i32> = visible
                .iter()
                .map(|&(id, _)| id)
                .chain(orbs.iter().map(|orb| orb.id()))
                .collect();
            let player = &mut self.players[index];
            let gone: Vec<i32> = player
                .tracking
                .iter()
                .copied()
                .filter(|id| !ids.contains(id))
                .collect();
            if !gone.is_empty() {
                for id in &gone {
                    player.tracking.remove(id);
                }
                player.send(&play::RemoveEntities(&gone));
            }
            for (id, slot) in visible {
                if player.tracking.insert(id) {
                    for body in pairing(self.entities.item(slot), self.item_entity_type) {
                        player.send_bytes(body);
                    }
                }
            }
            for orb in orbs {
                if player.tracking.insert(orb.id()) {
                    for packet in orb.pairing(self.orb_entity_type) {
                        player.send_bytes(packet);
                    }
                }
            }
        }

        // Then what changed, once per item, to everyone who sees it.
        let slots: Vec<_> = self.entities.slots().collect();
        for slot in slots {
            let item = self.entities.item_mut(slot);
            let bodies = changes(item);
            if bodies.is_empty() {
                continue;
            }
            let id = item.id;
            for viewer in self.players.iter().filter(|p| p.tracking.contains(&id)) {
                bodies
                    .iter()
                    .for_each(|body| viewer.send_bytes(body.clone()));
            }
        }
    }

    /// Takes removed items out of the world and off every screen.
    pub(super) fn sweep_items(&mut self) {
        let gone = self.entities.sweep();
        self.untrack_entities(&gone);
    }

    pub(super) fn untrack_entities(&mut self, gone: &[i32]) {
        if gone.is_empty() {
            return;
        }
        for player in &mut self.players {
            let seen: Vec<i32> = gone
                .iter()
                .copied()
                .filter(|id| player.tracking.remove(id))
                .collect();
            if !seen.is_empty() {
                player.send(&play::RemoveEntities(&seen));
            }
        }
    }
}

/// What a player needs when an item comes into view: the entity where
/// viewers last saw it, and its stack.
fn pairing(item: &DroppedItem, kind: i32) -> [Bytes; 2] {
    let add = encode(&play::AddEntity {
        entity_id: item.id,
        uuid: Uuid::from_u128(item.uuid),
        kind,
        position: item.sync.base,
        yaw: item.yaw,
        pitch: item.pitch,
        head_yaw: 0.0,
        data: 0,
        velocity: item.sync.velocity,
    });
    [add, stack_data(item)]
}

fn stack_data(item: &DroppedItem) -> Bytes {
    encode(&play::SetEntityData {
        entity_id: item.id,
        values: &[(play::ITEM_ENTITY_ITEM, EntityData::ItemStack(&item.stack))],
    })
}

/// The packets that bring viewers up to date with an item this tick, as
/// vanilla's entity tracker sends them: every 20 ticks, or at once after a
/// sharp change or a new stack.
fn changes(item: &mut DroppedItem) -> Vec<Bytes> {
    let mut out = Vec::new();
    let sync = &mut item.sync;
    let due = sync.urgent || sync.ticks.is_multiple_of(20) || sync.stack_changed;
    sync.ticks += 1;
    if due {
        let stack_changed = std::mem::take(&mut sync.stack_changed);
        sync.urgent = false;
        sync.since_teleport += 1;
        let moved: f64 = (0..3).map(|i| (item.pos[i] - sync.base[i]).powi(2)).sum();
        // Counted before this tick's increment, as vanilla counts it.
        let send_position = moved >= MIN_MOVE_SQ || (sync.ticks - 1).is_multiple_of(60);
        let movement = if sync.since_teleport > 400 || sync.on_ground != item.on_ground {
            sync.on_ground = item.on_ground;
            sync.since_teleport = 0;
            Some(position_sync(
                item.id,
                item.pos,
                [item.yaw, item.pitch],
                item.on_ground,
            ))
        } else if send_position {
            Some(match relative_move(sync, item.pos) {
                Some(delta) => encode(&play::MoveEntityPos {
                    entity_id: item.id,
                    delta,
                    on_ground: item.on_ground,
                }),
                None => position_sync(item.id, item.pos, [item.yaw, item.pitch], item.on_ground),
            })
        } else {
            None
        };

        let velocity = item.vel;
        let diff: f64 = (0..3)
            .map(|i| (velocity[i] - sync.velocity[i]).powi(2))
            .sum();
        let still = velocity.iter().all(|&v| v == 0.0);
        if diff > 1.0e-7 || (diff > 0.0 && still) {
            sync.velocity = velocity;
            out.push(encode(&play::SetEntityMotion {
                entity_id: item.id,
                velocity,
            }));
        }
        if let Some(movement) = movement {
            out.push(movement);
            sync.base = item.pos;
        }
        if stack_changed {
            out.push(stack_data(item));
        }
    }
    out
}

/// The move from what viewers have, in vanilla's 1/4096 block steps, if it fits.
fn relative_move(sync: &SyncState, pos: [f64; 3]) -> Option<[i16; 3]> {
    let step = |v: f64| (v * 4096.0).round() as i64;
    let mut delta = [0i16; 3];
    for i in 0..3 {
        delta[i] = i16::try_from(step(pos[i]) - step(sync.base[i])).ok()?;
    }
    Some(delta)
}

pub(super) fn position_sync(
    entity_id: i32,
    position: [f64; 3],
    [yaw, pitch]: [f32; 2],
    on_ground: bool,
) -> Bytes {
    encode(&play::EntityPositionSync {
        entity_id,
        position,
        yaw,
        pitch,
        on_ground,
    })
}
