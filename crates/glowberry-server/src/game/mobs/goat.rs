//! A goat's turn. Now and then it lowers its head at whoever is nearest and
//! charges them, or leaps to somewhere it can't walk to.
use super::*;
use crate::{
    entity::{
        intersects,
        mob::{
            block_at,
            navigation::{Errand, Step},
        },
    },
    game::effects::Living,
};
use glowberry_data::Aabb;
use glowberry_protocol::item::{Component, ComponentType, ComponentValue};
use hostile::Shove;
use leap::Leap;
use vanilla::goat::{self, Act, act, begin, count_down, noise, set_leap_rest, set_ram_rest, timer};
use wander::{face, walk};

#[cfg(test)]
mod tests;

const STROLL: [i64; 2] = [10, 7];
const CROUCH: u8 = 40;
const LEAP_REACH: i32 = 5;

const SIGHT: f64 = 16.;
const SPARED: [&str; 2] = [goat::NAME, "minecraft:ghast"];
/// How many blocks of run-up it needs, and the most it takes.
const RUN_UP: std::ops::RangeInclusive<i32> = 4..=7;
const RUN_UP_PACE: f32 = 1.25;
const CHARGE_PACE: f32 = 3.;
const HEAD_DOWN: u8 = 21;
/// It loses interest if it still isn't on its way by then.
const PATIENCE: u8 = 161;
/// How long it strains at a charge it can't start.
const STUCK: u8 = 104;
const FORCE: f64 = 1.65;

const LOWERS_HEAD: u8 = 58;
const RAISES_HEAD: u8 = 59;

/// A ram from the moment it picks somebody.
#[derive(Clone, Copy, Debug)]
struct Ram {
    victim: i32,
    /// The block its victim stands in, and the one it charges from.
    spot: BlockPos,
    start: BlockPos,
    /// Ticks it has had its head down.
    down: u8,
    /// Ticks until it next plans a route.
    lag: u8,
    /// What is left of the last fright it had, for when it is done.
    fright: u8,
    /// Where a charge ends, and which way it pushes, as a unit vector.
    aim: [f64; 2],
    push: [f64; 2],
    /// When a charge that gets nowhere ends.
    limit: u8,
}

fn unit(v: [f64; 2]) -> [f64; 2] {
    v.map(|n| n / v[0].hypot(v[1]))
}

fn centre(at: BlockPos) -> [f64; 2] {
    [f64::from(at.x) + 0.5, f64::from(at.z) + 0.5]
}

