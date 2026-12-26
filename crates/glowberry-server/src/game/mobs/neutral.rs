//! Shared neutral-mob anger, forgiveness and `universal_anger` state machine.
//!
//! Each neutral mob configures its specifics through [`MobHooks::neutral`]:
//! - `angry_at = Some(uuid)` targets only that player (even when
//!   `universal_anger` is enabled) and is forgiven when that player switches
//!   to Creative/Spectator or dies with `forgive_dead_players` enabled.
//! - `angry_at = None` with `anger_end_time > now` represents universal anger:
//!   any nearby attackable player is eligible, and the first player acquired
//!   by a target scan binds `angry_at` to that player.

use glowberry_anvil::Difficulty;

use super::{Game, Mob, Player, Slot, distance_squared, hostile};
use crate::entity::mob::{self as stored, NeutralAnger, PendingAnger};

/// Computes the expiry tick for a fresh or renewed persistent anger window
/// (20 to 39 seconds, i.e. 400 to 780 ticks).
pub(super) fn anger_expiry(now: i64, rng: &mut crate::rng::Rng) -> i64 {
    now.saturating_add(rng.between(400, 780))
}

/// Whether `mob` is currently angry at `player` under its neutral spec.
pub(super) fn is_angry_at(
    mob: &Mob,
    spec: NeutralAnger,
    player: &Player,
    now: i64,
    universal: bool,
) -> bool {
    if !hostile::attackable(player)
        || spec.can_anger.is_some_and(|f| !f(mob))
        || spec.may_anger_at.is_some_and(|f| !f(mob, player.uuid))
    {
        return false;
    }
    let Some(state) = stored::anger(mob) else {
        return false;
    };
    if state.until <= now {
        return false;
    }
    match state.target {
        Some(who) => who == player.uuid.as_u128(),
        None => universal,
    }
}

/// Binds universal anger (`angry_at = None`) on `mob` to `uuid` and refreshes
/// the expiry.
pub(super) fn bind_target(mob: &mut Mob, uuid: u128, now: i64, rng: &mut crate::rng::Rng) {
    let Some(spec) = mob.ty.hooks.neutral else {
        return;
    };
    let Some(state) = stored::anger(mob) else {
        return;
    };
    if state.target.is_some() {
        return;
    }
    let until = anger_expiry(now, rng);
    stored::set_anger(mob, Some(uuid), until);
    if spec.sync_metadata {
        mob.sync.dirty = true;
    }
}

/// Points `mob` at the player with entity id `id`, dropping its route unless
/// its spec keeps it.
fn take_target(mob: &mut Mob, spec: NeutralAnger, id: i32) {
    if mob.goal_target != id {
        mob.goal_target = id;
        if !spec.keeps_route {
            mob.reset_navigation();
        }
    }
}

impl Game {
    /// Clears persistent anger, runs any type-specific cleanup and drops a
    /// player `goal_target`.
    pub(super) fn clear_neutral_anger(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let Some(spec) = mob.ty.hooks.neutral else {
            return;
        };
        let mob_id = mob.id;
        let target_id = mob.goal_target;
        self.entities.neutral_pending.remove(&mob_id);
        let targeting_player =
            target_id != 0 && self.players.iter().any(|p| p.entity_id == target_id);
        let mob = self.entities.mob_mut(slot);
        stored::clear_anger(mob);
        if let Some(clear) = spec.on_clear {
            clear(mob);
        }
        if targeting_player {
            mob.goal_target = 0;
        }
        if spec.sync_metadata {
            mob.sync.dirty = true;
        }
    }

    /// Records a player provocation so persistent anger activates on the mob's
    /// next goal update rather than at the hit itself.
    pub(super) fn queue_neutral_anger(&mut self, slot: Slot, player: usize) -> bool {
        let mob = self.entities.mob(slot);
        let Some(spec) = mob.ty.hooks.neutral else {
            return false;
        };
        let attacker = &self.players[player];
        if mob.no_ai
            || mob.health <= 0.0
            || !hostile::attackable(attacker)
            || spec.can_anger.is_some_and(|f| !f(mob))
            || spec.may_anger_at.is_some_and(|f| !f(mob, attacker.uuid))
        {
            return false;
        }
        let mob_id = mob.id;
        let hit = attacker.uuid.as_u128();
        let pending = &mut self.entities.neutral_pending;
        let next = match pending.get(&mob_id).copied() {
            Some(PendingAnger::Alert(alert) | PendingAnger::Both { alert, .. }) => {
                PendingAnger::Both { hit, alert }
            }
            _ => PendingAnger::Hit(hit),
        };
        pending.insert(mob_id, next);
        true
    }

