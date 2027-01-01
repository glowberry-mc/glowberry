//! How piglins and hoglins act together: who joins a fight, who runs from it
//! and what follows a hunt. Built to `tools/mob-probe/piglins.txt`.
use glowberry_data::{Aabb, tags};
use glowberry_features::random::{Lcg, Random};
use glowberry_protocol::item::ItemStack;
use smallvec::SmallVec;

use super::{
    Game, Mob, Player, Pursuit, Slot, Target, distance_squared,
    hostile::{attackable, mob_eyes, sees},
    nether::{item_has_tag, piglin_may_target},
};
use crate::{
    entity::{
        Entities,
        mob::{
            MobSound, block_at,
            company::{
                ANGRY_WITH_ALL, Cause, Dread, FEAST, HUNTED, Mood, changes_voice, flees, mood,
                set_covets, set_mood,
            },
            nether::{
                ADMIRE_DISABLED, ADMIRES, ANGRY_AT, BRUTE, HOGLIN, INGOT, PIGLIN, ZOGLIN,
                ZOMBIFIED, forget, memory, remember, store_loved_item, tick_memory,
            },
        },
        saved::{read_uuid, uuid_words},
    },
    game::effects::Living,
};

pub(super) const SIGHT: f64 = 16.;
/// How near something dead has to come before a piglin runs from it.
const DREAD: f64 = 6.;
const ANGER: i64 = 600;

type Band = SmallVec<[Slot; 8]>;

pub(super) fn is_kin(mob: &Mob) -> bool {
    matches!(mob.type_id.name(), PIGLIN | BRUTE)
}

pub(super) fn is_social(mob: &Mob) -> bool {
    mob.ty.hooks.social
}

/// Whether one of them has reason to go after another mob.
pub(super) fn resents(mob: &Mob, prey: &Mob) -> bool {
    if mob.type_id.name() == HOGLIN {
        // The young have their parent in mind when they aren't fighting.
        return mob.goal_target == prey.id && prey.type_id != mob.type_id;
    }
    mob.age >= 0 && is_nemesis(prey)
        || memory(mob, ANGRY_AT).and_then(|entry| read_uuid(entry, "value"))
            == Some(prey.uuid.as_u128())
}

fn is_nemesis(mob: &Mob) -> bool {
    matches!(
        mob.type_id.name(),
        "minecraft:wither_skeleton" | "minecraft:wither"
    )
}

fn is_grown_kin(mob: &Mob) -> bool {
    is_kin(mob) && mob.age >= 0 && !mob.no_ai
}

fn can_hunt(mob: &Mob) -> bool {
    mob.type_id.name() == PIGLIN && mob.age >= 0 && mob.state[2] & 2 == 0
}

fn hunts(mob: &Mob) -> bool {
    can_hunt(mob) && memory(mob, HUNTED).is_none()
}

fn huntable(mob: &Mob) -> bool {
    mob.type_id.name() == HOGLIN && mob.age >= 0 && mob.state[2] & 2 == 0
}

/// Whether this is the tick of the second on which it has a look around.
pub(super) fn looks(mob: &Mob) -> bool {
    mob.ticks.wrapping_add(mob.id as u32).is_multiple_of(20)
}

impl Game {
    /// The living mobs within one's follow range that `wanted` picks.
    fn around(&self, slot: Slot, wanted: impl Fn(&Mob) -> bool) -> Band {
        let mob = self.entities.mob(slot);
        let reach = mob.follow_range();
        let area = Aabb {
            min: mob.pos.map(|at| at - reach),
            max: mob.pos.map(|at| at + reach),
        };
        let mut band = Band::new();
        self.entities.visit_sections(&area, |other| {
            if !Entities::is_mob(other) || other == slot {
                return;
            }
            let there = self.entities.mob(other);
            if wanted(there)
                && there.health > 0.
                && distance_squared(mob.pos, there.pos) <= reach * reach
            {
                band.push(other);
            }
        });
        band
    }

    /// The same, but only those it can see.
    fn in_sight(&self, slot: Slot, wanted: impl Fn(&Mob) -> bool) -> Band {
        let mob = self.entities.mob(slot);
        self.around(slot, |other| {
            wanted(other) && sees(mob, mob_eyes(other), &self.world)
        })
    }

    fn grown_kin(&self, slot: Slot) -> Band {
        self.in_sight(slot, is_grown_kin)
    }

    fn grown_hoglins(&self, slot: Slot) -> Band {
        self.in_sight(slot, |other| {
            other.type_id.name() == HOGLIN && other.age >= 0
        })
    }

