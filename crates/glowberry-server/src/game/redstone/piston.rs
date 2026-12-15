//! A stroke advances after entity travel. Only the leading faces push.
//! Honey also carries grounded feet above its inset top.
use glowberry_data::{Aabb, SoundEventId, block};
use glowberry_protocol::packets::block::BlockPos;
use smallvec::SmallVec;

use super::{BlockWorld, Entities, GameMode, Player, intersects};
use crate::{
    block_entity::MovingBlock,
    entity::{ITEMS, Slot, physics},
    world::World,
};

#[derive(Default)]
pub(super) struct Pushes {
    // Two adjacent blocks can catch the same body. The allowance is shared
    // across all pistons on this axis for this tick only.
    spent: SmallVec<[(i32, [f64; 3]); 8]>,
}

impl Pushes {
    pub(super) fn advance(
        &mut self,
        level: &mut BlockWorld<'_>,
        entities: &mut Entities,
        players: &mut [Player],
        pos: BlockPos,
        moving: MovingBlock,
    ) -> SmallVec<[Slot; 4]> {
        let (axis, sign) = moving.direction();
        let mut area = Aabb {
            min: [f64::INFINITY; 3],
            max: [f64::NEG_INFINITY; 3],
        };
        for b in moving.travelling(pos) {
            for i in 0..3 {
                area.min[i] = area.min[i].min(b.min[i]);
                area.max[i] = area.max[i].max(b.max[i]);
            }
        }
        if area.min[0].is_infinite() {
            return SmallVec::new();
        }
        let honey = moving.state == block::HONEY_BLOCK && axis != 1;
        let top = area.max[1];
        if honey {
            area.max[1] += 0.5625;
        }
        if sign > 0. {
            area.max[axis] += 0.5;
        } else {
            area.min[axis] -= 0.5;
        }

        let mut push = |world: &World, id, body: &Aabb, grounded: bool| {
            let mut distance = 0_f64;
            for mut face in moving.travelling(pos) {
                let overlap = if sign > 0. {
                    face.min[axis] = face.max[axis];
                    face.max[axis] += 0.5;
                    face.max[axis] - body.min[axis]
                } else {
                    face.max[axis] = face.min[axis];
                    face.min[axis] -= 0.5;
                    body.max[axis] - face.min[axis]
                };
                if intersects(&face, body) {
                    distance = distance.max(overlap);
                }
            }
            if distance > 0. {
                distance = distance.min(0.5) + 0.01;
            } else if honey
                && grounded
                && body.min[1] >= top - 1e-7
                && [0, 2].into_iter().all(|i| {
                    let centre = (body.min[i] + body.max[i]) / 2.;
                    let start = area.min[i] + if i == axis && sign < 0. { 0.5 } else { 0. };
                    (start - 0.0625..=start + 0.9375).contains(&centre)
                })
            {
                distance = 0.5;
            } else {
                return None;
            }

            let index = self
                .spent
                .iter()
                .position(|&(key, _)| key == id)
                .unwrap_or_else(|| {
                    self.spent.push((id, [0.; 3]));
                    self.spent.len() - 1
                });
            let used = &mut self.spent[index].1[axis];
            let mut delta = [0.; 3];
            delta[axis] = (*used + sign * distance).clamp(-0.51, 0.51) - *used;
            *used += delta[axis];
            // A retracting head must leave the body clear of its solid base.
            if moving.source && !moving.extending {
                let base = f64::from([pos.x, pos.y, pos.z][axis]);
                delta[axis] = if sign < 0. {
                    delta[axis].max(base + 1.02 - body.min[axis])
                } else {
                    delta[axis].min(base - 0.02 - body.max[axis])
                };
            }
            Some(physics::collide(world, body, delta))
        };
        let slime = moving.state == block::SLIME_BLOCK;
        let frames = entities.displace(&area, |pool, slot, body| {
            let moved = push(
                level.world().unwrap(),
                pool.identity(slot).0,
                body,
                pool.on_ground(slot),
            )?;
            let speed = if moved.collided[axis] {
                Some(0.)
            } else {
                slime.then_some(sign)
            };
            if slot.pool() == ITEMS {
                let item = pool.item_mut(slot);
                if let Some(speed) = speed {
                    item.vel[axis] = speed;
                    item.sync.urgent = true;
                }
                // Even a horizontal move wakes the resting item's physics.
                item.on_ground = moved.collided[1] && sign < 0.;
            } else if slot.is_mob() {
                let mob = pool.mob_mut(slot);
                if let Some(speed) = speed {
                    mob.vel[axis] = speed;
                }
                mob.on_ground = moved.collided[1] && sign < 0.;
            }
            Some(moved.delta)
        });
        for player in players {
            if player.game_mode == GameMode::Spectator {
                continue;
            }
            let body = player.hitbox();
            if intersects(&area, &body)
                && let Some(moved) = push(
                    level.world().unwrap(),
                    player.entity_id,
                    &body,
                    player.on_ground,
                )
            {
                if slime || moved.collided[axis] {
                    player
                        .motion
                        .piston_velocity(axis, if moved.collided[axis] { 0. } else { sign });
                }
                player.position[axis] += moved.delta[axis];
                player.moved = true;
                if honey && body.min[1] >= top - 1e-7 {
                    // A moving carrier sounds like stone underfoot. Vanilla
                    // counts 0.6 steps per horizontal block across strokes.
                    let next = player.piston_steps.ceil().max(1.);
                    player.piston_steps += moved.delta[axis].abs() as f32 * 0.6;
                    if player.piston_steps > next {
                        level.play_sound_at(
                            Some(player.entity_id),
                            player.position,
                            SoundEventId::from_name("minecraft:block.stone.step").unwrap(),
                            7,
                            0.15,
                            1.,
                        );
                    }
                }
            }
        }
        frames
    }
}
