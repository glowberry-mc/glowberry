//! Entity pushing and `max_entity_cramming` for mobs, players and vehicles.
//!
//! Each living entity runs pushing and cramming in a single spatial query on
//! its own turn, after movement and section refiling. Team collision rules from
//! the level scoreboard gate both pushing and cramming counts.

use super::{Game, effects::Living};
use crate::{
    entity::{BOATS, CARTS, Slot, intersects, mob::Mob},
    vitals::DamageKind,
    world::World,
};
use glowberry_data::{
    block,
    property::{FACING, OPEN},
    tags,
};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};
use smallvec::SmallVec;

#[cfg(test)]
mod tests;

/// Standard living/boat push impulse pointing from `from` towards `to`.
pub(super) fn push_delta(from: [f64; 3], to: [f64; 3]) -> Option<[f64; 2]> {
    let dx = to[0] - from[0];
    let dz = to[2] - from[2];
    let max = dx.abs().max(dz.abs());
    if max < f64::from(0.01_f32) {
        return None;
    }
    let distance = max.sqrt();
    let scale = f64::from(0.05_f32) / (distance * distance.max(1.0));
    Some([dx * scale, dz * scale])
}

/// Minecart contact impulse pointing from `from` (the cart) towards `to`.
pub(super) fn cart_impulse(from: [f64; 3], to: [f64; 3]) -> Option<[f64; 2]> {
    let dx = to[0] - from[0];
    let dz = to[2] - from[2];
    let distance = dx.hypot(dz);
    if distance < f64::from(0.01_f32) {
        return None;
    }
    let scale = f64::from(0.05_f32) / (distance * distance.max(1.0));
    Some([dx * scale, dz * scale])
}

pub(super) fn is_climbable(world: &World, pos: [f64; 3]) -> bool {
    let feet = BlockPos::new(
        pos[0].floor() as i32,
        pos[1].floor() as i32,
        pos[2].floor() as i32,
    );
    let state = world.block(feet);
    if state == block::AIR {
        return false;
    }
    if tags::block::CLIMBABLE.contains(state.block().0) {
        return true;
    }
    if state.get(OPEN) == Some(true) && tags::block::TRAPDOORS.contains(state.block().0) {
        let below = world.block(BlockPos::new(feet.x, feet.y - 1, feet.z));
        return below.block() == block::LADDER.block() && below.get(FACING) == state.get(FACING);
    }
    false
}

fn mob_on_climbable(world: &World, mob: &Mob) -> bool {
    is_climbable(world, mob.pos) || (mob.ty.hooks.climbs_walls && mob.flags.climbing())
}

fn mob_is_sleeping(mob: &Mob) -> bool {
    mob.ty.hooks.is_sleeping.is_some_and(|f| f(mob))
}

impl Game {
    fn cramming_limit(&self) -> i32 {
        self.cramming_limit.unwrap_or_else(|| {
            self.world
                .game_rules()
                .get_int("minecraft:max_entity_cramming", 24)
        })
    }

    pub(super) fn has_passengers(&self, id: i32) -> bool {
        self.entities.links.riders(id).next().is_some()
    }

    fn entity_root_id(&self, slot: Slot) -> i32 {
        self.entities.identity(self.entities.root(slot)).0
    }

    fn player_root_id(&self, index: usize) -> i32 {
        let player = &self.players[index];
        if player.controls.vehicle == 0 {
            player.entity_id
        } else if let Some(mount) = self.entities.by_id(player.controls.vehicle) {
            self.entity_root_id(mount)
        } else {
            player.controls.vehicle
        }
    }

    pub(super) fn is_pushable_entity(&self, slot: Slot) -> bool {
        match slot.pool() {
            BOATS | CARTS => !self.entities.removed(slot),
            _ if slot.is_mob() => {
                let mob = self.entities.mob(slot);
                mob.ty.hooks.pushable
                    && mob.health > 0.0
                    && mob.death_ticks < 20
                    && !self.has_passengers(mob.id)
                    && !mob_is_sleeping(mob)
                    && !mob_on_climbable(&self.world, mob)
            }
            _ => false,
        }
    }

    pub(super) fn is_pushable_player(&self, index: usize) -> bool {
        let player = &self.players[index];
        !player.vitals.is_dead()
            && player.game_mode != GameMode::Spectator
            && player.sleep.bed.is_none()
            && !is_climbable(&self.world, player.position)
    }

    pub(super) fn entities_may_push(&self, a: Slot, b: Slot) -> bool {
        let board = self.world.board();
        if board.teams.is_empty() {
            return true;
        }
        let team_a = board.entity_team_index(self.entities.identity(a).1);
        let team_b = board.entity_team_index(self.entities.identity(b).1);
        board.allows_push(team_a, team_b)
    }

