//! A shell stays on its support even while its lid pushes other bodies away.
use super::*;
use crate::{
    block::{DirectionExt, Support, relative},
    entity::{
        intersects,
        mob::{
            block_at,
            vanilla::shulker::{self, FACES, face},
        },
    },
};
use glowberry_anvil::Difficulty;
use glowberry_data::game_event;

fn can_attach(game: &Game, at: BlockPos, side: u8) -> bool {
    let support = FACES[usize::from(side)];
    let out = support.opposite();
    game.world.block(at).data().is_air()
        && game
            .rules
            .face_supports(game.world.block(relative(at, support)), out, Support::Full)
        && game
            .world
            .block(relative(at, out))
            .data()
            .collision
            .boxes()
            .is_empty()
}

fn attach(game: &Game, at: BlockPos) -> Option<u8> {
    (0..6).find(|&d| can_attach(game, at, d))
}

fn relocate(game: &mut Game, slot: Slot) -> bool {
    let mob = game.entities.mob(slot);
    if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
        return false;
    }
    let (before, id, loud) = (mob.pos, mob.id, !mob.flags.silent());
    let origin = block_at(before);
    for _ in 0..5 {
        let mut offset = || game.rng.between(-8, 8) as i32;
        let at = BlockPos::new(
            origin.x + offset(),
            origin.y + offset(),
            origin.z + offset(),
        );
        if at.y <= game.world.min_y()
            || at.y > game.world.max_y()
            || !game.world.border().contains(at)
            || !game.world.has_entity_chunk(ChunkPos::of_block(at))
        {
            continue;
        }
        let Some(side) = attach(game, at) else {
            continue;
        };
        let min = [at.x, at.y, at.z].map(f64::from);
        let body = Aabb {
            min,
            max: min.map(|v| v + 1.),
        };
        if game
            .world
            .solid_bodies
            .iter()
            .any(|other| other.id != id && intersects(&other.bounds, &body))
        {
            continue;
        }
        let mob = game.entities.mob_mut(slot);
        mob.pos = shulker::snap(min);
        shulker::attach(mob, side);
        // The lid snaps shut now. The interrupted goal reports its close
        // two turns later, at the new support.
        mob.goal_target = 0;
        if mob.state[1] != 0 {
            shulker::peek(mob, 0);
            mob.state[4] = 2;
        }
        game.entities.refile(slot, before);
        game.world.set_solid(id, Some(body));
        if loud {
            game.entity_sound_from("minecraft:entity.shulker.teleport", before, 1., 1., 5);
        }
        let from = crate::world::vibrations::centre(origin);
        game.mob_event(slot, glowberry_data::game_event::TELEPORT, from);
        return true;
    }
    false
}

fn target(game: &Game, slot: Slot) -> Option<(i32, u128, [f64; 3])> {
    let mob = game.entities.mob(slot);
    let axis = face(mob).step();
    if let Some(&(attacker, when)) = game.entities.attackers.get(&mob.id)
        && mob.ticks.wrapping_sub(when) <= 100
        && let Some(other) = game.entities.by_id(attacker).filter(|s| s.is_mob())
        && other != slot
    {
        let enemy = game.entities.mob(other);
        if enemy.health > 0. && distance_squared(enemy.pos, mob.pos) < 400. {
            return Some((attacker, enemy.uuid.as_u128(), enemy.pos));
        }
    }
    game.players
        .iter()
        .filter(|p| hostile::attackable(p))
        .filter(|p| {
            let range = if mob.goal_target == p.entity_id {
                20.
            } else {
                if (0..3).any(|i| axis[i] != 0 && (p.position[i] - mob.pos[i]).abs() > 4.5) {
                    return false;
                }
                hostile::visible_range(p, mob.follow_range(), mob.type_id)
            };
            distance_squared(p.position, mob.pos) <= range * range
                && hostile::sees(mob, p.actor().eye_position(), &game.world)
        })
        .min_by(|a, b| {
            distance_squared(a.position, mob.pos).total_cmp(&distance_squared(b.position, mob.pos))
        })
        .map(|p| (p.entity_id, p.uuid.as_u128(), p.position))
}

pub(crate) fn watch(game: &mut Game, slot: Slot, _: Option<Target>) -> Option<Target> {
    let mob = game.entities.mob(slot);
    if mob.no_ai || mob.health <= 0. {
        return None;
    }
    let previous = mob.goal_target;
    let closing = mob.state[1] == 0 && mob.state[4] != 0;
    let prey = if !closing
        && game.world.difficulty() != Difficulty::Peaceful
        && (previous != 0 || mob.goal_update() && game.rng.below(5) == 0)
    {
        target(game, slot)
    } else {
        None
    };
    let mob = game.entities.mob_mut(slot);
    let (pos, loud) = (mob.pos, !mob.flags.silent());
    let mut sound = None;
    let mut event = None;
    if let Some((id, uuid, to)) = prey {
        if previous != id {
            shulker::peek(mob, 100);
            event = Some(game_event::CONTAINER_OPEN);
            sound = Some("minecraft:entity.shulker.open");
            mob.goal_target = id;
            mob.state[4] = 20;
        }
        mob.head_yaw = (pos[0] - to[0]).atan2(to[2] - pos[2]).to_degrees() as f32;
        mob.state[4] = mob.state[4].saturating_sub(1);
        if mob.state[4] == 0 {
            mob.state[4] = 20 + 10 * game.rng.below(10) as u8;
            let body = mob.bbox();
            let from = std::array::from_fn(|i| (body.min[i] + body.max[i]) * 0.5);
            let owner = (mob.id, mob.uuid.as_u128());
            let axis = shulker::side(mob) / 2;
            game.fire_guided(owner, from, uuid, axis);
            sound = Some("minecraft:entity.shulker.shoot");
        }
    } else if previous != 0 || mob.state[4] == 1 {
        mob.goal_target = 0;
        mob.state[4] = 0;
        shulker::peek(mob, 0);
        event = Some(game_event::CONTAINER_CLOSE);
        sound = Some("minecraft:entity.shulker.close");
    } else if mob.state[4] != 0 {
        mob.state[4] -= 1;
    } else if mob.goal_update() && game.rng.below(40) == 0 {
        shulker::peek(mob, 30);
        event = Some(game_event::CONTAINER_OPEN);
        mob.state[4] = 20 + 20 * game.rng.below(3) as u8;
        sound = Some("minecraft:entity.shulker.open");
    }
    if let Some(event) = event {
        game.mob_event(slot, event, pos);
    }
    if loud && let Some(sound) = sound {
        game.entity_sound_from(sound, pos, 1., 1., 5);
    }
    None
}

