//! What pandas and polar bears share: hitting back, picking a fight and
//! strolling about in between.
use super::*;
use crate::entity::mob::block_at;
use crate::game::effects::Living;
use glowberry_anvil::Difficulty;
use glowberry_data::Aabb;
use hostile::{attackable, melee_reach, sees};
use vanilla::feud::{
    self, Cause, Feud, GRUDGE, feud, feud_mut, give_up, heeds, patience, prey, set_patience,
    turn_on,
};
use wander::TETHER;

/// The odds that it sets off for a stroll at a goal update.
const STROLL: u32 = 60;
/// Ticks between blows, and between thoughts of going for somebody.
const BLOW: u8 = 20;
const REACH: f64 = 0.828_285_648_512_600_4;

impl Game {
    /// Runs its clocks for the tick.
    pub(super) fn keeps_time(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let company = self.players.iter().any(|p| {
            p.game_mode != GameMode::Spectator && distance_squared(p.position, mob.pos) < 32. * 32.
        });
        feud::lonely(mob, company);
        set_patience(mob, patience(mob).saturating_sub(1));
    }

    /// Somewhere to stroll to, if the mood takes it. One that doesn't `climb`
    /// has no use for a guess inside the ground.
    pub(super) fn whim_to_stroll(&mut self, slot: Slot, climb: bool) -> Option<BlockPos> {
        let mob = self.entities.mob(slot);
        if !feud::strolls(mob) || self.rng.below(STROLL) != 0 {
            return None;
        }
        if climb {
            return self.stroll_place(slot, [10, 7]);
        }
        let (from, post) = (block_at(mob.pos), self.lead_post(slot));
        (0..10).find_map(|_| {
            let [x, y, z] = [10, 7, 10].map(|n| self.rng.between(-n, n) as i32);
            let guess = BlockPos::new(from.x + x, from.y + y, from.z + z);
            let mob = self.entities.mob(slot);
            let at = self.pathfinder.surfaces(&self.world, mob, guess);
            let feet = [guess.x, guess.y, guess.z].map(|n| f64::from(n) + 0.5);
            let held = post.is_some_and(|post| distance_squared(post, feet) > TETHER * TETHER);
            at.filter(|&at| at == guess && !held)
        })
    }

    /// Whether it goes for its prey now. It only thinks of it now and then, and
    /// can't set off in mid-air.
    pub(super) fn takes_up_chase(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let prey = self.feud_prey(slot).is_some_and(|prey| {
            mob.on_ground
                || mob.travel_fluid(&self.world).is_some()
                || melee_reach(mob.bbox(), self.melee_target(prey).2, REACH)
        });
        let mob = self.entities.mob_mut(slot);
        if patience(mob) > 0 {
            return false;
        }
        set_patience(mob, BLOW);
        if prey {
            feud_mut(mob).cooldown = 0;
        }
        prey
    }

    pub(super) fn feud_prey(&self, slot: Slot) -> Option<Living> {
        match prey(self.entities.mob(slot)) {
            0 => None,
            id => self.living_by_id(id),
        }
    }

    /// Whether a mob could go for somebody, wherever they are.
    pub(super) fn is_fair_game(&self, prey: Living) -> bool {
        match prey {
            Living::Player(index) => {
                attackable(&self.players[index]) && self.world.difficulty() != Difficulty::Peaceful
            }
            Living::Mob(prey) => {
                let prey = self.entities.mob(prey);
                prey.health > 0. && !prey.flags.invulnerable()
            }
            Living::Stand(_) => false,
        }
    }

    /// Whether it could keep after somebody from where it stands.
    pub(super) fn in_range(&self, slot: Slot, prey: Living) -> bool {
        let mob = self.entities.mob(slot);
        let range = mob.follow_range();
        self.is_fair_game(prey) && distance_squared(mob.pos, prey.position(self)) <= range * range
    }