    /// Runs its mood down and has a look around once a second. Something to
    /// run from comes before any fight.
    pub(super) fn company_goal(&mut self, slot: Slot, mut looks: bool) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if !is_social(mob) {
            return None;
        }
        tick_memory(mob, HUNTED);
        tick_memory(mob, ANGRY_WITH_ALL);
        if mob.goal_target != 0 && matches!(mood(mob), Some(Mood::Feasting { .. })) {
            set_mood(mob, None);
        }
        if let Some(mood) = mob.data_mut::<Mood>() {
            let (Mood::Fleeing(Dread { ticks, .. }) | Mood::Feasting { ticks, .. }) = mood;
            *ticks -= 1;
            if *ticks == 0 {
                set_mood(mob, None);
                looks = true;
            }
        }
        // Gold takes its mind off everything else, for that tick.
        match memory(mob, ADMIRES).and_then(|entry| entry.long("ttl")) {
            Some(120) => looks = false,
            Some(119) => looks = true,
            _ => {}
        }
        if looks && mob.type_id.name() != HOGLIN {
            self.look_around(slot);
        }
        let mob = self.entities.mob(slot);
        let Some(&Mood::Fleeing(Dread { from, .. })) = mood(mob) else {
            return None;
        };
        let stay = Target {
            feet: mob.pos,
            eyes: None,
            pursuit: None,
        };
        let Some(at) = self.entity_position(from) else {
            set_mood(self.entities.mob_mut(slot), None);
            return Some(stay);
        };
        Some(if distance_squared(mob.pos, at) < SIGHT * SIGHT {
            super::companions::flee(mob.pos, at, 1.)
        } else {
            stay
        })
    }

    fn entity_position(&self, id: i32) -> Option<[f64; 3]> {
        match self.players.iter().find(|player| player.entity_id == id) {
            Some(player) => Some(player.position),
            None => self
                .entities
                .by_id(id)
                .map(|slot| self.entities.identity(slot).2),
        }
    }

    fn look_around(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let (pos, child, id) = (mob.pos, mob.age < 0, mob.id);
        let brute = mob.type_id.name() == BRUTE;
        let nearest = |game: &Self, band: &[Slot]| {
            band.iter()
                .map(|&other| {
                    let other = game.entities.mob(other);
                    (distance_squared(pos, other.pos), other.id)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let dreads = |other: &Mob| {
            matches!(other.type_id.name(), ZOMBIFIED | ZOGLIN) || child && is_nemesis(other)
        };
        if let Some(&Mood::Fleeing(dread)) = mood(mob) {
            let over = match dread.cause {
                Cause::Dead => self.in_sight(slot, dreads).is_empty(),
                Cause::Odds => !self.outnumbered(slot),
                Cause::Blow => false,
            };
            if over {
                set_mood(self.entities.mob_mut(slot), None);
            }
            return;
        }
        if !brute {
            let dead = self.in_sight(slot, dreads);
            let (nemeses, dead): (Band, Band) = dead
                .into_iter()
                .partition(|&other| is_nemesis(self.entities.mob(other)));
            let from = nearest(self, &nemeses)
                .or_else(|| nearest(self, &dead).filter(|&(d, _)| d < DREAD * DREAD));
            if let Some((_, from)) = from {
                let ticks = self.rng.between(100, 140) as u16;
                self.flee_from(slot, from, ticks, Cause::Dead);
                return;
            }
        }
        let mob = self.entities.mob(slot);
        // Gold in hand, or on its way there, keeps it from a fight.
        if mob.goal_target != 0 || memory(mob, ADMIRES).is_some() {
            return;
        }
        if !brute {
            let covets = self.covets(slot);
            set_covets(self.entities.mob_mut(slot), covets);
        }
        if child {
            return;
        }
        let nemesis = self.in_sight(slot, is_nemesis);
        if let Some((_, id)) = nearest(self, &nemesis) {
            self.pick_fight(slot, id);
            return;
        }
        if !hunts(self.entities.mob(slot)) {
            return;
        }
        let game = self.in_sight(slot, huntable);
        let Some((_, prey)) = nearest(self, &game) else {
            return;
        };
        let Some(prey) = self.entities.by_id(prey) else {
            return;
        };
        debug_assert_ne!(self.entities.mob(prey).id, id);
        let mut party = self.grown_kin(slot);
        party.retain(|other| can_hunt(self.entities.mob(*other)));
        party.push(slot);
        for hunter in party {
            self.hunted(hunter);
            self.anger_with(hunter, Living::Mob(prey), false);
        }
    }

    /// With its gold put away, it takes in at once what it has missed.
    pub(super) fn look_up(&mut self, slot: Slot) {
        self.look_around(slot);
        let mob = self.entities.mob(slot);
        if flees(mob) || mob.goal_target != 0 {
            return;
        }
        if let Some(index) = self.nearest_foe(slot, |player| piglin_may_target(mob, player)) {
            self.pick_fight(slot, self.players[index].entity_id);
        }
    }

    /// Whether somebody it can see holds something it would love to have.
    fn covets(&self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        self.players.iter().any(|player| {
            let hands = [player.inventory.main_hand(), player.inventory.off_hand()];
            hands
                .iter()
                .any(|held| item_has_tag(held.item(), tags::item::PIGLIN_LOVED))
                && player.game_mode != crate::game::GameMode::Spectator
                && distance_squared(mob.pos, player.position) < mob.follow_range().powi(2)
                && sees(mob, player.actor().eye_position(), &self.world)
        })
    }

    fn hunted(&mut self, slot: Slot) {
        let rest = self.rng.between(600, 2400);
        remember(self.entities.mob_mut(slot), HUNTED, true, Some(rest));
    }

    /// Whether a piglin's side has fewer grown fighters than the hoglins it sees.
    fn outnumbered(&self, slot: Slot) -> bool {
        let hoglins = self.grown_hoglins(slot).len();
        hoglins > 0 && self.grown_kin(slot).len() + 1 < hoglins
    }

    fn flee_from(&mut self, slot: Slot, from: i32, ticks: u16, cause: Cause) {
        let mob = self.entities.mob_mut(slot);
        mob.goal_target = 0;
        mob.set_aggressive(false);
        if mob.ty.hostile.as_ref().is_some_and(|h| h.ranged.is_some()) {
            self.lower_weapon(slot);
        }
        let mob = self.entities.mob_mut(slot);
        set_mood(mob, Some(Mood::Fleeing(Dread { from, ticks, cause })));
    }

    fn pick_fight(&mut self, slot: Slot, id: i32) {
        let mob = self.entities.mob_mut(slot);
        if mob.goal_target != id {
            mob.goal_target = id;
            mob.reset_navigation();
        }
        if mood(mob).is_some() {
            set_mood(mob, None);
        }
    }

    /// Whether one could go after `foe` from where it stands.
    /// Glowberry keeps the piglin's own range. In vanilla a ticking brute
    /// can interrupt a hoglin hunt beyond 12 blocks, even from far away.
    fn may_fight(&self, mob: &Mob, foe: Living) -> bool {
        self.may_mind(mob, foe, mob.follow_range())
    }

    fn may_mind(&self, mob: &Mob, foe: Living, reach: f64) -> bool {
        let at = match foe {
            Living::Player(index) if attackable(&self.players[index]) => {
                self.players[index].position
            }
            Living::Mob(slot) if self.entities.mob(slot).health > 0. => self.entities.mob(slot).pos,
            _ => return false,
        };
        distance_squared(mob.pos, at) <= reach * reach
    }

    /// Turns one on `foe`. Unless it was `struck` itself, it keeps an earlier
    /// grudge against somebody nearer.
    fn anger_with(&mut self, slot: Slot, foe: Living, struck: bool) {
        let mob = self.entities.mob(slot);
        if flees(mob) || !self.may_fight(mob, foe) {
            return;
        }
        let (id, uuid, at) = match foe {
            Living::Player(index) => {
                let player = &self.players[index];
                (player.entity_id, player.uuid.as_u128(), player.position)
            }
            Living::Mob(other) => self.entities.identity(other),
            Living::Stand(_) => return,
        };
        let hoglin = mob.type_id.name() == HOGLIN;
        let grudge = if hoglin {
            Some(mob.goal_target).filter(|&id| id != 0)
        } else {
            memory(mob, ANGRY_AT)
                .and_then(|entry| read_uuid(entry, "value"))
                .and_then(|uuid| self.by_uuid(uuid))
        };
        if !struck
            && let Some(old) = grudge.and_then(|id| self.entity_position(id))
            && distance_squared(mob.pos, old) < distance_squared(mob.pos, at)
        {
            return;
        }
        if !hoglin {
            let mob = self.entities.mob_mut(slot);
            remember(mob, ANGRY_AT, uuid_words(uuid), Some(ANGER));
            forget(mob, ADMIRES);
        }
        if hoglin || self.entities.mob(slot).age >= 0 {
            self.pick_fight(slot, id);
        }
    }

    pub(super) fn by_uuid(&self, uuid: u128) -> Option<i32> {
        match self.players.iter().find(|p| p.uuid.as_u128() == uuid) {
            Some(player) => Some(player.entity_id),
            None => self
                .entities
                .find_mob_by_uuid(uuid)
                .map(|slot| self.entities.mob(slot).id),
        }
    }

    /// One of them has taken a blow it survived.
    pub(super) fn company_struck(&mut self, slot: Slot, foe: Living) {
        let mob = self.entities.mob(slot);
        let foe_mob = match foe {
            Living::Mob(other) => Some(self.entities.mob(other)),
            _ => None,
        };
        if mob.no_ai || foe_mob.is_some_and(|foe| is_kin(foe) && is_kin(mob)) {
            return;
        }
        let id = match foe {
            Living::Player(index) => self.players[index].entity_id,
            _ => foe_mob.map_or(0, |foe| foe.id),
        };
        let child = mob.age < 0;
        if mob.type_id.name() == HOGLIN {
            if foe_mob.is_some_and(|foe| foe.type_id.name() == HOGLIN)
                || !self.may_mind(mob, foe, SIGHT)
            {
                return;
            }
            if child {
                let ticks = self.rng.between(100, 400) as u16;
                self.flee_from(slot, id, ticks, Cause::Blow);
            } else {
                self.anger_with(slot, foe, true);
            }
            for other in self.grown_hoglins(slot) {
                self.anger_with(other, foe, false);
            }
            return;
        }
        let against_hoglin = foe_mob.is_some_and(huntable);
        if mob.type_id.name() == PIGLIN {
            self.drop_admired(slot);
        }
        let mob = self.entities.mob(slot);
        if flees(mob) || !self.may_mind(mob, foe, SIGHT) {
            return;
        }
        if against_hoglin {
            if !child && self.outnumbered(slot) {
                let mut band = self.grown_kin(slot);
                band.push(slot);
                for other in band {
                    if self.entities.mob(other).type_id.name() == PIGLIN {
                        self.hunted(other);
                        let ticks = self.rng.between(100, 400) as u16;
                        self.flee_from(other, id, ticks, Cause::Odds);
                    }
                }
            } else {
                self.anger_with(slot, foe, true);
            }
            return;
        }
        // Word gets round walls.
        let mates = self.around(slot, is_grown_kin);
        if child {
            self.flee_from(slot, id, 100, Cause::Blow);
        } else {
            self.anger_with(slot, foe, true);
        }
        let universal = matches!(foe, Living::Player(_))
            && self
                .world
                .game_rules()
                .get_bool("minecraft:universal_anger", false);
        if universal && !child {
            self.angry_with_all(slot);
        }
        for mate in mates {
            let foe = if universal {
                self.angry_with_all(mate);
                self.nearest_foe(mate, |_| true).map(Living::Player)
            } else {
                Some(foe)
            };
            if let Some(foe) = foe {
                self.anger_with(mate, foe, false);
            }
        }
    }

    fn angry_with_all(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.type_id.name() == PIGLIN {
            remember(mob, ANGRY_WITH_ALL, true, Some(ANGER));
        }
    }

    /// The nearest player it can see and go for, among those `wanted` picks.
    fn nearest_foe(&self, slot: Slot, wanted: impl Fn(&Player) -> bool) -> Option<usize> {
        let mob = self.entities.mob(slot);
        (0..self.players.len())
            .filter(|&index| {
                self.may_fight(mob, Living::Player(index))
                    && wanted(&self.players[index])
                    && sees(mob, self.players[index].actor().eye_position(), &self.world)
            })
            .min_by(|&a, &b| {
                let away = |index: usize| distance_squared(mob.pos, self.players[index].position);
                away(a).total_cmp(&away(b))
            })
    }

    /// A blow takes its mind off whatever it was admiring.
    fn drop_admired(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let held = mob.equipment("offhand");
        forget(mob, ADMIRES);
        remember(mob, ADMIRE_DISABLED, true, Some(400));
        if !held.is_empty() && item_has_tag(held.item(), tags::item::PIGLIN_LOVED) {
            self.piglin_offhand(slot, &ItemStack::EMPTY);
            if held.item().name() != INGOT {
                let mob = self.entities.mob_mut(slot);
                let remaining = store_loved_item(mob, held);
                let at = mob.pos;
                self.mob_drop(at, remaining);
            }
        }
    }

    /// A hoglin that has hit a piglin thinks better of it when there are more
    /// of them, and takes its herd along.
    pub(super) fn hoglin_struck(&mut self, slot: Slot, victim: Slot) {
        if !is_kin(self.entities.mob(victim)) || self.entities.mob(slot).type_id.name() != HOGLIN {
            return;
        }
        let mut herd = self.grown_hoglins(slot);
        let piglins = self.in_sight(slot, |other| is_kin(other) && other.age >= 0);
        if herd.len() + 1 >= piglins.len() {
            return;
        }
        herd.push(slot);
        let from = self.entities.mob(victim).id;
        for other in herd {
            let ticks = self.rng.between(100, 400) as u16;
            self.flee_from(other, from, ticks, Cause::Odds);
        }
    }

    /// A hoglin has died, which whoever was after it celebrates.
    pub(super) fn company_fell(&mut self, slot: Slot, killer: Option<i32>) {
        let fallen = self.entities.mob(slot);
        if fallen.type_id.name() != HOGLIN {
            return;
        }
        let (id, uuid, at) = self.entities.identity(slot);
        if let Some(killer) = killer.and_then(|id| self.entities.by_id(id))
            && Entities::is_mob(killer)
            && self.entities.mob(killer).type_id.name() == PIGLIN
        {
            self.hunted(killer);
        }
        self.feast_over(id, at, true);
        self.end_grudges(uuid);
    }

    /// So has a player. The rule says whether that settles a grudge.
    pub(in crate::game) fn company_felled(&mut self, index: usize) {
        let player = &self.players[index];
        let uuid = player.uuid.as_u128();
        self.feast_over(player.entity_id, player.position, false);
        let rules = self.world.game_rules();
        if rules.get_bool("minecraft:forgive_dead_players", true) {
            self.end_grudges(uuid);
        }
    }

    fn end_grudges(&mut self, uuid: u128) {
        for slot in self.kin() {
            let mob = self.entities.mob_mut(slot);
            if memory(mob, ANGRY_AT).and_then(|entry| read_uuid(entry, "value")) == Some(uuid) {
                forget(mob, ANGRY_AT);
            }
        }
    }

    /// Every piglin and brute in the dimension.
    fn kin(&self) -> Band {
        self.entities
            .mob_slots()
            .filter(|&slot| is_kin(self.entities.mob(slot)))
            .collect()
    }

    /// Whoever was after one that died at `at` gathers there. Over a hoglin they
    /// all dance, on one tick in ten.
    fn feast_over(&mut self, id: i32, at: [f64; 3], hoglin: bool) {
        let at = block_at(at);
        let place = [
            f64::from(at.x) + 0.5,
            f64::from(at.y),
            f64::from(at.z) + 0.5,
        ];
        let dances = hoglin && Random::<Lcg>::new(self.world.game_time()).next_f32() < 0.1;
        for other in self.kin() {
            let mob = self.entities.mob_mut(other);
            if mob.goal_target == id && mob.type_id.name() == PIGLIN {
                mob.goal_target = 0;
                mob.set_aggressive(false);
                let feast = Mood::Feasting {
                    place,
                    spot: place,
                    ticks: FEAST,
                    dances,
                };
                set_mood(mob, Some(feast));
                self.lower_weapon(other);
            }
        }
    }

    /// With nobody left to fight, it mills about the feast.
    pub(super) fn feast_goal(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let at = mob.pos;
        let Some(Mood::Feasting { place, spot, .. }) = mob.data_mut::<Mood>() else {
            return None;
        };
        let speed = if distance_squared(at, *place) > 9. {
            *spot = *place;
            1.
        } else {
            0.6
        };
        if self.rng.below(75) == 0 {
            let [x, y, z] = *place;
            let mut aside = || self.rng.between(-2, 2) as f64;
            *spot = [x + aside(), y, z + aside()];
        }
        Some(Target {
            feet: *spot,
            eyes: None,
            pursuit: Some(Pursuit::Visit { speed, close: 1.5 }),
        })
    }

    /// A change of heart is heard at once.
    pub(super) fn voice_mood(&mut self, slot: Slot) {
        if is_social(self.entities.mob(slot)) && changes_voice(self.entities.mob_mut(slot)) {
            self.mob_sound(slot, MobSound::Ambient, 1.);
        }
    }
}

#[cfg(test)]
mod tests;