pub(crate) fn settle(game: &mut Game, slot: Slot) {
    let mob = game.entities.mob_mut(slot);
    let id = mob.id;
    mob.vel = [0.; 3];
    mob.on_ground = false;
    if !mob.no_ai {
        mob.pitch = 0.;
    }
    if mob.health <= 0. {
        game.world.set_solid(id, None);
        return;
    }
    if mob.vehicle != 0 {
        shulker::attach(mob, 0);
    } else {
        let before = mob.pos;
        let pos = shulker::snap(before);
        let at = block_at(pos);
        let side = shulker::side(mob);
        if before != pos {
            mob.pos = pos;
            game.entities.refile(slot, before);
        }
        if !can_attach(game, at, side) {
            if let Some(new) = attach(game, at) {
                let mob = game.entities.mob_mut(slot);
                shulker::attach(mob, new);
            } else {
                relocate(game, slot);
            }
        }
    }
    let mob = game.entities.mob_mut(slot);
    let growth = shulker::animate(mob);
    let body = mob.bbox();
    if growth > 0. {
        let delta = face(mob).opposite().step().map(|d| f64::from(d) * growth);
        let mut area = body;
        for (i, d) in delta.into_iter().enumerate() {
            if d > 0. {
                area.min[i] = body.max[i] - d;
            }
            if d < 0. {
                area.max[i] = body.min[i] - d;
            }
        }
        let root = game.entities.root(slot);
        game.entities.displace(&area, |entities, other, bounds| {
            if other.pool() == crate::entity::CLOUDS
                || entities.is_guided(other)
                || other.pool() == crate::entity::ARROWS && entities.arrow(other).kind.returning()
                || other.is_mob() && entities.mob(other).ty.hooks.anchored.is_some()
                || entities.root(other) == root
            {
                return None;
            }
            Some(physics::collide(&game.world, bounds, delta).delta)
        });
        for player in &mut game.players {
            if player.game_mode == GameMode::Spectator
                || !intersects(&area, &player.hitbox())
                || player.controls.vehicle != 0
                    && game
                        .entities
                        .by_id(player.controls.vehicle)
                        .is_some_and(|seat| game.entities.root(seat) == root)
            {
                continue;
            }
            let moved = physics::collide(&game.world, &player.hitbox(), delta).delta;
            if moved != [0.; 3] {
                player.send_teleport(moved, [0.; 2], 0x1ff);
                for (coord, d) in player.position.iter_mut().zip(moved) {
                    *coord += d;
                }
                player.moved = true;
            }
        }
    }
    game.world.set_solid(id, Some(body));
}

impl Game {
    pub(crate) fn hurt_shell(
        &mut self,
        slot: Slot,
        amount: f32,
        source: &'static str,
        attack: HitSource,
        looting: u8,
        bypass: bool,
    ) -> bool {
        if !self.hurt_mob_from(slot, amount, source, attack, looting, bypass) {
            return false;
        }
        let mob = self.entities.mob(slot);
        if mob.health <= 0. {
            self.world.set_solid(mob.id, None);
            return true;
        }
        if mob.health < mob.max_health() * 0.5 && self.rng.below(4) == 0 {
            relocate(self, slot);
            return true;
        }
        if mob.state[1] == 0
            || !attack
                .direct
                .and_then(|id| self.entities.by_id(id))
                .is_some_and(|s| self.entities.is_guided(s))
        {
            return true;
        }
        let (at, colour, kind) = (mob.pos, mob.state[2], mob.type_id);
        let body = mob.bbox();
        if !relocate(self, slot) {
            return true;
        }
        let area = Aabb {
            min: body.min.map(|v| v - 8.),
            max: body.max.map(|v| v + 8.),
        };
        let mut neighbours = 0;
        self.entities.visit_sections(&area, |other| {
            if other != slot && other.is_mob() {
                let mob = self.entities.mob(other);
                if mob.type_id == kind && mob.health > 0. && intersects(&area, &mob.bbox()) {
                    neighbours += 1;
                }
            }
        });
        if self.rng.below(5) >= neighbours {
            let ty = self.world.mob_registry().get(kind).unwrap();
            let child = self.spawn_from_id(ty, at, 0.);
            self.entities.mob_mut(child).state[2] = colour;
        }
        true
    }
}

#[cfg(test)]
mod tests;