impl Game {
    pub(crate) fn goat_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        set_ram_rest(mob, goat::ram_rest(mob).saturating_sub(1));
        set_leap_rest(mob, goat::leap_rest(mob).saturating_sub(1));
        let tempted = target.is_some_and(|t| matches!(t.pursuit, Some(Pursuit::Tempt)));
        if act(mob).rams() {
            self.keep_nerve(slot);
        }
        match act(self.entities.mob(slot)) {
            Act::Spoil => {
                let picked = self.pick_victim(slot);
                if !picked {
                    self.goat_calls_off(slot);
                }
                // It keeps the pace of any stroll it was on for this turn.
                return Some(walk(self.entities.mob(slot), 1.));
            }
            Act::RunUp => return self.goat_runs_up(slot),
            Act::Charge => return self.goat_charges(slot),
            Act::Coast => return Some(self.goat_coasts(slot)),
            _ => {}
        }
        self.goat_leaps(slot);
        let mob = self.entities.mob_mut(slot);
        if mob.panicking() {
            if act(mob) == Act::Greet {
                begin(mob, Act::Idle, 0);
            }
            return None;
        }
        let free = matches!(act(mob), Act::Idle | Act::Greet);
        if !free {
            return match act(mob) {
                Act::Leap => target,
                _ => Some(walk(mob, 1.)),
            };
        }
        if !tempted {
            if goat::ram_rest(mob) == 0 {
                begin(mob, Act::Spoil, 0);
                return Some(walk(mob, 1.));
            }
            if goat::leap_rest(mob) == 0 && !mob.has_path() {
                begin(mob, Act::Poise, 0);
                return Some(walk(mob, 1.));
            }
        }
        if target.is_some_and(|t| t.pursuit.is_some()) {
            begin(mob, Act::Idle, 0);
            return target;
        }
        self.goat_idles(slot, target)
    }

    /// Strolls, goes up to somebody nearby or stands about for a bit.
    fn goat_idles(&mut self, slot: Slot, onlooker: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Greet {
            let near = onlooker.filter(|t| distance_squared(mob.pos, t.feet) > 9.);
            if let Some(friend) = near.filter(|_| count_down(mob) > 0) {
                return Some(Target {
                    pursuit: Some(Pursuit::Visit {
                        speed: 1.,
                        close: 3.,
                    }),
                    ..friend
                });
            }
            begin(mob, Act::Idle, 0);
        }
        if timer(mob) > 0 {
            count_down(mob);
        } else {
            let whims = if onlooker.is_some() { 3 } else { 2 };
            let whim = self.rng.below(whims);
            let strolls = whim == 0 && !self.entities.mob(slot).has_path();
            let place = strolls.then(|| self.stroll_place(slot, STROLL)).flatten();
            let mob = self.entities.mob_mut(slot);
            if let Some(to) = place {
                self.sets_off(slot, to, Errand::Amble);
            } else if whim == 2 && !mob.has_path() {
                begin(mob, Act::Greet, 100);
            } else {
                goat::set_timer(mob, 30 + self.rng.below(31) as u8);
            }
        }
        let mob = self.entities.mob(slot);
        let mut target = walk(mob, 1.);
        if let Some(friend) = onlooker.filter(|_| !mob.has_path()) {
            target = Target {
                pursuit: target.pursuit,
                ..friend
            };
        }
        Some(target)
    }

    /// Sees to a leap, from looking for somewhere to land to the next rest.
    fn goat_leaps(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let grounded = mob.travel_fluid(&self.world).is_none() && mob.vehicle == 0;
        let rest = match act(mob) {
            Act::Poise if grounded => {
                let next = match self.pick_landing(slot) {
                    Some(leap) => {
                        self.entities.mob_mut(slot).data = Some(Box::new(leap));
                        (Act::Crouch, CROUCH)
                    }
                    None => (Act::Balk, 0),
                };
                begin(self.entities.mob_mut(slot), next.0, next.1);
                return;
            }
            Act::Crouch if mob.panicking() || !mob.on_ground => {
                begin(mob, Act::Balk, 0);
                return;
            }
            // The step hook launches it once the crouch is over.
            Act::Crouch => {
                count_down(mob);
                return;
            }
            // Others see it stretched out from a tick after it takes off.
            Act::Leap if timer(mob) > 0 => {
                begin(mob, Act::Leap, 0);
                return;
            }
            Act::Leap if grounded => return,
            Act::Leap | Act::Landed => 600 + self.rng.below(601),
            Act::Poise | Act::Balk => 300 + self.rng.below(301),
            _ => return,
        };
        let mob = self.entities.mob_mut(slot);
        set_leap_rest(mob, rest as u16 + 1);
        mob.data = None;
        begin(mob, Act::Idle, 0);
    }

    fn pick_landing(&mut self, slot: Slot) -> Option<Leap> {
        let from = block_at(self.entities.mob(slot).pos);
        let (world, finder) = (&self.world, &mut self.pathfinder);
        let cells = leap::cells(from, [LEAP_REACH; 2], |at| finder.firm_footing(world, at));
        self.choose_leap(slot, &cells, LEAP_REACH as u32)
    }

    pub(crate) fn goat_step(&mut self, slot: Slot, step: Option<Step>) -> Option<Step> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return step;
        }
        if act(mob) != Act::Crouch || timer(mob) > 0 {
            if let Some(step) = &step {
                face(mob, step);
            }
            return step;
        }
        let leap = *mob.data::<Leap>().expect("somewhere to leap to");
        if !leap::take_off(mob, leap) {
            begin(mob, Act::Balk, 0);
            return None;
        }
        begin(mob, Act::Leap, 1);
        let sound = noise!(mob, "long_jump");
        self.goat_noise(slot, sound, 1.);
        None
    }

    pub(super) fn living_by_id(&self, id: i32) -> Option<Living> {
        if let Some(index) = self.players.iter().position(|p| p.entity_id == id) {
            return Some(Living::Player(index));
        }
        let slot = self.entities.by_id(id)?;
        if slot.is_mob() {
            Some(Living::Mob(slot))
        } else {
            (slot.pool() == crate::entity::STANDS).then_some(Living::Stand(slot))
        }
    }

    /// Whoever within `area` it could hurt.
    pub(super) fn attackable_in(&self, slot: Slot, area: &Aabb) -> SmallVec<[Living; 4]> {
        let mut marks = SmallVec::new();
        if self.world.difficulty() != glowberry_anvil::Difficulty::Peaceful {
            let players = self.players.iter().enumerate();
            let near =
                players.filter(|(_, p)| hostile::attackable(p) && intersects(&p.hitbox(), area));
            marks.extend(near.map(|(index, _)| Living::Player(index)));
        }
        self.entities.visit_sections(area, |other| {
            if other == slot {
                return;
            }
            let mark = if other.is_mob() {
                let mob = self.entities.mob(other);
                (mob.health > 0. && !mob.flags.invulnerable()).then_some(Living::Mob(other))
            } else {
                (other.pool() == crate::entity::STANDS
                    && !self
                        .entities
                        .stand(other)
                        .is(crate::entity::stand::Flags::INVULNERABLE))
                .then_some(Living::Stand(other))
            };
            marks.extend(mark.filter(|mark| intersects(&mark.bounds(self), area)));
        });
        marks
    }

    /// It neither picks these nor runs into them on its way.
    fn goat_spares(&self, mark: &Living) -> bool {
        SPARED.contains(&mark.entity_type(self).name())
    }

    /// Settles on the nearest one it can see and get a run at.
    fn pick_victim(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let pos = mob.pos;
        let area = Aabb {
            min: pos.map(|v| v - SIGHT),
            max: pos.map(|v| v + SIGHT),
        };
        let mut seen = self.attackable_in(slot, &area);
        let distance = |mark: &Living| distance_squared(pos, mark.position(self));
        seen.retain(|mark| distance(mark) <= SIGHT * SIGHT && !self.goat_spares(mark));
        seen.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        let victim = seen
            .into_iter()
            .find(|&mark| hostile::sees(mob, self.melee_target(mark).1, &self.world));
        let Some(victim) = victim else {
            return false;
        };
        let spot = block_at(victim.position(self));
        let mut best = None;
        for [dx, dz] in [[1, 0], [-1, 0], [0, 1], [0, -1]] {
            let away = |n| BlockPos::new(spot.x + dx * n, spot.y, spot.z + dz * n);
            let clear = (1..=*RUN_UP.end())
                .take_while(|&n| self.pathfinder.firm_footing(&self.world, away(n)))
                .last();
            let Some(start) = clear.filter(|n| RUN_UP.contains(n)).map(away) else {
                continue;
            };
            let mob = self.entities.mob(slot);
            let walk = self.pathfinder.walk_length(&self.world, mob, start);
            if let Some(length) = walk
                && best.is_none_or(|(_, shortest)| length < shortest)
            {
                best = Some((start, length));
            }
        }
        let Some((start, _)) = best else {
            return false;
        };
        let ram = Ram {
            victim: victim.id(self),
            spot,
            start,
            down: 0,
            lag: 0,
            fright: 0,
            aim: [0.; 2],
            push: [0.; 2],
            limit: PATIENCE,
        };
        let mob = self.entities.mob_mut(slot);
        mob.data = Some(Box::new(ram));
        begin(mob, Act::RunUp, 0);
        self.goat_lines_up(slot);
        true
    }

    /// A blow in the middle of a ram knocks it off its route, but it only
    /// takes fright once it is done.
    fn keep_nerve(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let fright = mob.take_fright();
        let ram = mob.data_mut::<Ram>().expect("a goat ramming");
        if fright > 0 {
            ram.fright = fright;
            // One turn to notice, one to find its way again.
            ram.lag = 4;
        }
        ram.fright = ram.fright.saturating_sub(1);
    }

    fn goat_runs_up(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let elapsed = timer(mob) + 1;
        goat::set_timer(mob, elapsed);
        let ram = *mob.data::<Ram>().expect("a goat running up");
        let victim = self.living_by_id(ram.victim);
        let Some(victim) = victim.filter(|_| elapsed < ram.limit) else {
            self.goat_calls_off(slot);
            return Some(walk(self.entities.mob(slot), RUN_UP_PACE));
        };
        if block_at(victim.position(self)) != ram.spot {
            self.goat_event(slot, RAISES_HEAD);
            begin(self.entities.mob_mut(slot), Act::Spoil, 0);
            return Some(walk(self.entities.mob(slot), RUN_UP_PACE));
        }
        self.goat_lines_up(slot);
        let target = walk(self.entities.mob(slot), RUN_UP_PACE);
        let (watched, ..) = self.melee_target(victim);
        Some(Target {
            eyes: watched.eyes,
            ..if self.entities.mob(slot).has_path() {
                target
            } else {
                Target {
                    pursuit: target.pursuit,
                    ..watched
                }
            }
        })
    }

    /// Lowers its head once it is where it charges from, and finds its way
    /// there until then.
    fn goat_lines_up(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let here = block_at(mob.pos);
        let astray = !mob.has_path();
        let ram = mob.data_mut::<Ram>().expect("a goat running up");
        if here == ram.start {
            ram.down += 1;
            let ready = ram.down == HEAD_DOWN;
            if ready {
                ram.lag = 2;
                begin(mob, Act::Charge, 0);
            }
            self.goat_event(slot, LOWERS_HEAD);
            if ready {
                let sound = noise!(self.entities.mob(slot), "prepare_ram");
                let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.;
                self.goat_noise(slot, sound, pitch);
            }
            return;
        }
        if ram.lag > 0 {
            ram.lag -= 1;
            if ram.lag == 0 {
                let start = ram.start;
                self.sets_off(slot, start, Errand::Amble);
            }
        } else if astray {
            ram.lag = 2;
        }
    }

    fn goat_charges(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let elapsed = timer(mob) + 1;
        goat::set_timer(mob, elapsed);
        let (here, pos, astray) = (block_at(mob.pos), mob.pos, !mob.has_path());
        let screams = goat::screams(mob);
        if elapsed == 1 {
            let ram = mob.data_mut::<Ram>().expect("a goat charging");
            // Half a block past the middle of its victim's, going by where it
            // lined up. It may have been moved since.
            let line = unit(std::array::from_fn(|i| {
                centre(ram.spot)[i] - centre(ram.start)[i]
            }));
            ram.aim = std::array::from_fn(|i| centre(ram.spot)[i] + line[i] * 0.5);
            ram.push = unit([
                ram.aim[0] - f64::from(here.x),
                ram.aim[1] - f64::from(here.z),
            ]);
            mob.reset_navigation();
        }
        let ram = *self.entities.mob(slot).data::<Ram>().unwrap();
        let bounds = self.entities.mob(slot).bbox();
        let mut marks = self.attackable_in(slot, &bounds).into_iter();
        let struck = marks.find(|mark| !self.goat_spares(mark));
        if let Some(victim) = struck {
            let mob = self.entities.mob(slot);
            let boost = f64::from(mob.effects.level("minecraft:speed"))
                - f64::from(mob.effects.level("minecraft:slowness"));
            // It has no pace to speak of until it is on its way.
            let pace = if ram.lag > 0 { 0. } else { mob.speed() };
            let pace = FORCE * f64::from(CHARGE_PACE) * pace + 0.25 * boost;
            let weight = if mob.age < 0 { 1. } else { 2.5 };
            let shove = Shove {
                direction: ram.push,
                strength: pace.clamp(0.2, 3.) * weight,
            };
            self.shove_living(slot, victim, 2., Some(shove));
            // Vanilla says so twice if it had them the moment it set off.
            for _ in 0..if elapsed == 1 { 2 } else { 1 } {
                self.goat_event(slot, RAISES_HEAD);
            }
            self.goat_impact(slot);
        } else if self.goat_hits_wall(slot, pos, ram.push) {
            self.goat_event(slot, RAISES_HEAD);
        } else {
            if ram.lag > 0 {
                let mut ram = ram;
                ram.lag -= 1;
                if ram.lag == 0 {
                    let to = block_at([ram.aim[0], f64::from(ram.spot.y), ram.aim[1]]);
                    ram.limit = if self.sets_off(slot, to, Errand::Amble) {
                        152 + self.rng.below(101) as u8
                    } else {
                        STUCK
                    };
                }
                *self
                    .entities
                    .mob_mut(slot)
                    .data_mut()
                    .expect("a goat charging") = ram;
                return Some(walk(self.entities.mob(slot), CHARGE_PACE));
            }
            if elapsed < ram.limit && (!astray || ram.limit == STUCK) {
                return Some(walk(self.entities.mob(slot), CHARGE_PACE));
            }
            self.goat_event(slot, RAISES_HEAD);
        }
        let rest = if screams {
            100 + self.rng.below(201)
        } else {
            600 + self.rng.below(5401)
        };
        let mob = self.entities.mob_mut(slot);
        set_ram_rest(mob, rest as u16 + 1);
        begin(mob, Act::Coast, 0);
        Some(self.goat_coasts(slot))
    }

    /// Runs on to where its charge was to end.
    fn goat_coasts(&mut self, slot: Slot) -> Target {
        let mob = self.entities.mob_mut(slot);
        let target = walk(mob, CHARGE_PACE);
        if !mob.has_path() {
            self.goat_settles(slot);
        }
        target
    }

    fn goat_settles(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        let fright = mob.data::<Ram>().map_or(0, |ram| ram.fright);
        mob.data = None;
        begin(mob, Act::Idle, 0);
        mob.frighten(fright);
    }

    /// Has nobody to ram, or can't get at them.
    fn goat_calls_off(&mut self, slot: Slot) {
        self.goat_event(slot, RAISES_HEAD);
        let mob = self.entities.mob_mut(slot);
        let rest = if goat::screams(mob) { 100 } else { 600 };
        set_ram_rest(mob, rest + 1);
        self.goat_settles(slot);
    }

    /// Runs into something hard enough to cost it a horn.
    fn goat_hits_wall(&mut self, slot: Slot, [x, y, z]: [f64; 3], push: [f64; 2]) -> bool {
        let ahead = block_at([x + push[0], y, z + push[1]]);
        let hard = |at| tags::block::SNAPS_GOAT_HORN.contains(self.world.block(at).block().0);
        if !hard(ahead) && !hard(BlockPos::new(ahead.x, ahead.y + 1, ahead.z)) {
            return false;
        }
        self.goat_impact(slot);
        let mob = self.entities.mob(slot);
        if mob.age < 0 || !goat::horned(mob) {
            return true;
        }
        let lost = mob.variant & (goat::LEFT | goat::RIGHT);
        let horn = match lost {
            0 if self.rng.below(2) == 0 => goat::LEFT,
            0 | goat::LEFT => goat::RIGHT,
            _ => goat::LEFT,
        };
        let tunes = if goat::screams(mob) {
            tags::instrument::SCREAMING_GOAT_HORNS
        } else {
            tags::instrument::REGULAR_GOAT_HORNS
        }
        .ids();
        let mut stack = loot::farm_stack("goat_horn", 1);
        // A pack can empty the tag.
        if !tunes.is_empty() {
            let tune = tunes[self.rng.below(tunes.len() as u32) as usize];
            let tune = ComponentValue::VarInt(i32::from(tune) + 1);
            let ty = ComponentType::from_name("minecraft:instrument").unwrap();
            stack = stack.with_component(ty, Some(Component::Other(tune)));
        }
        let mob = self.entities.mob_mut(slot);
        mob.variant |= horn;
        mob.sync.dirty = true;
        let pos = mob.pos;
        self.mob_drop(pos, stack);
        self.goat_noise(slot, "minecraft:entity.goat.horn_break", 1.);
        true
    }

    fn goat_noise(&mut self, slot: Slot, sound: &str, pitch: f32) {
        if !self.entities.mob(slot).flags.silent() {
            self.attached_sound(slot, sound, 6, pitch, None);
        }
    }

    fn goat_impact(&mut self, slot: Slot) {
        let sound = noise!(self.entities.mob(slot), "ram_impact");
        self.goat_noise(slot, sound, 1.);
    }

    fn goat_event(&self, slot: Slot, event: u8) {
        let entity_id = self.entities.mob(slot).id;
        self.broadcast_entity(entity_id, encode(&play::EntityEvent { entity_id, event }));
    }
}