    /// Whether `mob` is already occupied with persistent anger or a player
    /// target, so a pack alert must leave it alone. Non-player goal targets
    /// (such as a breeding partner) do not block alerts.
    pub(super) fn neutral_mate_busy(&self, mob: &Mob) -> bool {
        stored::anger(mob).is_some()
            || (mob.goal_target != 0 && self.players.iter().any(|p| p.entity_id == mob.goal_target))
    }

    /// Alerts a pack mate against `player`. Under `universal_anger`, starts
    /// unbound anger immediately without setting a target so rebind scans begin
    /// on the mate's next goal update. Otherwise sets `goal_target` at the
    /// alert (unless passive on Peaceful) and schedules bound anger activation
    /// on the mate's own next tick, regardless of goal-update parity.
    pub(super) fn alert_neutral_mate(&mut self, slot: Slot, player: usize) -> bool {
        if self
            .world
            .game_rules()
            .get_bool("minecraft:universal_anger", false)
        {
            return self.start_neutral_anger(slot, player);
        }
        self.queue_neutral_target(slot, player)
    }

    /// A known target, including the player breaking a hive, binds on the
    /// mob's next turn even if universal anger is enabled in the meantime.
    pub(super) fn queue_neutral_target(&mut self, slot: Slot, player: usize) -> bool {
        let mob = self.entities.mob(slot);
        let Some(spec) = mob.ty.hooks.neutral else {
            return false;
        };
        let attacker = &self.players[player];
        if mob.no_ai
            || mob.health <= 0.0
            || !hostile::attackable(attacker)
            || spec.can_anger.is_some_and(|f| !f(mob))
            || spec.may_anger_at.is_some_and(|f| !f(mob, attacker.uuid))
        {
            return false;
        }
        let mob_id = mob.id;
        let alert = attacker.uuid.as_u128();
        let attacker_id = attacker.entity_id;
        if !(spec.peaceful_passive && self.world.difficulty() == Difficulty::Peaceful) {
            take_target(self.entities.mob_mut(slot), spec, attacker_id);
        }
        let pending = &mut self.entities.neutral_pending;
        let next = match pending.get(&mob_id).copied() {
            Some(PendingAnger::Hit(hit) | PendingAnger::Both { hit, .. }) => {
                PendingAnger::Both { hit, alert }
            }
            _ => PendingAnger::Alert(alert),
        };
        pending.insert(mob_id, next);
        true
    }

    /// Whether universal anger activated on this tick, delaying the first
    /// rebind scan until the next goal update.
    pub(super) fn neutral_scan_delayed(&self, mob_id: i32, now: i64) -> bool {
        self.entities.neutral_pending.get(&mob_id) == Some(&PendingAnger::Activated(now))
    }

    /// Starts anger against `player` immediately (used on goal-update
    /// activation and non-hit provocations such as hive disturbance).
    /// Returns whether anger was applied.
    pub(super) fn start_neutral_anger(&mut self, slot: Slot, player: usize) -> bool {
        let universal = self
            .world
            .game_rules()
            .get_bool("minecraft:universal_anger", false);
        self.activate_neutral_anger(slot, player, universal)
    }

    fn activate_neutral_anger(&mut self, slot: Slot, player: usize, universal: bool) -> bool {
        let mob = self.entities.mob(slot);
        let Some(spec) = mob.ty.hooks.neutral else {
            return false;
        };
        let attacker = &self.players[player];
        if mob.no_ai
            || mob.health <= 0.0
            || !hostile::attackable(attacker)
            || spec.can_anger.is_some_and(|f| !f(mob))
            || spec.may_anger_at.is_some_and(|f| !f(mob, attacker.uuid))
        {
            return false;
        }
        let mob_id = mob.id;
        let now = self.world.game_time();
        let until = anger_expiry(now, &mut self.rng);
        let target = (!universal).then(|| attacker.uuid.as_u128());
        let mob = self.entities.mob_mut(slot);
        stored::set_anger(mob, target, until);
        if target.is_none() {
            mob.goal_target = 0;
            if let Some(clear) = spec.on_clear {
                clear(mob);
            }
            self.entities
                .neutral_pending
                .insert(mob_id, PendingAnger::Activated(now));
        } else {
            self.entities.neutral_pending.remove(&mob_id);
        }
        let mob = self.entities.mob_mut(slot);
        if spec.sync_metadata {
            mob.sync.dirty = true;
        }
        if let Some(on_activate) = spec.on_activate {
            on_activate(self, slot, player);
        }
        true
    }