    pub(super) fn entity_player_may_push(&self, slot: Slot, player_index: usize) -> bool {
        let board = self.world.board();
        if board.teams.is_empty() {
            return true;
        }
        let team_a = board.entity_team_index(self.entities.identity(slot).1);
        let team_b = board.team_index(&self.players[player_index].name);
        board.allows_push(team_a, team_b)
    }

    /// Runs entity pushing and `max_entity_cramming` for a mob on its turn.
    pub(super) fn push_mob_entities(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if mob.death_ticks >= 20 {
            return;
        }
        let pushes = mob.ty.hooks.pushes;
        let alive = mob.health > 0.0;
        let limit = self.cramming_limit();
        if !pushes && (!alive || limit <= 0) {
            return;
        }
        let bounds = mob.bbox();
        let pos = mob.pos;
        let id = mob.id;
        let uuid = mob.uuid.as_u128();
        let board = self.world.board();
        let has_teams = !board.teams.is_empty();
        let self_team = if has_teams {
            board.entity_team_index(uuid)
        } else {
            None
        };

        // Check entity positions before reading `ty.hooks` or building hitboxes.
        // Matches `visit_sections`'s 2-block horizontal reach; y only bounds
        // from above because tall entities (such as giants) have feet well
        // below the overlap.
        let min_x = bounds.min[0] - 2.0;
        let max_x = bounds.max[0] + 2.0;
        let max_y = bounds.max[1];
        let min_z = bounds.min[2] - 2.0;
        let max_z = bounds.max[2] + 2.0;

        let mut others = SmallVec::<[Slot; 32]>::new();
        let mut players = SmallVec::<[usize; 4]>::new();
        let mut non_passengers = 0_i32;

        self.entities.visit_sections(&bounds, |other| {
            if other == slot {
                return;
            }
            let is_non_passenger = match other.pool() {
                BOATS => {
                    let b = self.entities.boat(other);
                    if b.pos[0] <= min_x
                        || b.pos[0] >= max_x
                        || b.pos[2] <= min_z
                        || b.pos[2] >= max_z
                        || b.pos[1] >= max_y
                        || b.removed
                        || !intersects(&bounds, &b.bounds())
                    {
                        return;
                    }
                    if has_teams && !board.allows_push(self_team, board.entity_team_index(b.uuid)) {
                        return;
                    }
                    b.vehicle == 0
                }
                CARTS => {
                    let c = self.entities.cart(other);
                    if c.pos[0] <= min_x
                        || c.pos[0] >= max_x
                        || c.pos[2] <= min_z
                        || c.pos[2] >= max_z
                        || c.pos[1] >= max_y
                        || c.removed
                        || !intersects(&bounds, &c.bounds())
                    {
                        return;
                    }
                    if has_teams && !board.allows_push(self_team, board.entity_team_index(c.uuid)) {
                        return;
                    }
                    c.vehicle == 0
                }
                _ if other.is_mob() => {
                    let m = self.entities.mob(other);
                    if m.pos[0] <= min_x
                        || m.pos[0] >= max_x
                        || m.pos[2] <= min_z
                        || m.pos[2] >= max_z
                        || m.pos[1] >= max_y
                        || !m.ty.hooks.pushable
                        || m.health <= 0.0
                        || m.death_ticks >= 20
                        || !intersects(&bounds, &m.bbox())
                        || self.has_passengers(m.id)
                        || mob_on_climbable(&self.world, m)
                    {
                        return;
                    }
                    if has_teams
                        && !board.allows_push(self_team, board.entity_team_index(m.uuid.as_u128()))
                    {
                        return;
                    }
                    if mob_is_sleeping(m) {
                        if m.vehicle == 0 {
                            non_passengers += 1;
                        }
                        return;
                    }
                    m.vehicle == 0
                }
                _ => return,
            };
            if is_non_passenger {
                non_passengers += 1;
            }
            if pushes {
                others.push(other);
            }
        });

        for (index, player) in self.players.iter().enumerate() {
            if player.position[0] <= min_x
                || player.position[0] >= max_x
                || player.position[2] <= min_z
                || player.position[2] >= max_z
                || player.position[1] >= max_y
                || player.vitals.is_dead()
                || player.game_mode == GameMode::Spectator
                || !intersects(&bounds, &player.hitbox())
            {
                continue;
            }
            if is_climbable(&self.world, player.position) {
                continue;
            }
            if has_teams && !board.allows_push(self_team, board.team_index(&player.name)) {
                continue;
            }
            if player.controls.vehicle == 0 {
                non_passengers += 1;
            }
            if pushes && player.sleep.bed.is_none() {
                players.push(index);
            }
        }

        if alive && limit > 0 && non_passengers >= limit && self.rng.below(4) == 0 {
            self.effect_damage(Living::Mob(slot), DamageKind::Cramming, 6.0);
        }

        if !pushes || (others.is_empty() && players.is_empty()) {
            return;
        }

        let touched = self.entities.mob(slot).ty.hooks.touched;
        for &other in others.iter().filter(|other| other.is_mob()) {
            if let Some(touched) = touched {
                touched(self, slot, Living::Mob(other));
            }
        }
        if let Some(touched) = touched {
            for &index in &players {
                touched(self, slot, Living::Player(index));
            }
        }

        let mob = self.entities.mob(slot);
        let has_riders = self.has_passengers(id);
        let in_tree = mob.vehicle != 0 || has_riders;
        // Vanilla keeps accumulating push velocity (`Motion`) on NoAI mobs
        // without moving them, so clearing NoAI launches them. Glowberry still
        // runs motion on NoAI mobs, so we keep their push velocity at zero:
        // visible positions match vanilla, while `Motion` and post-NoAI launch
        // diverge.
        let self_can_move =
            mob.health > 0.0 && !mob.no_ai && !has_riders && !mob_on_climbable(&self.world, mob);
        let root_id = if in_tree {
            self.entity_root_id(slot)
        } else {
            id
        };

        for other in others {
            if in_tree && self.entity_root_id(other) == root_id {
                continue;
            }
            match other.pool() {
                CARTS => {
                    let cart_pos = self.entities.cart(other).pos;
                    if let Some([fx, fz]) = cart_impulse(cart_pos, pos) {
                        let cart = self.entities.cart_mut(other);
                        cart.velocity[0] -= fx;
                        cart.velocity[2] -= fz;
                        cart.sync.impulse = true;
                        if self_can_move {
                            let m = self.entities.mob_mut(slot);
                            m.vel[0] += fx * 0.25;
                            m.vel[2] += fz * 0.25;
                        }
                    }
                }
                BOATS => {
                    let boat = self.entities.boat(other);
                    let (boat_id, boat_pos) = (boat.id, boat.pos);
                    if let Some([fx, fz]) = push_delta(boat_pos, pos) {
                        if !self.has_passengers(boat_id) {
                            let boat = self.entities.boat_mut(other);
                            boat.velocity[0] -= fx;
                            boat.velocity[2] -= fz;
                            boat.sync.impulse = true;
                        }
                        if self_can_move {
                            let m = self.entities.mob_mut(slot);
                            m.vel[0] += fx;
                            m.vel[2] += fz;
                        }
                    }
                }
                _ => {
                    let other_pos = self.entities.mob(other).pos;
                    if let Some([fx, fz]) = push_delta(other_pos, pos) {
                        let o = self.entities.mob_mut(other);
                        // Kept at zero on NoAI mobs; see the NoAI comment above.
                        if !o.no_ai {
                            o.vel[0] -= fx;
                            o.vel[2] -= fz;
                        }
                        if self_can_move {
                            let m = self.entities.mob_mut(slot);
                            m.vel[0] += fx;
                            m.vel[2] += fz;
                        }
                    }
                }
            }
        }

        // Players move themselves locally on the client; only update the mob's
        // server-side velocity so the client never rubber-bands.
        if self_can_move {
            for player_index in players {
                if in_tree && self.player_root_id(player_index) == root_id {
                    continue;
                }
                let p_pos = self.players[player_index].position;
                if let Some([fx, fz]) = push_delta(p_pos, pos) {
                    let m = self.entities.mob_mut(slot);
                    m.vel[0] += fx;
                    m.vel[2] += fz;
                }
            }
        }
    }