    /// Remembers who hit it, to turn on them when it next makes up its mind.
    pub(crate) fn feud_struck(&mut self, slot: Slot, attacker: i32, _: bool) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. || attacker == mob.id {
            return;
        }
        let foe = match self.living_by_id(attacker) {
            Some(Living::Player(index)) => self.players[index].uuid.as_u128(),
            Some(Living::Mob(foe)) => self.entities.mob(foe).uuid.as_u128(),
            Some(Living::Stand(_)) | None => return,
        };
        let feud = feud_mut(self.entities.mob_mut(slot));
        (feud.foe, feud.grudge, feud.sore) = (foe, GRUDGE, true);
    }

    /// Keeps after its prey for as long as there is any to be had. Runs on
    /// every tick.
    pub(super) fn keeps_after_prey(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let update = mob.goal_update();
        let Some(feud) = mob.data_mut::<Feud>() else {
            return;
        };
        feud.hush = feud.hush.saturating_sub(1);
        feud.grudge = feud.grudge.saturating_sub(1);
        feud.cooldown = feud.cooldown.saturating_sub(1);
        if feud.prey == 0 {
            return;
        }
        if !update {
            return;
        }
        let called = feud.cause == Cause::Call;
        let kept = self.feud_prey(slot).filter(|&prey| match called {
            true => self.is_fair_game(prey),
            false => self.in_range(slot, prey),
        });
        let seen = kept.is_some_and(|prey| {
            let eyes = self.melee_target(prey).1;
            sees(self.entities.mob(slot), eyes, &self.world)
        });
        let mob = self.entities.mob_mut(slot);
        let feud = feud_mut(mob);
        feud.unseen = if seen { 0 } else { feud.unseen + 1 };
        if kept.is_none() || feud.unseen > feud.cause.patience() {
            give_up(mob);
        }
    }

    /// Whoever hit it, if it is still sore and can get at them.
    pub(super) fn sore_at(&self, slot: Slot) -> Option<Living> {
        let mob = self.entities.mob(slot);
        let feud = feud(mob).filter(|feud| feud.sore && feud.grudge > 0)?;
        self.by_uuid(feud.foe)
            .and_then(|foe| self.living_by_id(foe))
            .filter(|&foe| heeds(mob, Cause::Blow) && self.in_range(slot, foe))
    }

    /// Turns on whoever hit it, if it can. Says whether it has just done so.
    pub(super) fn turns_on_foe(&mut self, slot: Slot) -> bool {
        let Some(foe) = self.sore_at(slot).map(|foe| foe.id(self)) else {
            return false;
        };
        let mob = self.entities.mob_mut(slot);
        feud_mut(mob).sore = false;
        turn_on(mob, foe, Cause::Blow);
        true
    }

    /// Whether its prey is close enough for a blow that isn't too soon.
    pub(super) fn can_strike(&self, slot: Slot, prey: Living) -> bool {
        let mob = self.entities.mob(slot);
        let (_, eyes, bounds) = self.melee_target(prey);
        feud(mob).is_some_and(|feud| feud.cooldown == 0)
            && melee_reach(mob.bbox(), bounds, REACH)
            && sees(mob, eyes, &self.world)
    }

    /// Bites or swipes at its prey and waits before the next blow.
    pub(super) fn feud_strikes(&mut self, slot: Slot, prey: Living) {
        feud_mut(self.entities.mob_mut(slot)).cooldown = BLOW;
        self.strike_living(slot, prey, 6.);
    }

    /// Others of its kind near enough to come to its aid.
    pub(super) fn kin_in_reach(
        &self,
        slot: Slot,
        accept: impl Fn(&Mob) -> bool,
    ) -> SmallVec<[Slot; 4]> {
        let mob = self.entities.mob(slot);
        let reach = [mob.follow_range(), 10., mob.follow_range()];
        let bounds = mob.bbox();
        let area = Aabb {
            min: std::array::from_fn(|i| bounds.min[i] - reach[i]),
            max: std::array::from_fn(|i| bounds.max[i] + reach[i]),
        };
        let mut kin = SmallVec::new();
        self.entities.visit_sections(&area, |other| {
            if other.pool() != slot.pool() || other == slot {
                return;
            }
            let friend = self.entities.mob(other);
            let free = friend.health > 0. && !friend.no_ai && prey(friend) == 0;
            if free && accept(friend) && crate::entity::intersects(&area, &friend.bbox()) {
                kin.push(other);
            }
        });
        kin
    }
}
