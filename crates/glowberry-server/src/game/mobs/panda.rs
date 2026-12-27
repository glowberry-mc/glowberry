//! A panda's turn. It makes up its mind on the ticks it plans on. Rolling,
//! chewing and sneezing go on by the tick once it has moved.
use super::*;
use crate::{
    entity::{
        intersects,
        mob::{block_at, navigation::Errand},
    },
    game::{bows, tables::Stage},
};
use glowberry_anvil::Difficulty;
use glowberry_data::{Aabb, block as blocks};
use hostile::sees;
use vanilla::{
    feud::{self, Cause, give_up, turn_on},
    nether,
    panda::{self, Act, Gene, act, begin, has, nature, show, stand},
};
use wander::{stay, walk};

#[cfg(test)]
mod tests;

const CHASE_PACE: f64 = 1.2;
const FETCH_PACE: f32 = 1.2;
const FLEE_PACE: f32 = 2.;
/// How near a player and a monster can get to a worried one.
const SHY: f64 = 8.;
const WARY: f64 = 4.;
const GAZE: f64 = 6.;
const NOSE_FOR_FOOD: f64 = 6.;
/// How far off it finds bamboo to raise a family by, and how much higher up.
const BAMBOO: i32 = 8;
const BAMBOO_ABOVE: i32 = 2;

const ROLL_HOP: f64 = 0.27;
/// The ticks of a roll it hits the ground on, and the first one after it.
const BOUNCES: [u8; 3] = [7, 15, 23];
const ROLL: u8 = 33;
const SNEEZE: u8 = 20;
const SNEEZE_LOOT: &str = "minecraft:gameplay/panda_sneeze";
const STARTLED: f64 = 10.;
const JUMP: f64 = 0.42;
/// Bites before it may stop, and before that may have been all of it.
const TASTE: u8 = 80;
const MEAL: u8 = 100;
const LIE_REST: u8 = 10;

/// Hostile, but nothing a worried one runs from.
const HARMLESS: [&str; 6] = [
    nether::HOGLIN,
    "minecraft:slime",
    "minecraft:magma_cube",
    "minecraft:ghast",
    "minecraft:phantom",
    "minecraft:shulker",
];

fn frightens(mob: &Mob) -> bool {
    mob.ty.hostile.is_some() && !HARMLESS.contains(&mob.type_id.name())
}

/// Whether it is in the middle of something it can't get up from.
fn settled(mob: &Mob) -> bool {
    has(
        mob,
        panda::SITTING | panda::LYING | panda::ROLLING | panda::SNEEZING,
    )
}

fn holds_food(mob: &Mob) -> bool {
    tags::item::PANDA_EATS_FROM_GROUND.contains(mob.equipment("mainhand").item().0)
}

fn around(bounds: Aabb, by: f64) -> Aabb {
    Aabb {
        min: bounds.min.map(|at| at - by),
        max: bounds.max.map(|at| at + by),
    }
}