    /// Runs entity pushing and `max_entity_cramming` for a player on their turn.
    ///
    /// Never modifies the player's position or sends motion packets: the client
    /// simulates its own push locally and reports its resulting position.
    /// Sleeping players are not pushable by others, but still push and cram on
    /// their own turn.
    pub(super) fn push_player_entities(&mut self, index: usize) {
        let player = &self.players[index];
        if player.vitals.is_dead() || player.game_mode == GameMode::Spectator {
            return;
        }
        let bounds = player.hitbox();
        let pos = player.position;
        let board = self.world.board();
        let has_teams = !board.teams.is_empty();
        let self_team = if has_teams {
            board.team_index(&player.name)
        } else {
            None
        };

        let min_x = bounds.min[0] - 2.0;
        let max_x = bounds.max[0] + 2.0;
        let max_y = bounds.max[1];
        let min_z = bounds.min[2] - 2.0;
        let max_z = bounds.max[2] + 2.0;

        let mut others = SmallVec::<[Slot; 32]>::new();
        let mut non_passengers = 0_i32;

        self.entities.visit_sections(&bounds, |other| {
            let is_non_passenger = match other.pool() {
                BOATS => {
                    let b = self.entities.boat(other);
                    if b.pos[0] <= min_x
                        || b.pos[0] >= max_x
                        || b.pos[2] <= min_z
                        || b.pos[2] >= max_z
                        || b.pos[1] >= max_y
                        || b.removed
                        || !intersects(&bounds, &b.bounds())
                    {
                        return;
                    }
                    if has_teams && !board.allows_push(self_team, board.entity_team_index(b.uuid)) {
                        return;
                    }
                    b.vehicle == 0
                }
                CARTS => {
                    let c = self.entities.cart(other);
                    if c.pos[0] <= min_x
                        || c.pos[0] >= max_x
                        || c.pos[2] <= min_z
                        || c.pos[2] >= max_z
                        || c.pos[1] >= max_y
                        || c.removed
                        || !intersects(&bounds, &c.bounds())
                    {
                        return;
                    }
                    if has_teams && !board.allows_push(self_team, board.entity_team_index(c.uuid)) {
                        return;
                    }
                    c.vehicle == 0
                }
                _ if other.is_mob() => {
                    let m = self.entities.mob(other);
                    if m.pos[0] <= min_x
                        || m.pos[0] >= max_x
                        || m.pos[2] <= min_z
                        || m.pos[2] >= max_z
                        || m.pos[1] >= max_y
                        || !m.ty.hooks.pushable
                        || m.health <= 0.0
                        || m.death_ticks >= 20
                        || !intersects(&bounds, &m.bbox())
                        || self.has_passengers(m.id)
                        || mob_on_climbable(&self.world, m)
                    {
                        return;
                    }
                    if has_teams
                        && !board.allows_push(self_team, board.entity_team_index(m.uuid.as_u128()))
                    {
                        return;
                    }
                    if mob_is_sleeping(m) {
                        if m.vehicle == 0 {
                            non_passengers += 1;
                        }
                        return;
                    }
                    m.vehicle == 0
                }
                _ => return,
            };
            if is_non_passenger {
                non_passengers += 1;
            }
            others.push(other);
        });

        for (other_index, other) in self.players.iter().enumerate() {
            if other_index == index
                || other.position[0] <= min_x
                || other.position[0] >= max_x
                || other.position[2] <= min_z
                || other.position[2] >= max_z
                || other.position[1] >= max_y
                || other.vitals.is_dead()
                || other.game_mode == GameMode::Spectator
                || !intersects(&bounds, &other.hitbox())
            {
                continue;
            }
            if is_climbable(&self.world, other.position) {
                continue;
            }
            if has_teams && !board.allows_push(self_team, board.team_index(&other.name)) {
                continue;
            }
            if other.controls.vehicle == 0 {
                non_passengers += 1;
            }
        }

        if non_passengers > 0 {
            let limit = self.cramming_limit();
            if limit > 0 && non_passengers >= limit && self.rng.below(4) == 0 {
                self.effect_damage(Living::Player(index), DamageKind::Cramming, 6.0);
            }
        }

        if others.is_empty() {
            return;
        }
        for &other in others.iter().filter(|other| other.is_mob()) {
            if let Some(touched) = self.entities.mob(other).ty.hooks.touched {
                touched(self, other, Living::Player(index));
            }
        }
        let root_id = self.player_root_id(index);
        for other in others {
            if self.entity_root_id(other) == root_id {
                continue;
            }
            match other.pool() {
                CARTS => {
                    let cart_pos = self.entities.cart(other).pos;
                    if let Some([fx, fz]) = cart_impulse(cart_pos, pos) {
                        let cart = self.entities.cart_mut(other);
                        cart.velocity[0] -= fx;
                        cart.velocity[2] -= fz;
                        cart.sync.impulse = true;
                    }
                }
                BOATS => {
                    let boat = self.entities.boat(other);
                    let (boat_id, boat_pos) = (boat.id, boat.pos);
                    if !self.has_passengers(boat_id)
                        && let Some([fx, fz]) = push_delta(boat_pos, pos)
                    {
                        let boat = self.entities.boat_mut(other);
                        boat.velocity[0] -= fx;
                        boat.velocity[2] -= fz;
                        boat.sync.impulse = true;
                    }
                }
                _ => {
                    let other_pos = self.entities.mob(other).pos;
                    if let Some([fx, fz]) = push_delta(other_pos, pos) {
                        let o = self.entities.mob_mut(other);
                        // Kept at zero on NoAI mobs; see `push_mob_entities`.
                        if !o.no_ai {
                            o.vel[0] -= fx;
                            o.vel[2] -= fz;
                        }
                    }
                }
            }
        }
    }
}