    /// Binds anger to the player a pack mate raised the alarm about, or lets go
    /// of the target the alert set if that player is gone or can't be attacked.
    fn answer_pack_alert(&mut self, slot: Slot, alert: u128) {
        let index = self.players.iter().position(|p| p.uuid.as_u128() == alert);
        let id = index.map(|index| self.players[index].entity_id);
        if index.is_some_and(|index| self.activate_neutral_anger(slot, index, false)) {
            return;
        }
        let mob = self.entities.mob_mut(slot);
        let stale = match id {
            Some(id) => mob.goal_target == id,
            None => mob.goal_target != 0 && stored::anger(mob).is_none(),
        };
        if stale {
            mob.goal_target = 0;
        }
    }

    /// Sets `goal_target` immediately when non-universal anger activates, so
    /// pack mates alerted by a hit target on the activation tick even if they
    /// already ticked earlier in the same game tick.
    pub(crate) fn target_player_on_activate(&mut self, slot: Slot, index: usize) {
        self.acquire_on_activate(slot, index);
    }

    /// Does the work of `target_player_on_activate`. Returns whether the mob
    /// now targets the player.
    pub(super) fn acquire_on_activate(&mut self, slot: Slot, index: usize) -> bool {
        let mob = self.entities.mob(slot);
        let Some(spec) = mob.ty.hooks.neutral else {
            return false;
        };
        if spec.peaceful_passive && self.world.difficulty() == Difficulty::Peaceful {
            return false;
        }
        let player = &self.players[index];
        let range = mob.follow_range();
        let acquired = stored::anger(mob).is_some_and(|state| state.target.is_some())
            && distance_squared(mob.pos, player.position) <= range * range;
        if acquired {
            let id = player.entity_id;
            take_target(self.entities.mob_mut(slot), spec, id);
        }
        acquired
    }

    /// Sets or renews anger at a specific player (used by non-hit triggers such
    /// as an enderman stare).
    pub(super) fn anger_at_player(&mut self, slot: Slot, player: usize) {
        let mob = self.entities.mob(slot);
        let Some(spec) = mob.ty.hooks.neutral else {
            return;
        };
        let uuid = self.players[player].uuid.as_u128();
        let until = anger_expiry(self.world.game_time(), &mut self.rng);
        let mob = self.entities.mob_mut(slot);
        if stored::anger(mob).is_some_and(|state| state.target == Some(uuid)) {
            stored::renew_anger(mob, until);
        } else {
            stored::set_anger(mob, Some(uuid), until);
        }
        if spec.sync_metadata {
            mob.sync.dirty = true;
        }
    }

    /// Binds universal anger (`angry_at = None`) to the player just acquired by
    /// a target scan and refreshes the expiry.
    pub(super) fn bind_neutral_target(&mut self, slot: Slot, player: usize) {
        let uuid = self.players[player].uuid.as_u128();
        let now = self.world.game_time();
        bind_target(self.entities.mob_mut(slot), uuid, now, &mut self.rng);
    }

    /// Advances persistent anger for any neutral mob: activates queued hit
    /// provocations on the mob's goal update, expires old anger, forgives
    /// creative/spectator targets and dead targets (under
    /// `forgive_dead_players`), and renews expiry while actively targeting its
    /// bound anger target.
    pub(super) fn tick_neutral_anger(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let Some(spec) = mob.ty.hooks.neutral else {
            return;
        };
        let mob_id = mob.id;
        let now = self.world.game_time();
        match self.entities.neutral_pending.get(&mob_id).copied() {
            Some(
                PendingAnger::Hit(attacker_uuid)
                | PendingAnger::Both {
                    hit: attacker_uuid, ..
                },
            ) if mob.goal_update() => {
                let pending = self.entities.neutral_pending.remove(&mob_id);
                let mut angered = false;
                if let Some(index) = self
                    .players
                    .iter()
                    .position(|p| p.uuid.as_u128() == attacker_uuid)
                {
                    let attacker = &self.players[index];
                    let mob = self.entities.mob(slot);
                    let may_alert = hostile::attackable(attacker)
                        && spec.may_anger_at.is_none_or(|f| f(mob, attacker.uuid));
                    angered = self.start_neutral_anger(slot, index);
                    if may_alert && let Some(alert_pack) = spec.alert_pack {
                        alert_pack(self, slot, index);
                    }
                }
                // Whoever hit it may have gone. The pack's alert still stands.
                if !angered && let Some(PendingAnger::Both { alert, .. }) = pending {
                    self.answer_pack_alert(slot, alert);
                }
            }
            Some(
                PendingAnger::Alert(attacker_uuid)
                | PendingAnger::Both {
                    alert: attacker_uuid,
                    ..
                },
            ) => {
                let pending = self.entities.neutral_pending.remove(&mob_id);
                self.answer_pack_alert(slot, attacker_uuid);
                if let Some(PendingAnger::Both { hit, .. }) = pending {
                    self.entities
                        .neutral_pending
                        .insert(mob_id, PendingAnger::Hit(hit));
                }
            }
            Some(PendingAnger::Activated(at)) if at != now => {
                self.entities.neutral_pending.remove(&mob_id);
            }
            _ => {}
        }
        let mob = self.entities.mob(slot);
        let Some(state) = stored::anger(mob) else {
            return;
        };
        let forgive_dead = self
            .world
            .game_rules()
            .get_bool("minecraft:forgive_dead_players", true);
        let peaceful_clear =
            mob.ty.hostile.is_some() && self.world.difficulty() == Difficulty::Peaceful;
        let forgiven = peaceful_clear
            || spec.can_anger.is_some_and(|f| !f(mob))
            || state.target.is_some_and(|who| {
                self.players
                    .iter()
                    .find(|p| p.uuid.as_u128() == who)
                    .is_some_and(|p| {
                        if p.vitals.is_dead() {
                            forgive_dead
                        } else {
                            !hostile::attackable(p)
                        }
                    })
            });
        let held = mob.goal_target != 0
            && self
                .players
                .iter()
                .find(|p| p.entity_id == mob.goal_target)
                .is_some_and(|p| {
                    hostile::attackable(p) && state.target.is_none_or(|who| who == p.uuid.as_u128())
                });
        if (state.until <= now && !held) || forgiven {
            self.clear_neutral_anger(slot);
            return;
        }
        if held && state.target.is_some() {
            let until = anger_expiry(now, &mut self.rng);
            stored::renew_anger(self.entities.mob_mut(slot), until);
        }
    }

