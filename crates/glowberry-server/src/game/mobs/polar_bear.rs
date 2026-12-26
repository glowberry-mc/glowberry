//! A polar bear's turn. It leaves everyone alone until somebody hits it or
//! gets too close to a cub, and hunts foxes.
use super::*;
use crate::{
    entity::{
        intersects,
        mob::{self as stored, navigation::Errand},
    },
    game::effects::Living,
};
use glowberry_anvil::Difficulty;
use glowberry_data::Aabb;
use hostile::sees;
use vanilla::{
    feud::{self, Cause, feud_mut, turn_on},
    fox,
    polar_bear::{Act, act, begin, rear},
};
use wander::{stay, walk};

#[cfg(test)]
mod tests;

const CHASE_PACE: f64 = 1.25;
const GAZE: f64 = 6.;
/// How near a player and a cub have to be for it to mind.
const TOO_CLOSE: f64 = 10.;
const CUB: [f64; 3] = [8., 4., 8.];
/// It rears up for the last ten ticks before a blow, at anyone within its
/// prey's width and this much more.
const LOOMS: f32 = 3.;
const REARS: u8 = 10;
const GROWLS: u8 = 40;

impl Game {
    pub(crate) fn bear_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        self.keeps_time(slot);
        if let Some(Living::Player(index)) = self.feud_prey(slot) {
            let player = &self.players[index];
            if !player.vitals.is_dead() && !hostile::attackable(player) {
                self.clear_neutral_anger(slot);
            }
        }
        self.keeps_after_prey(slot);
        if self.entities.mob(slot).goal_update() {
            self.bear_decides(slot, target);
        }
        let mob = self.entities.mob(slot);
        let target = match act(mob) {
            Act::Attack => self.bear_fights(slot),
            Act::Stroll => Some(walk(mob, 1.)),
            Act::Idle if mob.panicking() || target.is_some_and(|t| t.pursuit.is_some()) => target,
            Act::Idle => {
                let looks = (feud::glance(mob) > 0).then(|| self.onlooker(slot, GAZE));
                Some(Target {
                    pursuit: Some(Pursuit::Hold),
                    ..looks.flatten().unwrap_or_else(|| stay(mob))
                })
            }
        };
        self.bear_minds_prey(slot);
        feud::tidy(self.entities.mob_mut(slot));
        target
    }

    /// Stays angry for as long as it has somebody to go for. A player who has
    /// left or died is up to `tick_neutral_anger`, which may hold it against
    /// them until they are back.
    fn bear_minds_prey(&mut self, slot: Slot) {
        match self.feud_prey(slot) {
            Some(Living::Player(index)) if self.players[index].vitals.is_dead() => {}
            Some(Living::Mob(prey)) if self.entities.mob(prey).health <= 0. => {
                self.clear_neutral_anger(slot);
            }
            Some(_) => {
                let until = neutral::anger_expiry(self.world.game_time(), &mut self.rng);
                stored::renew_anger(self.entities.mob_mut(slot), until);
            }
            None => {}
        }
    }

    fn bear_turns_to(&mut self, slot: Slot, next: Act) {
        let mob = self.entities.mob_mut(slot);
        if act(mob) != next {
            begin(mob, next);
            rear(mob, false);
            mob.reset_navigation();
            mob.set_aggressive(next == Act::Attack);
        }
    }

    fn bear_turns_on(&mut self, slot: Slot, prey: Living, cause: Cause) {
        let id = prey.id(self);
        let who = match prey {
            Living::Player(index) => self.players[index].uuid,
            Living::Mob(prey) => self.entities.mob(prey).uuid,
            Living::Stand(_) => return,
        };
        let until = neutral::anger_expiry(self.world.game_time(), &mut self.rng);
        let mob = self.entities.mob_mut(slot);
        turn_on(mob, id, cause);
        stored::set_anger(mob, Some(who.as_u128()), until);
    }

    fn bear_decides(&mut self, slot: Slot, target: Option<Target>) {
        self.bear_picks_fight(slot);
        if self.entities.mob(slot).panicking() {
            return self.bear_turns_to(slot, Act::Idle);
        }
        if act(self.entities.mob(slot)) == Act::Attack {
            if self.feud_prey(slot).is_some() {
                return;
            }
            self.bear_turns_to(slot, Act::Idle);
        }
        if self.takes_up_chase(slot) {
            return self.bear_turns_to(slot, Act::Attack);
        }
        let left = self.glances(slot, GAZE, feud::glance(self.entities.mob(slot)));
        let mob = self.entities.mob_mut(slot);
        feud::set_glance(mob, left);
        if target.is_some_and(|target| target.pursuit.is_some()) {
            return self.bear_turns_to(slot, Act::Idle);
        }
        if act(mob) == Act::Stroll {
            if mob.has_path() {
                return;
            }
            self.bear_turns_to(slot, Act::Idle);
        }
        if let Some(to) = self.whim_to_stroll(slot, false) {
            self.bear_turns_to(slot, Act::Stroll);
            self.sets_off(slot, to, Errand::Amble);
        }
    }

    /// Finds somebody to go for. Whoever hit it comes first, then anyone near
    /// a cub, then whoever it is still angry with, then a fox.
    fn bear_picks_fight(&mut self, slot: Slot) {
        if let Some(foe) = self.sore_at(slot) {
            feud_mut(self.entities.mob_mut(slot)).sore = false;
            self.bear_hits_back(slot, foe);
        }
        let mob = self.entities.mob(slot);
        if mob.age < 0 {
            return;
        }
        let guards = feud::heeds(mob, Cause::Guard) && self.rng.below(10) == 0;
        let resents = feud::heeds(mob, Cause::Anger) && stored::anger(mob).is_some();
        let resents = resents && self.rng.below(5) == 0;
        let hunts = feud::heeds(mob, Cause::Hunt) && self.rng.below(5) == 0;
        let found = guards.then(|| self.bear_guards(slot)).flatten();
        let found = found.map(|prey| (prey, Cause::Guard));
        let found = found.or_else(|| {
            let prey = resents.then(|| self.bear_resents(slot)).flatten()?;
            Some((prey, Cause::Anger))
        });
        let found = found.or_else(|| {
            let mob = self.entities.mob(slot);
            let prey = hunts.then(|| {
                self.nearby_companion(mob.pos, mob.follow_range(), |other| {
                    other.type_id.name() == fox::NAME
                        && sees(mob, hostile::mob_eyes(other), &self.world)
                })
            });
            Some((Living::Mob(prey.flatten()?), Cause::Hunt))
        });
        if let Some((prey, cause)) = found {
            self.bear_turns_on(slot, prey, cause);
        }
    }

    /// Goes for whoever hit it, or has the grown ones around it do so if it
    /// is a cub.
    fn bear_hits_back(&mut self, slot: Slot, foe: Living) {
        if self.entities.mob(slot).age < 0 {
            for friend in self.kin_in_reach(slot, |mob| mob.age >= 0) {
                self.bear_minds(friend, foe, Cause::Call);
            }
        } else {
            self.bear_minds(slot, foe, Cause::Blow);
        }
    }

    /// Under `universal_anger` it is anyone's fault.
    fn bear_minds(&mut self, slot: Slot, foe: Living, cause: Cause) {
        let universal = self
            .world
            .game_rules()
            .get_bool("minecraft:universal_anger", false);
        match foe {
            Living::Player(index) if universal => {
                self.start_neutral_anger(slot, index);
            }
            _ => self.bear_turns_on(slot, foe, cause),
        }
    }

    /// Whoever it is angry with, once it sees them again.
    fn bear_resents(&self, slot: Slot) -> Option<Living> {
        let mob = self.entities.mob(slot);
        let index = self.find_neutral_player(mob, mob.follow_range())?;
        let eyes = self.players[index].actor().eye_position();
        sees(mob, eyes, &self.world).then_some(Living::Player(index))
    }

    /// The nearest player it minds being this close to a cub.
    fn bear_guards(&self, slot: Slot) -> Option<Living> {
        let mob = self.entities.mob(slot);
        if self.world.difficulty() == Difficulty::Peaceful {
            return None;
        }
        let near = |p: &Player| {
            let range = hostile::visible_range(p, TOO_CLOSE, None);
            hostile::attackable(p)
                && distance_squared(mob.pos, p.position) <= range * range
                && sees(mob, p.actor().eye_position(), &self.world)
        };
        let away = |p: &Player| distance_squared(mob.pos, p.position);
        let players = self.players.iter().enumerate().filter(|(_, p)| near(p));
        let (index, _) = players.min_by(|(_, a), (_, b)| away(a).total_cmp(&away(b)))?;
        let bounds = mob.bbox();
        let area = Aabb {
            min: std::array::from_fn(|i| bounds.min[i] - CUB[i]),
            max: std::array::from_fn(|i| bounds.max[i] + CUB[i]),
        };
        let mut cub = false;
        self.entities.visit_sections(&area, |other| {
            cub = cub
                || other.pool() == slot.pool() && {
                    let other = self.entities.mob(other);
                    other.age < 0 && intersects(&area, &other.bbox())
                };
        });
        cub.then_some(Living::Player(index))
    }

    /// Runs its prey down and rears up before each blow.
    fn bear_fights(&mut self, slot: Slot) -> Option<Target> {
        let Some(prey) = self.feud_prey(slot) else {
            return Some(stay(self.entities.mob(slot)));
        };
        let (target, _, bounds) = self.melee_target(prey);
        let mob = self.entities.mob(slot);
        let cooldown = feud::feud(mob)?.cooldown;
        let looms = (bounds.max[0] - bounds.min[0]) as f32 + LOOMS;
        let near = distance_squared(mob.pos, target.feet) < f64::from(looms * looms);
        if self.can_strike(slot, prey) {
            rear(self.entities.mob_mut(slot), false);
            self.feud_strikes(slot, prey);
        } else if near && (1..=REARS).contains(&cooldown) {
            let mob = self.entities.mob_mut(slot);
            rear(mob, true);
            let feud = feud_mut(mob);
            if feud.hush == 0 {
                feud.hush = GROWLS;
                let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.;
                let pos = mob.pos;
                if !mob.flags.silent() {
                    self.entity_sound("minecraft:entity.polar_bear.warning", pos, 1., pitch);
                }
            }
        } else {
            let mob = self.entities.mob_mut(slot);
            rear(mob, false);
            if !near || cooldown == 0 {
                feud_mut(mob).cooldown = 20;
            }
        }
        Some(Target {
            pursuit: Some(Pursuit::Chase { speed: CHASE_PACE }),
            ..target
        })
    }
}