impl Game {
    pub(crate) fn panda_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        if mob.ticks.is_multiple_of(20) {
            panda::set_lie_rest(mob, panda::lie_rest(mob).saturating_sub(1));
            panda::set_meal_rest(mob, panda::meal_rest(mob).saturating_sub(1));
        }
        self.keeps_time(slot);
        self.keeps_after_prey(slot);
        if self.entities.mob(slot).goal_update() {
            self.panda_decides(slot, target);
        }
        let mob = self.entities.mob(slot);
        let dry = || mob.travel_fluid(&self.world).is_none();
        let cowers = act(mob) == Act::Dine && self.panda_hides(mob) && dry();
        if act(mob) == Act::Hide || cowers {
            show(self.entities.mob_mut(slot), panda::SITTING, true);
        }
        let mob = self.entities.mob(slot);
        let still = stay(mob);
        let looks = (feud::glance(mob) > 0).then(|| self.onlooker(slot, GAZE));
        let target = match act(mob) {
            Act::Attack => self.panda_fights(slot),
            Act::Flee => Some(walk(mob, FLEE_PACE)),
            Act::Dine if !has(mob, panda::SITTING) => Some(walk(mob, FETCH_PACE)),
            Act::Stroll => Some(walk(mob, 1.)),
            Act::Idle if !has(mob, panda::SITTING | panda::LYING) => {
                if mob.panicking() || target.is_some_and(|target| target.pursuit.is_some()) {
                    target
                } else {
                    Some(Target {
                        pursuit: Some(Pursuit::Hold),
                        ..looks.flatten().unwrap_or(still)
                    })
                }
            }
            Act::Idle | Act::Hide | Act::Dine | Act::Lie | Act::Roll => Some(still),
        };
        feud::tidy(self.entities.mob_mut(slot));
        target
    }

    /// Drops whatever it was doing for something else.
    fn panda_turns_to(&mut self, slot: Slot, next: Act) {
        let mob = self.entities.mob_mut(slot);
        let old = act(mob);
        if old == next {
            return;
        }
        begin(mob, next);
        mob.reset_navigation();
        mob.set_aggressive(next == Act::Attack);
        match old {
            Act::Dine => self.panda_drops_food(slot),
            Act::Hide => stand(mob),
            Act::Lie => {
                show(mob, panda::LYING, false);
                panda::set_lie_rest(mob, LIE_REST);
            }
            _ => {}
        }
    }

    /// Leaves its food lying and won't sit down with any for a while.
    fn panda_drops_food(&mut self, slot: Slot) {
        stand(self.entities.mob_mut(slot));
        let mob = self.entities.mob(slot);
        let (pos, held) = (mob.pos, mob.equipment("mainhand"));
        if held.is_empty() {
            return;
        }
        self.mob_drop(pos, held);
        self.mob_takes(slot, Hand::Main, ItemStack::EMPTY);
        let rest = 10 + self.rng.below(150) as u8;
        panda::set_meal_rest(self.entities.mob_mut(slot), rest);
    }

    fn panda_hides(&self, mob: &Mob) -> bool {
        nature(mob) == Gene::Worried && self.world.storm_active()
    }

    /// Turns to whatever matters most, or carries on.
    fn panda_decides(&mut self, slot: Slot, target: Option<Target>) {
        if self.turns_on_foe(slot) {
            let prey = feud::prey(self.entities.mob(slot));
            for friend in self.kin_in_reach(slot, |mob| nature(mob) == Gene::Aggressive) {
                turn_on(self.entities.mob_mut(friend), prey, Cause::Call);
            }
        }
        let mob = self.entities.mob(slot);
        let wet = mob.travel_fluid(&self.world).is_some();
        match act(mob) {
            Act::Roll => return,
            Act::Lie if !wet && self.rng.below(1000) != 0 => return,
            Act::Lie => self.panda_turns_to(slot, Act::Idle),
            _ => {}
        }
        let mob = self.entities.mob(slot);
        if !wet && self.panda_hides(mob) {
            // It holds on to its food as long as it would have otherwise.
            if act(mob) == Act::Dine {
                self.panda_dines(slot, wet);
                if act(self.entities.mob(slot)) == Act::Dine {
                    return;
                }
            }
            return self.panda_turns_to(slot, Act::Hide);
        }
        if act(mob) == Act::Hide {
            self.panda_turns_to(slot, Act::Idle);
        }
        let mob = self.entities.mob(slot);
        let pursuit = target.and_then(|target| target.pursuit);
        if mob.panicking() || matches!(pursuit, Some(Pursuit::Breed)) {
            self.panda_turns_to(slot, Act::Idle);
            return;
        }
        if self.panda_attacks(slot) {
            return;
        }
        if matches!(pursuit, Some(Pursuit::Tempt)) {
            self.panda_turns_to(slot, Act::Idle);
            return;
        }
        if self.panda_flees(slot)
            || self.panda_lies_down(slot)
            || self.panda_dines(slot, wet)
            || self.panda_sneezes(slot)
        {
            return;
        }
        let mob = self.entities.mob(slot);
        let about = feud::look_about(mob);
        let left = self.glances(slot, GAZE, feud::glance(mob));
        if left > 0 || about == 0 {
            feud::set_glance(self.entities.mob_mut(slot), left);
        }
        let about = left == 0 && self.panda_looks_about(slot, about);
        if !(self.panda_rolls(slot, about) || matches!(pursuit, Some(Pursuit::Parent))) {
            self.panda_strolls(slot, about);
        }
    }

    /// Looks about now and then, given how much longer it goes on for.
    fn panda_looks_about(&mut self, slot: Slot, left: u8) -> bool {
        let left = match left {
            0 if settled(self.entities.mob(slot)) || self.rng.below(50) != 0 => return false,
            0 => 10 + self.rng.below(10) as u8,
            left => left - 1,
        };
        feud::set_look_about(self.entities.mob_mut(slot), left);
        left > 0
    }

    fn panda_attacks(&mut self, slot: Slot) -> bool {
        if act(self.entities.mob(slot)) == Act::Attack {
            if self.feud_prey(slot).is_some() {
                return true;
            }
            self.panda_turns_to(slot, Act::Idle);
            return false;
        }
        let goes = !settled(self.entities.mob(slot)) && self.takes_up_chase(slot);
        if goes {
            self.panda_turns_to(slot, Act::Attack);
        }
        goes
    }

    /// Runs its foe down. One bite is enough for most.
    fn panda_fights(&mut self, slot: Slot) -> Option<Target> {
        // They can go between two times it makes up its mind.
        let Some(prey) = self.feud_prey(slot) else {
            return Some(stay(self.entities.mob(slot)));
        };
        let target = self.melee_target(prey).0;
        if self.can_strike(slot, prey) {
            self.plain_noise(slot, "minecraft:entity.panda.bite");
            self.feud_strikes(slot, prey);
            let mob = self.entities.mob_mut(slot);
            if nature(mob) != Gene::Aggressive {
                give_up(mob);
            }
        }
        Some(Target {
            pursuit: Some(Pursuit::Chase { speed: CHASE_PACE }),
            ..target
        })
    }

    /// A worried one keeps away from players and monsters.
    fn panda_flees(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        if act(mob) == Act::Flee {
            if mob.has_path() {
                return true;
            }
            self.panda_turns_to(slot, Act::Idle);
        }
        let mob = self.entities.mob(slot);
        if nature(mob) != Gene::Worried || settled(mob) {
            return false;
        }
        let peaceful = self.world.difficulty() == Difficulty::Peaceful;
        let players = self.players.iter().filter(|p| {
            !peaceful
                && hostile::attackable(p)
                && distance_squared(mob.pos, p.position) <= SHY * SHY
                && sees(mob, p.actor().eye_position(), &self.world)
        });
        let away = |&at: &[f64; 3]| distance_squared(mob.pos, at);
        let player = players
            .map(|p| p.position)
            .min_by(|a, b| away(a).total_cmp(&away(b)));
        let from = player.or_else(|| {
            let monster = self.nearby_companion(mob.pos, WARY, |other| {
                frightens(other) && sees(mob, hostile::mob_eyes(other), &self.world)
            })?;
            Some(self.entities.mob(monster).pos)
        });
        let Some(to) = from.and_then(|from| self.escape_from(slot, from, [16, 7])) else {
            return false;
        };
        self.panda_turns_to(slot, Act::Flee);
        self.sets_off(slot, to, Errand::Amble)
    }

    /// The nearest food on the ground.
    fn panda_smells(&self, slot: Slot) -> Option<[f64; 3]> {
        if !self.entities.has_items() {
            return None;
        }
        let mob = self.entities.mob(slot);
        let mut best = None;
        self.entities
            .visit_items_in(&around(mob.bbox(), NOSE_FOR_FOOD), |item| {
                let item = self.entities.item(item);
                let away = distance_squared(mob.pos, item.pos);
                if !item.removed
                    && item.pickup_delay == 0
                    && tags::item::PANDA_EATS_FROM_GROUND.contains(item.stack.item().0)
                    && best.is_none_or(|(nearest, _)| away < nearest)
                {
                    best = Some((away, item.pos));
                }
            });
        best.map(|(_, at)| at)
    }

    /// Sits down with whatever it holds, or goes to get some food. It doesn't
    /// get up for a while even once that is all gone.
    fn panda_dines(&mut self, slot: Slot, wet: bool) -> bool {
        let mob = self.entities.mob_mut(slot);
        let held = !mob.equipment("mainhand").is_empty();
        if act(mob) == Act::Dine {
            let restless = nature(mob) != Gene::Lazy && self.rng.below(300) == 0;
            if wet || restless || self.rng.below(1000) == 0 {
                self.panda_turns_to(slot, Act::Idle);
            } else if held {
                mob.reset_navigation();
                show(mob, panda::SITTING, true);
            }
            return true;
        }
        // A blow puts it off its food for a moment.
        let sore = mob.hurt_ticks == 10;
        if panda::meal_rest(mob) > 0 || mob.age < 0 || wet || sore || settled(mob) {
            return false;
        }
        let food = if held { None } else { self.panda_smells(slot) };
        if !held && food.is_none() {
            return false;
        }
        self.panda_turns_to(slot, Act::Dine);
        if let Some(food) = food {
            self.sets_off(slot, block_at(food), Errand::Amble);
        } else {
            show(self.entities.mob_mut(slot), panda::SITTING, true);
        }
        true
    }

    fn panda_lies_down(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        if nature(mob) != Gene::Lazy
            || panda::lie_rest(mob) > 0
            || settled(mob)
            || self.rng.below(200) != 0
        {
            return false;
        }
        self.panda_turns_to(slot, Act::Lie);
        show(self.entities.mob_mut(slot), panda::LYING, true);
        true
    }

    fn panda_sneezes(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        if mob.age >= 0 || settled(mob) {
            return false;
        }
        let odds = if nature(mob) == Gene::Weak { 250 } else { 3000 };
        if self.rng.below(odds) != 0 {
            return false;
        }
        panda::set_counter(mob, 0);
        show(mob, panda::SNEEZING, true);
        true
    }

    /// A sneeze doesn't stop it, but looking about does.
    fn panda_rolls(&mut self, slot: Slot, looks: bool) -> bool {
        let mob = self.entities.mob(slot);
        let odds = match nature(mob) {
            Gene::Playful => 30,
            _ if mob.age < 0 => 250,
            _ => return false,
        };
        let settled = has(mob, panda::SITTING | panda::LYING | panda::ROLLING);
        if settled || looks || !mob.on_ground || self.rng.below(odds) != 0 {
            return false;
        }
        self.panda_turns_to(slot, Act::Roll);
        let mob = self.entities.mob_mut(slot);
        panda::set_rolled(mob, 0);
        show(mob, panda::ROLLING, true);
        true
    }

    /// Unlike other mobs it stops to look about.
    fn panda_strolls(&mut self, slot: Slot, looks: bool) {
        let mob = self.entities.mob(slot);
        if act(mob) == Act::Stroll {
            if mob.has_path() && !looks {
                return;
            }
            self.panda_turns_to(slot, Act::Idle);
        }
        let mob = self.entities.mob(slot);
        if settled(mob) || looks {
            return;
        }
        if let Some(to) = self.whim_to_stroll(slot, true) {
            self.panda_turns_to(slot, Act::Stroll);
            self.sets_off(slot, to, Errand::Amble);
        }
    }

    /// Gets on with whatever goes by the tick.
    pub(crate) fn panda_moved(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return;
        }
        let sulk = panda::sulk(mob);
        if sulk > 0 {
            panda::set_sulk(mob, sulk - 1);
            if matches!(panda::tears(mob), 28 | 13) && sulk > 1 {
                self.plain_noise(slot, "minecraft:entity.panda.cant_breed");
            }
        }
        let mob = self.entities.mob(slot);
        if has(mob, panda::ROLLING) {
            self.panda_tumbles(slot);
        }
        let mob = self.entities.mob(slot);
        if has(mob, panda::SNEEZING) {
            self.panda_holds_sneeze(slot);
        } else if has(mob, panda::SITTING) {
            self.panda_chews(slot);
        }
    }

    fn panda_tumbles(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let ticks = panda::rolled(mob) + 1;
        panda::set_rolled(mob, ticks);
        if ticks >= ROLL {
            show(mob, panda::ROLLING, false);
            begin(mob, Act::Idle);
            return;
        }
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let pace = f64::from(if mob.age < 0 { 0.1_f32 } else { 0.2 });
        let bounce = BOUNCES.contains(&ticks);
        let pace = if bounce { 0. } else { pace };
        let hops = ticks == 1 || bounce && mob.on_ground;
        let up = if hops { ROLL_HOP } else { mob.vel[1] };
        mob.vel = [-sin * pace, up, cos * pace];
        mob.sync.mark_urgent();
    }

    fn panda_holds_sneeze(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let ticks = panda::counter(mob) + 1;
        panda::set_counter(mob, ticks);
        if ticks == 1 {
            self.plain_noise(slot, "minecraft:entity.panda.pre_sneeze");
        }
        if ticks <= SNEEZE {
            return;
        }
        let mob = self.entities.mob_mut(slot);
        panda::set_counter(mob, 0);
        show(mob, panda::SNEEZING, false);
        self.plain_noise(slot, "minecraft:entity.panda.sneeze");
        let mob = self.entities.mob(slot);
        let (pos, area) = (mob.pos, around(mob.bbox(), STARTLED));
        let mut startled = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(&area, |other| {
            if other.pool() != slot.pool() {
                return;
            }
            let friend = self.entities.mob(other);
            if friend.age >= 0
                && friend.health > 0.
                && friend.on_ground
                && !settled(friend)
                && friend.travel_fluid(&self.world).is_none()
                && intersects(&area, &friend.bbox())
            {
                startled.push(other);
            }
        });
        for friend in startled {
            let friend = self.entities.mob_mut(friend);
            friend.vel[1] = friend.vel[1].max(JUMP);
            friend.sync.mark_urgent();
        }
        let rules = self.world.game_rules();
        if rules.get_bool("minecraft:mob_drops", true) {
            let mob = self.entities.mob(slot);
            let stage = Stage::mob(&self.players, &self.entities, slot);
            for stack in loot::entity_roll(&mut self.world, SNEEZE_LOOT, mob, stage) {
                self.mob_drop(pos, stack);
            }
        }
    }

    fn panda_chews(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let hiding = self.panda_hides(mob);
        let count = panda::counter(mob);
        let starts = count == 0
            && !hiding
            && !mob.equipment("mainhand").is_empty()
            && self.rng.below(80) == 0;
        let count = if starts { 1 } else { count };
        let mob = self.entities.mob_mut(slot);
        if count == 0 {
            // A worried one is too much on its guard to sit about.
            if nature(mob) == Gene::Worried && !hiding {
                stand(mob);
                mob.sync.dirty = true;
            }
            return;
        }
        if count.is_multiple_of(5) {
            let [volume, pitch] = [
                0.5 + 0.5 * self.rng.below(2) as f32,
                (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.,
            ];
            let mob = self.entities.mob(slot);
            if !mob.flags.silent() {
                self.entity_sound("minecraft:entity.panda.eat", mob.pos, volume, pitch);
            }
        }
        let done = count > TASTE && self.rng.below(20) == 0;
        let mob = self.entities.mob_mut(slot);
        if !done {
            panda::set_counter(mob, count.saturating_add(1));
            return;
        }
        panda::set_counter(mob, 0);
        if count > MEAL && holds_food(mob) {
            show(mob, panda::SITTING, false);
            let pos = mob.pos;
            self.mob_takes(slot, Hand::Main, ItemStack::EMPTY);
            self.mob_event(slot, glowberry_data::game_event::EAT, pos);
        }
    }

    /// Food off the ground goes in its paw, all of it.
    pub(crate) fn panda_takes(&mut self, slot: Slot, item: Slot) {
        let stack = self.entities.item(item).stack.clone();
        let mob = self.entities.mob_mut(slot);
        if !mob.equipment("mainhand").is_empty()
            || !tags::item::PANDA_EATS_FROM_GROUND.contains(stack.item().0)
        {
            return;
        }
        mob.set_equipment("mainhand", &stack, Some(2.));
        self.gear_event(slot, &ItemStack::EMPTY, &stack);
        self.take_from_ground(slot, item, &stack);
        self.mob_hand(slot, Hand::Main, stack);
    }

    /// Any click rolls it off its back. One that has no other use for bamboo
    /// sits down and eats it.
    pub(crate) fn panda_fed(&mut self, index: usize, slot: Slot, hand: Hand) -> bool {
        let mob = self.entities.mob(slot);
        if act(mob) == Act::Hide {
            return false;
        }
        if has(mob, panda::LYING) {
            self.panda_turns_to(slot, Act::Idle);
            return true;
        }
        let player = &self.players[index];
        let held = player.inventory.slot(bows::hand_slot(player, hand));
        let item = held.item();
        let loves = mob.age == 0 && mob.goals.in_love() <= 0;
        if held.is_empty() || !mob.ty.is_food(item) || mob.age < 0 || loves {
            return false;
        }
        if has(mob, panda::SITTING) || mob.travel_fluid(&self.world).is_some() {
            return false;
        }
        let food = held.with_count(1);
        // A roll goes on under it, and it still has its meal if it was off to
        // fetch one.
        if matches!(act(mob), Act::Attack | Act::Flee | Act::Stroll) {
            self.panda_turns_to(slot, Act::Idle);
        }
        let mob = self.entities.mob(slot);
        let (pos, old) = (mob.pos, mob.equipment("mainhand"));
        self.gear_event(slot, &old, &food);
        if !old.is_empty() && self.players[index].game_mode != GameMode::Creative {
            self.mob_drop(pos, old);
        }
        let mob = self.entities.mob_mut(slot);
        mob.reset_navigation();
        mob.set_equipment("mainhand", &food, Some(2.));
        show(mob, panda::SITTING, true);
        panda::set_counter(mob, 1);
        self.mob_hand(slot, Hand::Main, food);
        self.players[index].statistics.used(item);
        self.spend_food(index, hand == Hand::Off, item);
        true
    }

    /// Whether there is enough bamboo about to raise a family. It has a cry
    /// if there isn't.
    pub(crate) fn panda_finds_bamboo(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let from = block_at(mob.pos);
        let mut found = false;
        for x in (from.x - BAMBOO) >> 4..=(from.x + BAMBOO) >> 4 {
            for z in (from.z - BAMBOO) >> 4..=(from.z + BAMBOO) >> 4 {
                let Some(chunk) = self.world.loaded(ChunkPos { x, z }).filter(|_| !found) else {
                    continue;
                };
                let bamboo =
                    |state: glowberry_data::BlockState| state.block() == blocks::BAMBOO.block();
                chunk.find_blocks(from.y..=from.y + BAMBOO_ABOVE, bamboo, |dx, _, dz| {
                    let (dx, dz) = (x * 16 + dx as i32 - from.x, z * 16 + dz as i32 - from.z);
                    found |= dx.abs() < BAMBOO && dz.abs() < BAMBOO;
                });
            }
        }
        let mob = self.entities.mob_mut(slot);
        if !found && panda::sulk(mob) == 0 {
            panda::set_sulk(mob, panda::SULKS);
        }
        found
    }
}