    /// Read-only nearest player matching `mob`'s neutral anger within `range`.
    pub(super) fn find_neutral_player(&self, mob: &Mob, range: f64) -> Option<usize> {
        let spec = mob.ty.hooks.neutral?;
        if spec.peaceful_passive && self.world.difficulty() == Difficulty::Peaceful {
            return None;
        }
        let state = stored::anger(mob)?;
        let now = self.world.game_time();
        let universal = self
            .world
            .game_rules()
            .get_bool("minecraft:universal_anger", false);
        if state.until <= now || spec.can_anger.is_some_and(|f| !f(mob)) {
            return None;
        }
        let max_sq = range * range;
        match state.target {
            Some(who) => self.players.iter().position(|p| {
                p.uuid.as_u128() == who
                    && is_angry_at(mob, spec, p, now, universal)
                    && distance_squared(mob.pos, p.position) <= max_sq
            }),
            None if universal => self
                .players
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    is_angry_at(mob, spec, p, now, universal)
                        && distance_squared(mob.pos, p.position) <= max_sq
                })
                .min_by(|(_, a), (_, b)| {
                    distance_squared(mob.pos, a.position)
                        .total_cmp(&distance_squared(mob.pos, b.position))
                })
                .map(|(i, _)| i),
            None => None,
        }
    }

    /// Keeps or acquires a player target under `mob`'s neutral anger, binding
    /// `angry_at` when a fresh player is acquired during universal anger.
    pub(super) fn neutral_player_target(&mut self, slot: Slot, range: f64) -> Option<usize> {
        let mob = self.entities.mob(slot);
        let spec = mob.ty.hooks.neutral?;
        if spec.peaceful_passive && self.world.difficulty() == Difficulty::Peaceful {
            return None;
        }
        let now = self.world.game_time();
        let universal = self
            .world
            .game_rules()
            .get_bool("minecraft:universal_anger", false);
        if mob.goal_target != 0
            && let Some(index) = self.players.iter().position(|p| {
                p.entity_id == mob.goal_target
                    && is_angry_at(mob, spec, p, now, universal)
                    && distance_squared(mob.pos, p.position) <= range * range
            })
        {
            return Some(index);
        }
        let state = stored::anger(mob)?;
        // Universal anger (`angry_at = None`) starts scanning one goal update
        // after activation, rolling 1-in-5 per 2-tick goal update.
        if state.target.is_none()
            && (!mob.goal_update()
                || self.neutral_scan_delayed(mob.id, now)
                || self.rng.below(5) != 0)
        {
            let id = mob.goal_target;
            if id != 0 && self.players.iter().any(|p| p.entity_id == id) {
                self.entities.mob_mut(slot).goal_target = 0;
            }
            return None;
        }
        let mob = self.entities.mob(slot);
        let found = self.find_neutral_player(mob, range);
        if let Some(index) = found {
            let id = self.players[index].entity_id;
            take_target(self.entities.mob_mut(slot), spec, id);
            self.bind_neutral_target(slot, index);
        } else {
            let id = self.entities.mob(slot).goal_target;
            if id != 0 && self.players.iter().any(|p| p.entity_id == id) {
                self.entities.mob_mut(slot).goal_target = 0;
            }
        }
        found
    }
}
